use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;

/// Returns a backup directory strictly outside the program install directory
/// (`<config_dir>/backups`, e.g. `%APPDATA%\Midas\backups` on Windows).
#[allow(dead_code)]
pub fn default_external_backup_root(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(|p| p.join("backups"))
        .unwrap_or_else(|| PathBuf::from("./backups"))
}

/// Detect whether the executable is running in portable mode.
/// Portable builds only notify about new versions and never self-install.
#[allow(dead_code)]
pub fn is_portable_install(exe_path: &Path) -> bool {
    if std::env::var("MIDAS_PORTABLE")
        .map(|v| v.trim() == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return true;
    }
    if let Some(name) = exe_path.file_name().and_then(|n| n.to_str())
        && name.to_ascii_lowercase().contains("portable")
    {
        return true;
    }
    if let Some(parent) = exe_path.parent()
        && (parent.join("portable.txt").exists() || parent.join(".portable").exists())
    {
        return true;
    }
    false
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst)
        .map_err(|e| format!("no se pudo crear carpeta {}: {e}", dst.display()))?;
    for entry in
        fs::read_dir(src).map_err(|e| format!("no se pudo leer carpeta {}: {e}", src.display()))?
    {
        let entry = entry.map_err(|e| format!("error leyendo entrada: {e}"))?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            fs::copy(&path, &target)
                .map_err(|e| format!("no se pudo copiar {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Create a complete, fail-closed backup of `finance.db`, `attachments/`, and `desktop.json`
/// outside the program folder, plus a one-click rollback script.
///
/// If copying any existing user file fails, returns `Err(...)` so the update MUST abort.
#[allow(dead_code)]
pub fn create_pre_update_backup(
    data_dir: &Path,
    config_path: &Path,
    backup_root: &Path,
    exe_path: Option<&Path>,
    old_version: &str,
    new_version: &str,
) -> Result<PathBuf, String> {
    let ts = Utc::now().format("%Y%m%d-%H%M%S");
    let folder = backup_root.join(format!("pre-update-v{old_version}-to-v{new_version}-{ts}"));
    fs::create_dir_all(&folder).map_err(|e| {
        format!(
            "no se pudo crear copia de seguridad en {}: {e}",
            folder.display()
        )
    })?;

    let db_src = data_dir.join("finance.db");
    if db_src.exists() {
        fs::copy(&db_src, folder.join("finance.db"))
            .map_err(|e| format!("fallo al copiar finance.db: {e}"))?;
    }

    let att_src = data_dir.join("attachments");
    if att_src.exists() && att_src.is_dir() {
        copy_dir_recursive(&att_src, &folder.join("attachments"))?;
    }

    if config_path.exists() {
        fs::copy(config_path, folder.join("desktop.json"))
            .map_err(|e| format!("fallo al copiar desktop.json: {e}"))?;
    }

    if let Some(exe) = exe_path
        && exe.exists()
    {
        let backup_exe_name = if cfg!(windows) {
            "midas-previous.exe"
        } else {
            "midas-previous"
        };
        let _ = fs::copy(exe, folder.join(backup_exe_name));
    }

    let rollback_txt = format!(
        "Copia de seguridad previa a actualizar Midas v{old_version} -> v{new_version}\n\
         \n\
         Para volver a la version anterior si la nueva no abre:\n\
         1. Cierra Midas completamente.\n\
         2. Ejecuta restaurar-backup.bat (Windows) o restaurar-backup.sh (Linux/macOS).\n\
         3. Si hace falta, reinstala el instalador anterior desde:\n\
            https://github.com/PabloRS98/Midas/releases/tag/v{old_version}\n\
         \n\
         Carpeta de datos: {}\n\
         Archivo de configuracion: {}\n",
        data_dir.display(),
        config_path.display()
    );
    fs::write(folder.join("ROLLBACK.txt"), rollback_txt)
        .map_err(|e| format!("no se pudo escribir ROLLBACK.txt: {e}"))?;

    let bat = format!(
        "@echo off\r\n\
         echo Restaurando copia de seguridad de Midas v{old_version}...\r\n\
         if exist \"%~dp0finance.db\" copy /Y \"%~dp0finance.db\" \"{}\\finance.db\"\r\n\
         if exist \"%~dp0desktop.json\" copy /Y \"%~dp0desktop.json\" \"{}\"\r\n\
         if exist \"%~dp0attachments\" xcopy /E /I /Y \"%~dp0attachments\" \"{}\\attachments\"\r\n\
         echo Listo. Tus datos de v{old_version} han sido restaurados.\r\n\
         pause\r\n",
        data_dir.display(),
        config_path.display(),
        data_dir.display()
    );
    fs::write(folder.join("restaurar-backup.bat"), bat)
        .map_err(|e| format!("no se pudo escribir restaurar-backup.bat: {e}"))?;

    let sh = format!(
        "#!/usr/bin/env sh\nset -e\n\
         DIR=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\n\
         [ -f \"$DIR/finance.db\" ] && cp -f \"$DIR/finance.db\" \"{}/finance.db\"\n\
         [ -f \"$DIR/desktop.json\" ] && cp -f \"$DIR/desktop.json\" \"{}\"\n\
         [ -d \"$DIR/attachments\" ] && rm -rf \"{}/attachments\" && cp -r \"$DIR/attachments\" \"{}/attachments\"\n\
         echo \"Listo. Tus datos de v{old_version} han sido restaurados.\"\n",
        data_dir.display(),
        config_path.display(),
        data_dir.display(),
        data_dir.display()
    );
    fs::write(folder.join("restaurar-backup.sh"), sh)
        .map_err(|e| format!("no se pudo escribir restaurar-backup.sh: {e}"))?;

    Ok(folder)
}

/// Restore `finance.db`, `attachments/`, and `desktop.json` from a pre-update backup folder.
#[allow(dead_code)]
pub fn restore_backup(
    backup_dir: &Path,
    data_dir: &Path,
    config_path: &Path,
) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("no se pudo crear {}: {e}", data_dir.display()))?;
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("no se pudo crear {}: {e}", parent.display()))?;
    }

    let db_bak = backup_dir.join("finance.db");
    if db_bak.exists() {
        fs::copy(&db_bak, data_dir.join("finance.db"))
            .map_err(|e| format!("fallo al restaurar finance.db: {e}"))?;
    }
    let att_bak = backup_dir.join("attachments");
    if att_bak.exists() && att_bak.is_dir() {
        let dst = data_dir.join("attachments");
        if dst.exists() {
            let _ = fs::remove_dir_all(&dst);
        }
        copy_dir_recursive(&att_bak, &dst)?;
    }
    let cfg_bak = backup_dir.join("desktop.json");
    if cfg_bak.exists() {
        fs::copy(&cfg_bak, config_path)
            .map_err(|e| format!("fallo al restaurar desktop.json: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("midas-upd-test-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn backup_and_restore_preserve_db_attachments_and_config() {
        let root = unique_temp_dir("roundtrip");
        let data_dir = root.join("data");
        let cfg_dir = root.join("config");
        let backup_root = default_external_backup_root(&cfg_dir.join("desktop.json"));
        fs::create_dir_all(data_dir.join("attachments")).unwrap();
        fs::create_dir_all(&cfg_dir).unwrap();

        let cfg_path = cfg_dir.join("desktop.json");
        fs::write(data_dir.join("finance.db"), b"test-db-v1").unwrap();
        fs::write(data_dir.join("attachments").join("doc.txt"), b"receipt-1").unwrap();
        fs::write(&cfg_path, br#"{"mode":"local"}"#).unwrap();

        let bak =
            create_pre_update_backup(&data_dir, &cfg_path, &backup_root, None, "2.0.3", "2.1.0")
                .unwrap();

        assert!(bak.join("finance.db").exists());
        assert!(bak.join("attachments").join("doc.txt").exists());
        assert!(bak.join("desktop.json").exists());
        assert!(bak.join("restaurar-backup.bat").exists());
        assert!(bak.join("restaurar-backup.sh").exists());
        assert!(bak.join("ROLLBACK.txt").exists());

        // Simulate broken data after a bad update
        fs::write(data_dir.join("finance.db"), b"corrupted").unwrap();
        fs::write(data_dir.join("attachments").join("doc.txt"), b"lost").unwrap();
        fs::write(&cfg_path, br#"{"broken":true}"#).unwrap();

        restore_backup(&bak, &data_dir, &cfg_path).unwrap();

        assert_eq!(
            fs::read(data_dir.join("finance.db")).unwrap(),
            b"test-db-v1"
        );
        assert_eq!(
            fs::read(data_dir.join("attachments").join("doc.txt")).unwrap(),
            b"receipt-1"
        );
        assert_eq!(fs::read(&cfg_path).unwrap(), br#"{"mode":"local"}"#);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn portable_detection_checks_name_and_marker() {
        let root = unique_temp_dir("portable");
        let normal_exe = root.join("midas-desktop.exe");
        let portable_exe = root.join("midas-2.0.3-windows-x64-portable.exe");
        fs::write(&normal_exe, b"").unwrap();
        fs::write(&portable_exe, b"").unwrap();

        assert!(!is_portable_install(&normal_exe));
        assert!(is_portable_install(&portable_exe));

        fs::write(root.join("portable.txt"), b"").unwrap();
        assert!(is_portable_install(&normal_exe));

        let _ = fs::remove_dir_all(&root);
    }
}
