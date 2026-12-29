use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use rand::RngCore;
use rand::rngs::OsRng;
use rusqlite::{Connection, backup::Backup};
use serde::{Deserialize, Serialize};

use crate::db::integrity_check;
use crate::{MidasError, Result};

const MAGIC_HEADER: &[u8] = b"MIDASENC1";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;

/// Perform an online SQLite backup into `dest_path`, verify integrity, and restrict permissions.
pub fn create_online_backup(src: &Connection, dest_path: &Path) -> Result<()> {
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut dst = Connection::open(dest_path)?;
    {
        let backup = Backup::new(src, &mut dst)?;
        backup.run_to_completion(100, std::time::Duration::from_millis(10), None)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dest_path, std::fs::Permissions::from_mode(0o600))?;
    }
    if !integrity_check(&dst)? {
        return Err(MidasError::Migration(
            "backup failed integrity check".to_string(),
        ));
    }
    Ok(())
}

/// Rotate backup files in `dir`, keeping only the newest `keep` files matching `prefix`.
pub fn rotate_backups(dir: &Path, prefix: &str, keep: usize) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.starts_with(prefix) {
            continue;
        }
        let mtime = entry
            .metadata()?
            .modified()
            .unwrap_or(std::time::UNIX_EPOCH);
        files.push((mtime, path));
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut removed = 0usize;
    for (_, path) in files.into_iter().skip(keep) {
        std::fs::remove_file(path)?;
        removed += 1;
    }
    Ok(removed)
}

fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; 32]> {
    let params = Params::default();
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; 32];
    argon2
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| MidasError::Crypto(format!("key derivation failed: {e}")))?;
    Ok(key)
}

/// Encrypt bytes with `ChaCha20-Poly1305` using a key derived from `password` via `Argon2id`.
pub fn encrypt_bytes(plaintext: &[u8], password: &str) -> Result<Vec<u8>> {
    if password.is_empty() {
        return Err(MidasError::Validation(
            "encryption password cannot be empty".to_string(),
        ));
    }
    let mut salt = [0u8; SALT_LEN];
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce_bytes);

    let key = derive_key(password, &salt)?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|e| MidasError::Crypto(format!("cipher init error: {e}")))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| MidasError::Crypto(format!("encryption failed: {e}")))?;

    let mut out = Vec::with_capacity(MAGIC_HEADER.len() + SALT_LEN + NONCE_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC_HEADER);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypt bytes produced by `encrypt_bytes`.
pub fn decrypt_bytes(blob: &[u8], password: &str) -> Result<Vec<u8>> {
    let header_len = MAGIC_HEADER.len() + SALT_LEN + NONCE_LEN;
    if blob.len() < header_len || &blob[..MAGIC_HEADER.len()] != MAGIC_HEADER {
        return Err(MidasError::Crypto(
            "invalid encrypted backup header".to_string(),
        ));
    }
    let salt = &blob[MAGIC_HEADER.len()..MAGIC_HEADER.len() + SALT_LEN];
    let nonce_bytes = &blob[MAGIC_HEADER.len() + SALT_LEN..header_len];
    let ciphertext = &blob[header_len..];

    let key = derive_key(password, salt)?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|e| MidasError::Crypto(format!("cipher init error: {e}")))?;
    let nonce = Nonce::from_slice(nonce_bytes);
    cipher.decrypt(nonce, ciphertext).map_err(|_| {
        MidasError::Crypto("decryption failed: wrong password or corrupted data".to_string())
    })
}

/// Portable JSON v2 export envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonExportV2 {
    pub schema_version: String,
    pub exported_at: String,
    pub tables: serde_json::Value,
}

pub fn serialize_json_v2(tables: serde_json::Value) -> Result<String> {
    let env = JsonExportV2 {
        schema_version: "midas_v2_0001".to_string(),
        exported_at: chrono::Utc::now().to_rfc3339(),
        tables,
    };
    Ok(serde_json::to_string_pretty(&env)?)
}

pub fn parse_json_v2(json: &str) -> Result<JsonExportV2> {
    let env: JsonExportV2 = serde_json::from_str(json)?;
    if !env.schema_version.starts_with("midas_v2") {
        return Err(MidasError::Validation(format!(
            "unsupported JSON export schema '{}'",
            env.schema_version
        )));
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;
    use crate::migrations::migrate;
    use tempfile::tempdir;

    #[test]
    fn backup_encrypt_decrypt_and_json_v2() {
        let dir = tempdir().unwrap();
        let mut conn = open_in_memory().unwrap();
        migrate(&mut conn, None).unwrap();

        let bkp = dir.path().join("midas-test.db");
        create_online_backup(&conn, &bkp).unwrap();
        assert!(bkp.exists());

        let raw = std::fs::read(&bkp).unwrap();
        let enc = encrypt_bytes(&raw, "test-pass-123").unwrap();
        assert!(decrypt_bytes(&enc, "wrong-pass").is_err());
        let dec = decrypt_bytes(&enc, "test-pass-123").unwrap();
        assert_eq!(dec, raw);

        let j = serialize_json_v2(serde_json::json!({"ok": true})).unwrap();
        let parsed = parse_json_v2(&j).unwrap();
        assert_eq!(parsed.tables["ok"], true);
    }
}
