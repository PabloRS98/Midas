use serde::{Deserialize, Serialize};

pub const GITHUB_REPO: &str = "PabloRS98/Midas";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Metadata returned by the keyless GitHub Releases update check.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub has_update: bool,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Normalize a version string by stripping an optional leading `v`/`V`.
pub fn normalize_version(v: &str) -> &str {
    let t = v.trim();
    t.strip_prefix('v')
        .or_else(|| t.strip_prefix('V'))
        .unwrap_or(t)
}

/// Parse a dotted `major.minor.patch` numeric version tuple.
pub fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let clean = normalize_version(v).split('-').next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Return `true` when `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver_tuple(current), parse_semver_tuple(candidate)) {
        (Some(c), Some(cand)) => cand > c,
        _ => false,
    }
}

/// Keyless check against the latest GitHub Release for `PabloRS98/Midas`.
pub async fn check_for_update(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent(format!("midas-desktop/{current_version}"))
        .build()
        .map_err(|e| format!("http client error: {e}"))?;

    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("update check failed: {e}"))?;

    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("GitHub API returned HTTP {}", resp.status()));
    }

    let release: GithubRelease = resp
        .json()
        .await
        .map_err(|e| format!("invalid GitHub release JSON: {e}"))?;

    if release.draft || release.prerelease {
        return Ok(None);
    }

    let latest = normalize_version(&release.tag_name).to_string();
    let has_update = is_newer_version(current_version, &latest);

    Ok(Some(UpdateInfo {
        current_version: normalize_version(current_version).to_string(),
        latest_version: latest,
        release_url: release.html_url,
        has_update,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix() {
        assert!(is_newer_version("2.0.0", "v2.0.1"));
        assert!(is_newer_version("v2.0.0", "2.1.0"));
        assert!(is_newer_version("2.0.0", "3.0.0"));
        assert!(!is_newer_version("2.0.0", "v2.0.0"));
        assert!(!is_newer_version("2.1.0", "2.0.9"));
        assert!(!is_newer_version("invalid", "2.0.0"));
    }

    #[test]
    fn repo_constant_targets_midas() {
        assert_eq!(GITHUB_REPO, "PabloRS98/Midas");
    }
}
