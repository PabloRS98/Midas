# Cómo publicar una nueva versión de Midas

Esta guía explica en pasos cortos cómo sacar una nueva versión (por ejemplo `v2.1.0`) para que la app de escritorio se actualice sola y de forma segura.

## Antes de empezar (ya configurado)
- La **clave privada de firma** vive únicamente fuera del repositorio y en el secreto de GitHub Actions `TAURI_SIGNING_PRIVATE_KEY` (con `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`).
- La **clave pública** está guardada en `crates/midas-desktop/tauri.conf.json` (`plugins.updater.pubkey`).
- **Nunca** subas ni pegues la clave privada en el repositorio.

## Pasos para publicar una versión nueva

1. **Sube el número de versión** (mismo número en los 2 archivos):
   - `Cargo.toml` → `version = "2.1.0"`
   - `crates/midas-desktop/tauri.conf.json` → `"version": "2.1.0"`

2. **Comprueba que todo está bien** (de uno en uno para no saturar el PC):
   ```bash
   cargo fmt --all -- --check
   cargo clippy -j 1 --workspace -- -D warnings
   cargo test -j 1 --workspace
   ```

3. **Guarda y sube los cambios + el tag**:
   ```bash
   git add Cargo.toml Cargo.lock crates/midas-desktop/tauri.conf.json
   git commit -m "chore: release v2.1.0"
   git push origin main
   git tag -a v2.1.0 -m "Midas v2.1.0"
   git push origin v2.1.0
   ```

4. **Espera a GitHub Actions (`Release`)**:
   - Compila y firma automáticamente los instaladores de Windows (`.exe` NSIS y `.msi`), Linux (`.deb` y `.AppImage`), macOS (`.dmg`) y el portable de Windows.
   - Genera `latest.json` (usado por `tauri-plugin-updater`), `SHA256SUMS.txt` y la imagen Docker multi-arch en GHCR.

5. **Qué verán los usuarios**:
   - Al abrir Midas (o al pulsar **Buscar actualizaciones** en el icono de bandeja), aparecerá el aviso **«¿Actualizar Midas?»**.
   - Antes de instalar, Midas hace una **copia de seguridad automática** de `finance.db`, `attachments/` y `desktop.json` fuera de la carpeta del programa (`%APPDATA%\Midas\backups\pre-update-...`). Si la copia falla, **no actualiza**.
   - Si algo sale mal con la nueva versión, basta con cerrar Midas y ejecutar `restaurar-backup.bat` (Windows) o `restaurar-backup.sh` (Linux/macOS) dentro de esa carpeta de copia de seguridad.
   - La **versión portable** nunca instala nada sola: solo avisa de que hay versión nueva.
