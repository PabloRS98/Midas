//! Fail-closed GitHub Releases auto-updater using native `curl` HTTPS.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const GITHUB_OWNER: &str = "PabloRS98";
pub const GITHUB_REPO: &str = "Midas";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const ALLOWED_DOWNLOAD_PREFIX: &str = "https://github.com/PabloRS98/Midas/releases/download/";
pub const RELEASES_URL: &str = "https://github.com/PabloRS98/Midas/releases";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// SemVer 2.0.0 pre-release identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreIdent {
    Numeric(u64),
    Alpha(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
            (Self::Numeric(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Numeric(_)) => Ordering::Greater,
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Parsed SemVer 2.0.0 version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdent>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match self
            .major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
        {
            Ordering::Equal => match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        match a.cmp(b) {
                            Ordering::Equal => continue,
                            ord => return ord,
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            },
            ord => ord,
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Parse a SemVer 2.0.0 string, stripping an optional leading `v`/`V` and `+build` metadata.
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    let without_build = match without_v.split_once('+') {
        Some((before, build)) => {
            if build.is_empty() {
                return None;
            }
            before
        }
        None => without_v,
    };

    let (core, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };

    let mut core_parts = core.split('.');
    let major_s = core_parts.next()?;
    let minor_s = core_parts.next()?;
    let patch_s = core_parts.next()?;
    if core_parts.next().is_some() {
        return None;
    }

    let parse_core_num = |s: &str| -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if s.len() > 1 && s.starts_with('0') {
            return None;
        }
        s.parse::<u64>().ok()
    };

    let major = parse_core_num(major_s)?;
    let minor = parse_core_num(minor_s)?;
    let patch = parse_core_num(patch_s)?;

    let mut pre = Vec::new();
    if let Some(p) = pre_str {
        if p.is_empty() {
            return None;
        }
        for ident in p.split('.') {
            if ident.is_empty()
                || !ident
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return None;
            }
            if ident.bytes().all(|b| b.is_ascii_digit()) {
                if ident.len() > 1 && ident.starts_with('0') {
                    return None;
                }
                pre.push(PreIdent::Numeric(ident.parse::<u64>().ok()?));
            } else {
                pre.push(PreIdent::Alpha(ident.to_string()));
            }
        }
    }

    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

/// Return `true` when `candidate` is strictly newer than `current` under SemVer 2.0.0.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(c), Some(cand)) => cand > c,
        _ => false,
    }
}

/// Validate that a download URL strictly matches the allowed GitHub Releases prefix.
pub fn is_allowed_download_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(ALLOWED_DOWNLOAD_PREFIX) else {
        return false;
    };
    if rest.is_empty() || url.contains("..") {
        return false;
    }
    !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Parse a `SHA256SUMS.txt` file supporting `<64-hex>  <name>`, `<64-hex> *<name>`, or `<64-hex> <name>`.
pub fn parse_sha256sums(content: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.len() < 66 {
            continue;
        }
        let (hash, rest) = line.split_at(64);
        if !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let filename = if let Some(name) = rest.strip_prefix("  ") {
            name
        } else if let Some(name) = rest.strip_prefix(" *") {
            name
        } else if let Some(name) = rest.strip_prefix(' ') {
            name
        } else {
            continue;
        };
        let filename = filename.trim();
        if filename.is_empty() {
            continue;
        }
        map.insert(filename.to_string(), hash.to_ascii_lowercase());
    }
    map
}

/// Look up the lowercase SHA-256 hex digest for `filename` in a `SHA256SUMS.txt` body.
pub fn lookup_sha256(content: &str, filename: &str) -> Option<String> {
    parse_sha256sums(content).remove(filename)
}

/// Detect whether `path` resides inside a Cargo `target/` directory.
pub fn is_dev_executable_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    lower.contains("/target/") || lower.contains("\\target\\")
}

/// Stream a file through SHA-256 and return its lowercase 64-character hex digest.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Result of checking GitHub Releases for a newer version.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub has_update: bool,
    pub asset_name: Option<String>,
    pub download_url: Option<String>,
    pub sums_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

fn curl_command() -> Command {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("curl.exe");
        c.creation_flags(CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = Command::new("curl");

    cmd.args([
        "--proto",
        "=https",
        "--tlsv1.2",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--max-time",
        "30",
    ]);
    cmd
}

/// Query GitHub Releases for the latest stable release of `PabloRS98/Midas`.
pub fn fetch_latest_release(current_version: &str) -> Result<UpdateCheckResult, String> {
    let api_url =
        format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest");
    let current_norm = current_version
        .trim()
        .strip_prefix('v')
        .or_else(|| current_version.trim().strip_prefix('V'))
        .unwrap_or(current_version.trim())
        .to_string();

    let output = curl_command()
        .args([
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: midas-desktop/{current_norm}"),
            &api_url,
        ])
        .output()
        .map_err(|e| format!("failed to execute curl: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("update check failed: {}", stderr.trim()));
    }

    let release: GithubRelease = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("invalid GitHub release JSON: {e}"))?;

    let latest_version = release
        .tag_name
        .trim()
        .strip_prefix('v')
        .or_else(|| release.tag_name.trim().strip_prefix('V'))
        .unwrap_or(release.tag_name.trim())
        .to_string();
    let release_url = if release.html_url.trim().is_empty() {
        RELEASES_URL.to_string()
    } else {
        release.html_url
    };

    if release.draft || release.prerelease {
        return Ok(UpdateCheckResult {
            current_version: current_norm,
            latest_version,
            release_url,
            has_update: false,
            asset_name: None,
            download_url: None,
            sums_url: None,
        });
    }

    let exe_asset = release
        .assets
        .iter()
        .find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.starts_with("midas-") && lower.ends_with("-windows-x64.exe")
        })
        .or_else(|| {
            release.assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.ends_with(".exe") && !lower.contains("portable")
            })
        });

    let sums_asset = release.assets.iter().find(|a| a.name == "SHA256SUMS.txt");
    let has_update = is_newer(&current_norm, &latest_version);

    Ok(UpdateCheckResult {
        current_version: current_norm,
        latest_version,
        release_url,
        has_update,
        asset_name: exe_asset.map(|a| a.name.clone()),
        download_url: exe_asset.map(|a| a.browser_download_url.clone()),
        sums_url: sums_asset.map(|a| a.browser_download_url.clone()),
    })
}

/// Download the release binary and verify its SHA-256 against `SHA256SUMS.txt` (fail-closed).
pub fn download_and_verify_update(
    download_url: &str,
    sums_url: &str,
    asset_name: &str,
    dest_new_exe: &Path,
) -> Result<(), String> {
    if !is_allowed_download_url(download_url) {
        return Err(format!("disallowed download URL: {download_url}"));
    }
    if !is_allowed_download_url(sums_url) {
        return Err(format!("disallowed checksum URL: {sums_url}"));
    }

    let sums_output = curl_command()
        .arg(sums_url)
        .output()
        .map_err(|e| format!("failed to execute curl for SHA256SUMS.txt: {e}"))?;
    if !sums_output.status.success() {
        let stderr = String::from_utf8_lossy(&sums_output.stderr);
        return Err(format!(
            "failed to download SHA256SUMS.txt: {}",
            stderr.trim()
        ));
    }
    let sums_content = String::from_utf8(sums_output.stdout)
        .map_err(|e| format!("SHA256SUMS.txt is not valid UTF-8: {e}"))?;
    let expected_hash = lookup_sha256(&sums_content, asset_name)
        .ok_or_else(|| format!("missing SHA-256 entry for {asset_name} in SHA256SUMS.txt"))?;

    if let Some(parent) = dest_new_exe.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create update directory: {e}"))?;
    }

    let dl_output = curl_command()
        .arg("-o")
        .arg(dest_new_exe)
        .arg(download_url)
        .output()
        .map_err(|e| format!("failed to execute curl for update binary: {e}"))?;
    if !dl_output.status.success() {
        let _ = std::fs::remove_file(dest_new_exe);
        let stderr = String::from_utf8_lossy(&dl_output.stderr);
        return Err(format!(
            "failed to download update binary: {}",
            stderr.trim()
        ));
    }

    let actual_hash = match sha256_file(dest_new_exe) {
        Ok(h) => h,
        Err(e) => {
            let _ = std::fs::remove_file(dest_new_exe);
            return Err(e);
        }
    };

    if actual_hash != expected_hash {
        let _ = std::fs::remove_file(dest_new_exe);
        return Err(format!(
            "SHA-256 mismatch for {asset_name}: expected {expected_hash}, got {actual_hash}"
        ));
    }

    Ok(())
}

/// Path for the staged new executable (`<exe>.new`).
pub fn new_exe_path_for(exe_path: &Path) -> PathBuf {
    let mut os = exe_path.as_os_str().to_os_string();
    os.push(".new");
    PathBuf::from(os)
}

/// Path for the backed-up previous executable (`<exe>.old`).
pub fn old_exe_path_for(exe_path: &Path) -> PathBuf {
    let mut os = exe_path.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

#[cfg(windows)]
fn update_windows_uninstall_version(new_version: &str) {
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Midas";
    let mut query = Command::new("reg.exe");
    query.creation_flags(CREATE_NO_WINDOW);
    query.args(["query", KEY]);
    let Ok(output) = query.output() else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let mut add = Command::new("reg.exe");
    add.creation_flags(CREATE_NO_WINDOW);
    add.args([
        "add",
        KEY,
        "/v",
        "DisplayVersion",
        "/t",
        "REG_SZ",
        "/d",
        new_version,
        "/f",
    ]);
    let _ = add.output();
}

/// Download, verify, hot-swap `exe_path`, and spawn the updated binary with `--wait-pid`.
pub fn apply_update_for_exe(
    exe_path: &Path,
    download_url: &str,
    sums_url: &str,
    asset_name: &str,
    new_version: &str,
) -> Result<(), String> {
    if is_dev_executable_path(exe_path) {
        return Err("refusing to self-update a development build inside target/".to_string());
    }

    let new_exe = new_exe_path_for(exe_path);
    let old_exe = old_exe_path_for(exe_path);

    download_and_verify_update(download_url, sums_url, asset_name, &new_exe)?;

    let _ = std::fs::remove_file(&old_exe);
    if let Err(e) = std::fs::rename(exe_path, &old_exe) {
        let _ = std::fs::remove_file(&new_exe);
        return Err(format!("failed to back up current executable: {e}"));
    }

    if let Err(e) = std::fs::rename(&new_exe, exe_path) {
        let _ = std::fs::rename(&old_exe, exe_path);
        let _ = std::fs::remove_file(&new_exe);
        return Err(format!("failed to install updated executable: {e}"));
    }

    #[cfg(windows)]
    update_windows_uninstall_version(new_version);
    #[cfg(not(windows))]
    let _ = new_version;

    Command::new(exe_path)
        .args(["--wait-pid", &std::process::id().to_string()])
        .spawn()
        .map_err(|e| format!("failed to launch updated executable: {e}"))?;

    Ok(())
}

/// Apply an update to the currently running executable.
pub fn apply_self_update(
    download_url: &str,
    sums_url: &str,
    asset_name: &str,
    new_version: &str,
) -> Result<(), String> {
    let exe_path = std::env::current_exe()
        .map_err(|e| format!("failed to determine current executable path: {e}"))?;
    apply_update_for_exe(&exe_path, download_url, sums_url, asset_name, new_version)
}

/// Remove `<exe_path>.old` if it exists.
pub fn cleanup_old_executable_at(exe_path: &Path) {
    let old_exe = old_exe_path_for(exe_path);
    let _ = std::fs::remove_file(old_exe);
}

/// Remove the `.old` backup left beside the currently running executable.
pub fn cleanup_old_executable() {
    if let Ok(exe_path) = std::env::current_exe() {
        cleanup_old_executable_at(&exe_path);
    }
}

fn is_pid_running(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("tasklist");
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.args(["/FI", &format!("PID eq {pid}"), "/NH"]);
        match cmd.output() {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stdout);
                text.contains(&pid.to_string())
            }
            Err(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success())
    }
}

/// If `--wait-pid <pid>` is present in `args`, wait up to 15 seconds for that process to exit.
pub fn wait_for_previous_pid(args: &[String]) {
    let Some(pid) = args.windows(2).find_map(|pair| {
        if pair[0] == "--wait-pid" {
            pair[1].parse::<u32>().ok()
        } else {
            None
        }
    }) else {
        return;
    };

    if pid == 0 || pid == std::process::id() {
        return;
    }

    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && is_pid_running(pid) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_semver_valid_and_invalid() {
        assert_eq!(
            parse_semver("v1.2.3"),
            Some(SemVer {
                major: 1,
                minor: 2,
                patch: 3,
                pre: vec![],
            })
        );
        assert_eq!(
            parse_semver("V2.0.0+build.42"),
            Some(SemVer {
                major: 2,
                minor: 0,
                patch: 0,
                pre: vec![],
            })
        );
        assert_eq!(
            parse_semver("1.0.0-rc.2+sha.abc"),
            Some(SemVer {
                major: 1,
                minor: 0,
                patch: 0,
                pre: vec![PreIdent::Alpha("rc".into()), PreIdent::Numeric(2)],
            })
        );
        assert!(parse_semver("").is_none());
        assert!(parse_semver("1.2").is_none());
        assert!(parse_semver("1.2.3.4").is_none());
        assert!(parse_semver("1.2.3-").is_none());
        assert!(parse_semver("1.2.3-rc..1").is_none());
        assert!(parse_semver("1.2.3+").is_none());
        assert!(parse_semver("01.2.3").is_none());
        assert!(parse_semver("1.2.3-01").is_none());
        assert!(parse_semver("1.2.3-rc_1").is_none());
    }

    #[test]
    fn is_newer_semver_2_ordering() {
        assert!(is_newer("1.0.0-rc.2", "1.0.0-rc.10"));
        assert!(is_newer("1.0.0-rc.10", "1.0.0"));
        assert!(is_newer("1.0.0-1", "1.0.0-alpha"));
        assert!(is_newer("1.0.0-alpha", "1.0.0-alpha.1"));
        assert!(is_newer("2.0.0", "v2.0.1"));
        assert!(is_newer("v2.0.0+build.1", "2.1.0+build.2"));
        assert!(!is_newer("2.0.0", "v2.0.0"));
        assert!(!is_newer("2.0.0+build.1", "2.0.0+build.2"));
        assert!(!is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer("invalid", "2.0.0"));
    }

    #[test]
    fn parse_and_lookup_sha256sums() {
        let h1 = "0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef";
        let h2 = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let h3 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let content = format!(
            "{h1}  midas-2.0.1-windows-x64.exe\r\n\
             {h2} *midas-2.0.1-linux.tar.gz\n\
             {h3} midas-2.0.1-single.exe\n\
             notahash  ignored.exe\n\
             {h1}  \n"
        );

        let parsed = parse_sha256sums(&content);
        assert_eq!(parsed.len(), 3);
        assert_eq!(
            lookup_sha256(&content, "midas-2.0.1-windows-x64.exe").as_deref(),
            Some(h1.to_ascii_lowercase().as_str())
        );
        assert_eq!(
            lookup_sha256(&content, "midas-2.0.1-linux.tar.gz").as_deref(),
            Some(h2)
        );
        assert_eq!(
            lookup_sha256(&content, "midas-2.0.1-single.exe").as_deref(),
            Some(h3)
        );
        assert_eq!(lookup_sha256(&content, "missing.exe"), None);
    }

    #[test]
    fn is_allowed_download_url_enforces_prefix_and_sanitizes() {
        assert!(is_allowed_download_url(
            "https://github.com/PabloRS98/Midas/releases/download/v2.0.1/midas-2.0.1-windows-x64.exe"
        ));
        assert!(!is_allowed_download_url(
            "http://github.com/PabloRS98/Midas/releases/download/v2.0.1/midas.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://github.com/OtherUser/Midas/releases/download/v2.0.1/midas.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://github.com/PabloRS98/Midas/releases/download/v2.0.1/../evil.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://github.com/PabloRS98/Midas/releases/download/v2.0.1/bad name.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://github.com/PabloRS98/Midas/releases/download/"
        ));
    }

    #[test]
    fn is_dev_executable_path_detects_target_dir() {
        assert!(is_dev_executable_path(Path::new(
            r"C:\repo\midas\target\release\midas.exe"
        )));
        assert!(is_dev_executable_path(Path::new(
            "/home/user/midas/target/debug/midas"
        )));
        assert!(!is_dev_executable_path(Path::new(
            r"C:\Program Files\Midas\midas.exe"
        )));
        assert!(!is_dev_executable_path(Path::new("/usr/local/bin/midas")));
    }

    #[test]
    fn sha256_file_and_cleanup_old_executable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("midas.exe");
        std::fs::write(&exe, b"hello midas").expect("write");
        let expected = hex::encode(Sha256::digest(b"hello midas"));
        assert_eq!(sha256_file(&exe).expect("hash"), expected);

        let old = old_exe_path_for(&exe);
        std::fs::write(&old, b"old binary").expect("write old");
        assert!(old.exists());
        cleanup_old_executable_at(&exe);
        assert!(!old.exists());
    }
}
