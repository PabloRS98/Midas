use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use rand::rngs::OsRng;
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::{MidasError, Result};

type HmacSha256 = Hmac<Sha256>;

/// Hash a new password using Argon2id.
pub fn hash_password_argon2id(password: &str) -> Result<String> {
    if password.is_empty() {
        return Err(MidasError::Validation(
            "password cannot be empty".to_string(),
        ));
    }
    let salt = SaltString::generate(&mut OsRng);
    let params = Params::default();
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| MidasError::Crypto(format!("argon2id hash failed: {e}")))?
        .to_string();
    Ok(hash)
}

/// Verify a password against either:
/// - Modern Argon2id PHC string (`$argon2id$...`)
/// - Legacy Python v1 PBKDF2-HMAC-SHA256 string (`iter$salt_hex$hash_hex`)
///
/// Uses constant-time comparison for legacy hashes.
pub fn verify_password(password: &str, stored_hash: &str) -> Result<bool> {
    if stored_hash.starts_with("$argon2") {
        let parsed = PasswordHash::new(stored_hash)
            .map_err(|e| MidasError::Crypto(format!("invalid argon2 hash format: {e}")))?;
        return Ok(Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok());
    }

    // Legacy v1 format: iter$salt_hex$hash_hex
    verify_legacy_pbkdf2(password, stored_hash)
}

/// Verify legacy Python v1 `PBKDF2-HMAC-SHA256` hash (`iter$salt_hex$hash_hex`).
pub fn verify_legacy_pbkdf2(password: &str, stored_hash: &str) -> Result<bool> {
    let parts: Vec<&str> = stored_hash.split('$').collect();
    if parts.len() != 3 {
        return Err(MidasError::Auth(
            "unsupported password hash format".to_string(),
        ));
    }
    let iterations: u32 = parts[0]
        .parse()
        .map_err(|_| MidasError::Auth("invalid pbkdf2 iteration count".to_string()))?;
    if iterations == 0 || iterations > 5_000_000 {
        return Err(MidasError::Auth(
            "pbkdf2 iteration count out of bounds".to_string(),
        ));
    }
    let salt = hex::decode(parts[1])
        .map_err(|_| MidasError::Auth("invalid pbkdf2 salt hex".to_string()))?;
    let expected = hex::decode(parts[2])
        .map_err(|_| MidasError::Auth("invalid pbkdf2 hash hex".to_string()))?;

    let mut derived = vec![0u8; expected.len()];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iterations, &mut derived);
    Ok(derived.ct_eq(&expected).into())
}

/// Returns `true` if `stored_hash` uses the legacy PBKDF2 format and should be
/// rehashed to Argon2id on successful login.
pub fn needs_rehash(stored_hash: &str) -> bool {
    !stored_hash.starts_with("$argon2id$")
}

/// Claims encoded in the HMAC-SHA256 signed session cookie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionClaims {
    pub user_id: i64,
    pub session_version: i64,
    pub exp_unix: u64,
}

/// Sign `(user_id, session_version, exp_unix)` into a compact cookie token `payload_b64.sig_b64`.
pub fn sign_session(
    secret: &[u8],
    user_id: i64,
    session_version: i64,
    ttl_secs: u64,
) -> Result<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| MidasError::Crypto(format!("system clock error: {e}")))?
        .as_secs();
    let exp_unix = now.saturating_add(ttl_secs);
    sign_session_at(secret, user_id, session_version, exp_unix)
}

pub fn sign_session_at(
    secret: &[u8],
    user_id: i64,
    session_version: i64,
    exp_unix: u64,
) -> Result<String> {
    if secret.is_empty() {
        return Err(MidasError::Auth("session secret is empty".to_string()));
    }
    let payload = format!("{user_id}:{session_version}:{exp_unix}");
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload.as_bytes());
    let mut mac = HmacSha256::new_from_slice(secret)
        .map_err(|e| MidasError::Crypto(format!("hmac init error: {e}")))?;
    mac.update(payload_b64.as_bytes());
    let sig = mac.finalize().into_bytes();
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig);
    Ok(format!("{payload_b64}.{sig_b64}"))
}

/// Verify an HMAC-SHA256 signed session cookie against `secret` and current unix time.
pub fn verify_session(secret: &[u8], token: &str) -> Result<SessionClaims> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| MidasError::Crypto(format!("system clock error: {e}")))?
        .as_secs();
    verify_session_at(secret, token, now)
}

pub fn verify_session_at(secret: &[u8], token: &str, now_unix: u64) -> Result<SessionClaims> {
    if secret.is_empty() {
        return Err(MidasError::Auth("session secret is empty".to_string()));
    }
    let (payload_b64, sig_b64) = token
        .split_once('.')
        .ok_or_else(|| MidasError::Auth("malformed session token".to_string()))?;

    let provided_sig = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| MidasError::Auth("invalid signature encoding".to_string()))?;

    let mut mac = HmacSha256::new_from_slice(secret)
        .map_err(|e| MidasError::Crypto(format!("hmac init error: {e}")))?;
    mac.update(payload_b64.as_bytes());
    let expected_sig = mac.finalize().into_bytes();

    if !bool::from(provided_sig.ct_eq(&expected_sig)) {
        return Err(MidasError::Auth("invalid session signature".to_string()));
    }

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| MidasError::Auth("invalid payload encoding".to_string()))?;
    let payload = std::str::from_utf8(&payload_bytes)
        .map_err(|_| MidasError::Auth("invalid payload utf8".to_string()))?;

    let mut parts = payload.split(':');
    let user_id: i64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| MidasError::Auth("invalid user_id in token".to_string()))?;
    let session_version: i64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| MidasError::Auth("invalid session_version in token".to_string()))?;
    let exp_unix: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| MidasError::Auth("invalid exp in token".to_string()))?;
    if parts.next().is_some() {
        return Err(MidasError::Auth("unexpected extra token field".to_string()));
    }

    if exp_unix <= now_unix {
        return Err(MidasError::Auth("session expired".to_string()));
    }

    Ok(SessionClaims {
        user_id,
        session_version,
        exp_unix,
    })
}

/// Simple in-memory login rate limiter (sliding window per key/IP).
pub struct LoginRateLimiter {
    max_attempts: usize,
    window: Duration,
    attempts: Mutex<HashMap<String, Vec<Instant>>>,
}

impl LoginRateLimiter {
    pub fn new(max_attempts: usize, window: Duration) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            window,
            attempts: Mutex::new(HashMap::new()),
        }
    }

    /// Check if `key` may attempt login now. Returns `Err(RateLimited)` if exceeded.
    pub fn check(&self, key: &str) -> Result<()> {
        let now = Instant::now();
        let mut map = self.attempts.lock().expect("rate limiter mutex poisoned");
        let entry = map.entry(key.to_string()).or_default();
        entry.retain(|t| now.duration_since(*t) < self.window);
        if entry.len() >= self.max_attempts {
            let oldest = entry.first().copied().unwrap_or(now);
            let wait = self
                .window
                .saturating_sub(now.duration_since(oldest))
                .as_secs()
                .max(1);
            return Err(MidasError::RateLimited {
                retry_after_secs: wait,
            });
        }
        Ok(())
    }

    /// Record a failed login attempt for `key`.
    pub fn record_failure(&self, key: &str) {
        let now = Instant::now();
        let mut map = self.attempts.lock().expect("rate limiter mutex poisoned");
        let entry = map.entry(key.to_string()).or_default();
        entry.retain(|t| now.duration_since(*t) < self.window);
        entry.push(now);
    }

    /// Clear recorded failures for `key` after successful login.
    pub fn reset(&self, key: &str) {
        let mut map = self.attempts.lock().expect("rate limiter mutex poisoned");
        map.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2id_roundtrip() {
        let h = hash_password_argon2id("s3cure-passphrase!").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(!needs_rehash(&h));
        assert!(verify_password("s3cure-passphrase!", &h).unwrap());
        assert!(!verify_password("wrong", &h).unwrap());
    }

    #[test]
    fn legacy_pbkdf2_verification() {
        let salt = b"0123456789abcdef";
        let mut dk = [0u8; 32];
        pbkdf2_hmac::<Sha256>(b"legacy-pass", salt, 1000, &mut dk);
        let stored = format!("1000${}${}", hex::encode(salt), hex::encode(dk));
        assert!(needs_rehash(&stored));
        assert!(verify_password("legacy-pass", &stored).unwrap());
        assert!(!verify_password("wrong-pass", &stored).unwrap());
    }

    #[test]
    fn session_sign_and_verify() {
        let secret = b"super-secret-signing-key-32bytes";
        let tok = sign_session_at(secret, 42, 3, 2000).unwrap();
        let claims = verify_session_at(secret, &tok, 1500).unwrap();
        assert_eq!(claims.user_id, 42);
        assert_eq!(claims.session_version, 3);
        assert_eq!(claims.exp_unix, 2000);
        assert!(verify_session_at(secret, &tok, 2000).is_err());
        assert!(verify_session_at(b"other-secret", &tok, 1500).is_err());
    }

    #[test]
    fn rate_limiter_blocks_after_max_attempts() {
        let rl = LoginRateLimiter::new(2, Duration::from_secs(60));
        assert!(rl.check("127.0.0.1").is_ok());
        rl.record_failure("127.0.0.1");
        assert!(rl.check("127.0.0.1").is_ok());
        rl.record_failure("127.0.0.1");
        assert!(matches!(
            rl.check("127.0.0.1"),
            Err(MidasError::RateLimited { .. })
        ));
        rl.reset("127.0.0.1");
        assert!(rl.check("127.0.0.1").is_ok());
    }
}
