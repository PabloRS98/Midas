use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use midas_core::auth::LoginRateLimiter;
use midas_core::config::AppConfig;
use midas_core::updater::{CURRENT_VERSION, RELEASES_URL, is_dev_executable_path};
use rand::RngCore;
use rand::rngs::OsRng;
use rusqlite::Connection;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Cached FX rates from a base currency to target currencies.
#[derive(Debug, Clone)]
pub struct FxCacheEntry {
    pub fetched_at: Instant,
    pub rates: HashMap<String, Decimal>,
}

/// Cached evolution series for dashboard charts.
#[derive(Debug, Clone)]
pub struct EvolutionCacheEntry {
    pub fetched_at: Instant,
    pub json: String,
}

/// Runtime state of the GitHub Releases auto-updater.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRuntimeState {
    pub status: String,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_url: String,
    pub asset_name: Option<String>,
    pub download_url: Option<String>,
    pub sums_url: Option<String>,
    pub error: Option<String>,
    pub can_self_update: bool,
}

impl Default for UpdateRuntimeState {
    fn default() -> Self {
        let can_self_update = cfg!(windows)
            && std::env::current_exe()
                .map(|p| !is_dev_executable_path(&p))
                .unwrap_or(false);
        Self {
            status: "idle".to_string(),
            current_version: CURRENT_VERSION.to_string(),
            latest_version: None,
            release_url: RELEASES_URL.to_string(),
            asset_name: None,
            download_url: None,
            sums_url: None,
            error: None,
            can_self_update,
        }
    }
}

/// All 7 supported visual themes for Midas v2.0.
pub const THEMES: &[(&str, &str)] = &[
    ("midnight-blue", "Midnight Blue"),
    ("midas-dark", "Midas Dark"),
    ("oled-black", "OLED Black"),
    ("nordic-slate", "Nordic Slate"),
    ("vintage-light", "Vintage Light"),
    ("olympus-light", "Olympus Light"),
    ("clean-light", "Clean Light"),
];

pub fn is_valid_theme(theme: &str) -> bool {
    THEMES.iter().any(|(id, _)| *id == theme)
}

/// Shared application state injected into Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub conn: Arc<Mutex<Connection>>,
    pub config: AppConfig,
    pub rate_limiter: Arc<LoginRateLimiter>,
    pub session_secret: Arc<Vec<u8>>,
    pub allowed_hosts: Arc<Vec<String>>,
    pub trusted_origins: Arc<Vec<String>>,
    pub fx_cache: Arc<Mutex<Option<FxCacheEntry>>>,
    pub evolution_cache: Arc<Mutex<HashMap<String, EvolutionCacheEntry>>>,
    pub update_state: Arc<Mutex<UpdateRuntimeState>>,
    pub http_client: reqwest::Client,
    pub demo_mode: bool,
}

impl AppState {
    pub fn new(conn: Connection, config: AppConfig) -> std::io::Result<Self> {
        let secret = load_or_create_session_secret(&config)?;
        let allowed_hosts = parse_csv_env("MIDAS_ALLOWED_HOSTS", "ALLOWED_HOSTS");
        let trusted_origins = parse_csv_env("MIDAS_TRUSTED_ORIGINS", "TRUSTED_ORIGINS");
        let demo_mode = std::env::var("MIDAS_DEMO_MODE")
            .ok()
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("Midas/2.0")
            .build()
            .unwrap_or_default();

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            config,
            rate_limiter: Arc::new(LoginRateLimiter::new(8, Duration::from_secs(300))),
            session_secret: Arc::new(secret),
            allowed_hosts: Arc::new(allowed_hosts),
            trusted_origins: Arc::new(trusted_origins),
            fx_cache: Arc::new(Mutex::new(None)),
            evolution_cache: Arc::new(Mutex::new(HashMap::new())),
            update_state: Arc::new(Mutex::new(UpdateRuntimeState::default())),
            http_client,
            demo_mode,
        })
    }

    /// Read an `app_settings` key if present.
    pub fn get_setting(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            [key],
            |r| r.get(0),
        )
        .ok()
    }

    /// Upsert an `app_settings` key.
    pub fn set_setting(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        conn.execute(
            "INSERT INTO app_settings (key, value, updated_at)
             VALUES (?1, ?2, CURRENT_TIMESTAMP)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = CURRENT_TIMESTAMP",
            rusqlite::params![key, value],
        )?;
        Ok(())
    }

    /// Return whether new user registration is currently enabled.
    pub fn allow_registration(&self) -> bool {
        self.get_setting("allow_registration")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(true)
    }

    /// Invalidate evolution cache for a user (or all users).
    pub fn invalidate_evolution_cache(&self) {
        if let Ok(mut cache) = self.evolution_cache.lock() {
            cache.clear();
        }
    }
}

fn parse_csv_env(primary: &str, fallback: &str) -> Vec<String> {
    std::env::var(primary)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            std::env::var(fallback)
                .ok()
                .filter(|v| !v.trim().is_empty())
        })
        .map(|s| {
            s.split(',')
                .map(|p| p.trim().to_ascii_lowercase())
                .filter(|p| !p.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Load session signing secret from env or `<data_dir>/.clave-sesion` (0600 on Unix),
/// generating a cryptographically random 32-byte secret on first run.
pub fn load_or_create_session_secret(config: &AppConfig) -> std::io::Result<Vec<u8>> {
    if !config.session_secret.trim().is_empty() {
        return Ok(config.session_secret.as_bytes().to_vec());
    }
    let data_dir = config
        .db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(data_dir)?;
    let key_path = data_dir.join(".clave-sesion");
    if key_path.exists() {
        let content = std::fs::read_to_string(&key_path)?;
        let trimmed = content.trim();
        if let Ok(bytes) = hex::decode(trimmed)
            && bytes.len() >= 16
        {
            return Ok(bytes);
        }
        if trimmed.len() >= 16 {
            return Ok(trimmed.as_bytes().to_vec());
        }
    }

    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    let hex_key = hex::encode(key);
    std::fs::write(&key_path, &hex_key)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(key.to_vec())
}
