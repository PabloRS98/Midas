use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Operating mode for the Midas desktop application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DesktopMode {
    /// Embedded `midas-server` on `127.0.0.1:0` with a local SQLite database.
    #[default]
    Local,
    /// Embedded local server plus periodic differential sync with a Docker instance.
    SyncDocker,
    /// Thin desktop shell pointing directly to a remote Docker `midas-server` URL.
    Remote,
}

impl DesktopMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "sync_docker" | "sync-docker" | "syncdocker" | "sync" => Some(Self::SyncDocker),
            "remote" => Some(Self::Remote),
            _ => None,
        }
    }
}

/// Persistent configuration for `midas-desktop`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopConfig {
    pub mode: DesktopMode,
    pub remote_url: Option<String>,
    pub sync_token: Option<String>,
    pub sync_interval_secs: u64,
    pub device_id: String,
    pub data_dir: PathBuf,
    pub autostart: bool,
    pub check_updates: bool,
    pub notifications: bool,
    pub locale: String,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            mode: DesktopMode::Local,
            remote_url: None,
            sync_token: None,
            sync_interval_secs: 60,
            device_id: default_device_id(),
            data_dir: default_data_dir(),
            autostart: false,
            check_updates: true,
            notifications: true,
            locale: "es".to_string(),
        }
    }
}

impl DesktopConfig {
    /// Default config file location (`~/.config/midas/desktop.json` or OS equivalent).
    pub fn default_config_path() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("midas").join("desktop.json");
        }
        if let Ok(appdata) = std::env::var("APPDATA")
            && !appdata.trim().is_empty()
        {
            return PathBuf::from(appdata).join("Midas").join("desktop.json");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home)
                .join(".config")
                .join("midas")
                .join("desktop.json");
        }
        PathBuf::from("./desktop.json")
    }

    /// Load configuration from disk (or defaults if missing) and apply env overrides.
    pub fn load(path: Option<&Path>) -> Self {
        let cfg_path = path
            .map(Path::to_path_buf)
            .unwrap_or_else(Self::default_config_path);
        let mut cfg = std::fs::read_to_string(&cfg_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default();
        cfg.apply_env_overrides();
        cfg
    }

    /// Save configuration as pretty-printed JSON.
    #[allow(dead_code)]
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        std::fs::write(path, content)
    }

    /// Apply `MIDAS_DESKTOP_*` environment variable overrides.
    pub fn apply_env_overrides(&mut self) {
        if let Ok(v) = std::env::var("MIDAS_DESKTOP_MODE")
            && let Some(m) = DesktopMode::parse(&v)
        {
            self.mode = m;
        }
        if let Ok(v) = std::env::var("MIDAS_DESKTOP_REMOTE_URL")
            && !v.trim().is_empty()
        {
            self.remote_url = Some(v.trim().trim_end_matches('/').to_string());
        }
        if let Ok(v) = std::env::var("MIDAS_SYNC_TOKEN")
            && !v.trim().is_empty()
        {
            self.sync_token = Some(v.trim().to_string());
        }
        if let Ok(v) = std::env::var("MIDAS_DESKTOP_SYNC_INTERVAL_SECS")
            && let Ok(secs) = v.parse::<u64>()
        {
            self.sync_interval_secs = secs.max(10);
        }
        if let Ok(v) = std::env::var("MIDAS_DESKTOP_DATA_DIR")
            && !v.trim().is_empty()
        {
            self.data_dir = PathBuf::from(v.trim());
        }
        if let Ok(v) = std::env::var("MIDAS_DESKTOP_DEVICE_ID")
            && !v.trim().is_empty()
        {
            self.device_id = v.trim().to_string();
        }
        if let Ok(v) = std::env::var("MIDAS_DEFAULT_LANG")
            && !v.trim().is_empty()
        {
            self.locale = v.trim().to_ascii_lowercase();
        }
    }

    /// Validate configuration for the active mode.
    pub fn validate(&self) -> Result<(), String> {
        if matches!(self.mode, DesktopMode::SyncDocker | DesktopMode::Remote) {
            let url = self
                .remote_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("remote_url is required when mode is {:?}", self.mode))?;
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err("remote_url must start with http:// or https://".to_string());
            }
        }
        Ok(())
    }

    /// Serialize config as pretty JSON (with `sync_token` redacted for safe printing).
    pub fn to_redacted_json(&self) -> String {
        let mut cloned = self.clone();
        if cloned.sync_token.is_some() {
            cloned.sync_token = Some("***redacted***".to_string());
        }
        serde_json::to_string_pretty(&cloned).unwrap_or_else(|_| "{}".to_string())
    }
}

fn default_device_id() -> String {
    format!(
        "desktop-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    )
}

fn default_data_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("midas");
    }
    if let Ok(appdata) = std::env::var("LOCALAPPDATA")
        && !appdata.trim().is_empty()
    {
        return PathBuf::from(appdata).join("Midas");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("midas");
    }
    PathBuf::from("./data")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_local_and_valid() {
        let cfg = DesktopConfig::default();
        assert_eq!(cfg.mode, DesktopMode::Local);
        assert!(cfg.validate().is_ok());
        assert!(cfg.device_id.starts_with("desktop-"));
    }

    #[test]
    fn remote_and_sync_modes_require_http_url() {
        let mut cfg = DesktopConfig {
            mode: DesktopMode::Remote,
            ..Default::default()
        };
        assert!(cfg.validate().is_err());

        cfg.remote_url = Some("ftp://invalid.local".to_string());
        assert!(cfg.validate().is_err());

        cfg.remote_url = Some("https://midas.example.com".to_string());
        assert!(cfg.validate().is_ok());

        cfg.mode = DesktopMode::SyncDocker;
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn redacted_json_hides_sync_token() {
        let cfg = DesktopConfig {
            sync_token: Some("super-secret-token".to_string()),
            ..Default::default()
        };
        let json = cfg.to_redacted_json();
        assert!(!json.contains("super-secret-token"));
        assert!(json.contains("***redacted***"));
    }
}
