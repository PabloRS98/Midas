use std::env;
use std::path::PathBuf;

/// Runtime configuration loaded from `MIDAS_*` env vars with `FINANCE_*` fallback.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub host: String,
    pub port: u16,
    pub db_path: PathBuf,
    pub backups_dir: PathBuf,
    pub attachments_dir: PathBuf,
    pub base_currency: String,
    pub enable_auth: bool,
    pub session_secret: String,
    pub session_ttl_secs: u64,
    pub cookie_secure: bool,
    pub backup_retention: usize,
    pub default_lang: String,
    pub default_theme: String,
    pub market_data_byok_alpha_vantage: Option<String>,
    pub market_data_byok_finnhub: Option<String>,
    pub market_data_byok_coingecko: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 8001,
            db_path: PathBuf::from("./data/midas.db"),
            backups_dir: PathBuf::from("./data/backups"),
            attachments_dir: PathBuf::from("./data/attachments"),
            base_currency: "EUR".to_string(),
            enable_auth: false,
            session_secret: String::new(),
            session_ttl_secs: 60 * 60 * 24 * 7,
            cookie_secure: false,
            backup_retention: 14,
            default_lang: "es".to_string(),
            default_theme: "midnight-blue".to_string(),
            market_data_byok_alpha_vantage: None,
            market_data_byok_finnhub: None,
            market_data_byok_coingecko: None,
        }
    }
}

fn env_any(keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| env::var(k).ok().filter(|v| !v.trim().is_empty()))
}

fn parse_bool(val: &str, default: bool) -> bool {
    match val.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "si" | "sí" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

impl AppConfig {
    /// Load configuration from process environment using `MIDAS_*` with `FINANCE_*` fallback.
    pub fn from_env() -> Self {
        let _ = dotenvy::dotenv();
        Self::from_lookup_any(env_any)
    }

    /// Load configuration using a custom two-key lookup closure (useful for tests).
    pub fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str, &str) -> Option<String>,
    {
        Self::from_lookup_any(|keys| match keys {
            [m, f, ..] => lookup(m, f),
            [m] => lookup(m, m),
            [] => None,
        })
    }

    /// Load configuration using a custom multi-key lookup closure (checks keys in priority order).
    pub fn from_lookup_any<F>(lookup: F) -> Self
    where
        F: Fn(&[&str]) -> Option<String>,
    {
        let mut cfg = Self::default();

        if let Some(v) = lookup(&[
            "MIDAS_HOST",
            "MIDAS_BIND",
            "FINANCE_HOST",
            "FINANCE_BIND",
            "HOST",
        ]) {
            cfg.host = v;
        }
        if let Some(v) = lookup(&["MIDAS_PORT", "FINANCE_PORT", "PORT"])
            && let Ok(p) = v.parse::<u16>()
        {
            cfg.port = p;
        }
        if let Some(v) = lookup(&["MIDAS_DB_PATH", "FINANCE_DB_PATH", "DB_PATH"]) {
            cfg.db_path = PathBuf::from(v);
        }
        if let Some(v) = lookup(&["MIDAS_BACKUPS_DIR", "FINANCE_BACKUPS_DIR", "BACKUPS_DIR"]) {
            cfg.backups_dir = PathBuf::from(v);
        } else if let Some(parent) = cfg.db_path.parent() {
            cfg.backups_dir = parent.join("backups");
        }
        if let Some(v) = lookup(&[
            "MIDAS_ATTACHMENTS_DIR",
            "FINANCE_ATTACHMENTS_DIR",
            "ATTACHMENTS_DIR",
        ]) {
            cfg.attachments_dir = PathBuf::from(v);
        } else if let Some(parent) = cfg.db_path.parent() {
            cfg.attachments_dir = parent.join("attachments");
        }
        if let Some(v) = lookup(&["MIDAS_BASE_CURRENCY", "FINANCE_BASE_CURRENCY"]) {
            cfg.base_currency = v.trim().to_ascii_uppercase();
        }
        if let Some(v) = lookup(&["MIDAS_ENABLE_AUTH", "FINANCE_ENABLE_AUTH"]) {
            cfg.enable_auth = parse_bool(&v, cfg.enable_auth);
        }
        if let Some(v) = lookup(&["MIDAS_SESSION_SECRET", "FINANCE_SESSION_SECRET"]) {
            cfg.session_secret = v;
        }
        if let Some(v) = lookup(&["MIDAS_SESSION_TTL_SECS", "FINANCE_SESSION_TTL_SECS"])
            && let Ok(t) = v.parse::<u64>()
        {
            cfg.session_ttl_secs = t.max(60);
        }
        if let Some(v) = lookup(&["MIDAS_COOKIE_SECURE", "FINANCE_COOKIE_SECURE"]) {
            cfg.cookie_secure = parse_bool(&v, cfg.cookie_secure);
        }
        if let Some(v) = lookup(&["MIDAS_BACKUP_RETENTION", "FINANCE_BACKUP_RETENTION"])
            && let Ok(r) = v.parse::<usize>()
        {
            cfg.backup_retention = r.max(1);
        }
        if let Some(v) = lookup(&["MIDAS_DEFAULT_LANG", "FINANCE_DEFAULT_LANG"]) {
            cfg.default_lang = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = lookup(&["MIDAS_DEFAULT_THEME", "FINANCE_DEFAULT_THEME"]) {
            cfg.default_theme = v.trim().to_ascii_lowercase();
        }
        cfg.market_data_byok_alpha_vantage =
            lookup(&["MIDAS_ALPHA_VANTAGE_KEY", "FINANCE_ALPHA_VANTAGE_KEY"]);
        cfg.market_data_byok_finnhub = lookup(&["MIDAS_FINNHUB_KEY", "FINANCE_FINNHUB_KEY"]);
        cfg.market_data_byok_coingecko = lookup(&["MIDAS_COINGECKO_KEY", "FINANCE_COINGECKO_KEY"]);

        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn midas_env_overrides_finance_fallback() {
        let mut map = HashMap::new();
        map.insert("FINANCE_PORT", "9000");
        map.insert("MIDAS_PORT", "9001");
        map.insert("FINANCE_BASE_CURRENCY", "usd");
        map.insert("FINANCE_ENABLE_AUTH", "true");

        let cfg = AppConfig::from_lookup(|m, f| {
            map.get(m).or_else(|| map.get(f)).map(|s| (*s).to_string())
        });
        assert_eq!(cfg.port, 9001);
        assert_eq!(cfg.base_currency, "USD");
        assert!(cfg.enable_auth);
    }

    #[test]
    fn host_and_port_aliases_are_accepted() {
        let mut map = HashMap::new();
        map.insert("HOST", "0.0.0.0");
        map.insert("PORT", "8080");
        let cfg = AppConfig::from_lookup_any(|keys| {
            keys.iter()
                .find_map(|k| map.get(k).map(|v| (*v).to_string()))
        });
        assert_eq!(cfg.host, "0.0.0.0");
        assert_eq!(cfg.port, 8080);

        map.insert("FINANCE_BIND", "127.0.0.2");
        map.insert("FINANCE_PORT", "8081");
        let cfg2 = AppConfig::from_lookup_any(|keys| {
            keys.iter()
                .find_map(|k| map.get(k).map(|v| (*v).to_string()))
        });
        assert_eq!(cfg2.host, "127.0.0.2");
        assert_eq!(cfg2.port, 8081);

        map.insert("MIDAS_BIND", "10.0.0.1");
        let cfg3 = AppConfig::from_lookup_any(|keys| {
            keys.iter()
                .find_map(|k| map.get(k).map(|v| (*v).to_string()))
        });
        assert_eq!(cfg3.host, "10.0.0.1");
    }

    #[test]
    fn defaults_are_safe() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, 8001);
        assert_eq!(cfg.base_currency, "EUR");
        assert!(!cfg.enable_auth);
    }
}
