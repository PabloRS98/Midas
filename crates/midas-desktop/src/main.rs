#![cfg_attr(
    all(not(debug_assertions), target_os = "windows", feature = "gui"),
    windows_subsystem = "windows"
)]

mod config;
mod sync_client;
mod update_safety;

use std::net::SocketAddr;
use std::process::ExitCode;

use config::{DesktopConfig, DesktopMode};
use midas_core::config::AppConfig;
use midas_core::db::open_db;
use midas_core::migrations::migrate;
use midas_server::build_router;
use midas_server::scheduler::spawn_scheduler;
use midas_server::state::AppState;
use tracing_subscriber::EnvFilter;

fn build_embedded_app_config(desktop: &DesktopConfig) -> AppConfig {
    let mut app_cfg = AppConfig::from_env();
    app_cfg.host = "127.0.0.1".to_string();
    app_cfg.port = 0; // Ephemeral port on loopback.
    app_cfg.db_path = desktop.data_dir.join("finance.db");
    app_cfg.backups_dir = desktop.data_dir.join("backups");
    app_cfg.attachments_dir = desktop.data_dir.join("attachments");
    app_cfg.default_lang = desktop.locale.clone();
    app_cfg
}

async fn start_embedded_server(desktop: &DesktopConfig) -> Result<(SocketAddr, AppState), String> {
    std::fs::create_dir_all(&desktop.data_dir)
        .map_err(|e| format!("failed to create data dir: {e}"))?;
    let app_cfg = build_embedded_app_config(desktop);

    let mut conn = open_db(&app_cfg.db_path).map_err(|e| format!("failed to open db: {e}"))?;
    migrate(&mut conn, Some(&app_cfg.backups_dir))
        .map_err(|e| format!("database migration failed: {e}"))?;

    let state = AppState::new(conn, app_cfg).map_err(|e| format!("state init failed: {e}"))?;
    spawn_scheduler(state.clone());

    let app = build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("failed to bind loopback port: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("failed to read local addr: {e}"))?;

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!(error = %e, "embedded midas-server exited with error");
        }
    });

    Ok((addr, state))
}

fn spawn_sync_loop(desktop: DesktopConfig, state: AppState) {
    let Some(remote_url) = desktop.remote_url.clone() else {
        return;
    };
    let client = sync_client::SyncClient::new(remote_url, desktop.sync_token.clone());
    let interval = std::time::Duration::from_secs(desktop.sync_interval_secs.max(10));

    tokio::spawn(async move {
        let mut last_remote_id = 0i64;
        let mut last_local_id = 0i64;
        loop {
            let result = {
                let conn = state.conn.lock().expect("db mutex poisoned");
                // Snapshot remote/local sync state using blocking-free short lock per step isn't needed
                // because sync_roundtrip only runs inside this background loop.
                // Run local changelog query + ingest via SyncClient helper.
                let _ = &*conn;
                Ok::<(), String>(())
            };
            let _ = result;

            if let Ok((remote_changes, new_remote_id)) = client.pull_changes(last_remote_id).await {
                if !remote_changes.is_empty() {
                    let conn = state.conn.lock().expect("db mutex poisoned");
                    let _ = midas_core::sync::ingest_remote_changes(&conn, &remote_changes);
                }
                last_remote_id = new_remote_id;
            }

            let local_changes = {
                let conn = state.conn.lock().expect("db mutex poisoned");
                midas_core::sync::changes_since(&conn, last_local_id).unwrap_or_default()
            };
            if !local_changes.is_empty() {
                let next_local_id = local_changes.last().map(|c| c.id).unwrap_or(last_local_id);
                if client.push_changes(&local_changes).await.is_ok() {
                    last_local_id = next_local_id;
                }
            }

            tokio::time::sleep(interval).await;
        }
    });
}

#[cfg(feature = "gui")]
async fn check_and_prompt_update(
    app: tauri::AppHandle,
    desktop: DesktopConfig,
    cfg_path: std::path::PathBuf,
    manual: bool,
) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    use tauri_plugin_updater::UpdaterExt;

    let updater_builder = match app.updater() {
        Ok(u) => u,
        Err(e) => {
            if manual {
                app.dialog()
                    .message(format!(
                        "No se pudo iniciar el comprobador de actualizaciones: {e}"
                    ))
                    .title("Midas")
                    .kind(MessageDialogKind::Error)
                    .blocking_show();
            }
            return;
        }
    };

    let update = match updater_builder.check().await {
        Ok(Some(u)) => u,
        Ok(None) => {
            if manual {
                app.dialog()
                    .message(format!(
                        "Midas está actualizado (v{}).",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .title("Buscar actualizaciones")
                    .kind(MessageDialogKind::Info)
                    .blocking_show();
            }
            return;
        }
        Err(e) => {
            tracing::warn!(error = %e, "updater check failed");
            if manual {
                app.dialog()
                    .message(format!("No se pudo comprobar si hay actualizaciones: {e}"))
                    .title("Buscar actualizaciones")
                    .kind(MessageDialogKind::Error)
                    .blocking_show();
            }
            return;
        }
    };

    let new_ver = update.version.clone();
    let current_exe = std::env::current_exe().ok();

    if current_exe
        .as_deref()
        .is_some_and(update_safety::is_portable_install)
    {
        app.dialog()
            .message(format!(
                "Hay una nueva versión disponible (v{new_ver}).\n\nEstás usando la versión portable, por lo que no se instala automáticamente.\nDescárgala desde:\nhttps://github.com/PabloRS98/Midas/releases/latest"
            ))
            .title("Nueva versión de Midas")
            .kind(MessageDialogKind::Info)
            .blocking_show();
        return;
    }

    let confirmed = app
        .dialog()
        .message(format!(
            "Hay una nueva versión de Midas (v{new_ver}).\n\nSe hará una copia de seguridad de tus datos fuera de la carpeta del programa antes de instalar.\n\n¿Actualizar ahora?"
        ))
        .title("¿Actualizar Midas?")
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::YesNo)
        .blocking_show();

    if !confirmed {
        return;
    }

    let backup_root = update_safety::default_external_backup_root(&cfg_path);
    if let Err(e) = update_safety::create_pre_update_backup(
        &desktop.data_dir,
        &cfg_path,
        &backup_root,
        current_exe.as_deref(),
        env!("CARGO_PKG_VERSION"),
        &new_ver,
    ) {
        app.dialog()
            .message(format!(
                "No se pudo crear la copia de seguridad previa. Por seguridad, NO se ha actualizado Midas.\n\nDetalle: {e}"
            ))
            .title("Actualización cancelada")
            .kind(MessageDialogKind::Error)
            .blocking_show();
        return;
    }

    if let Err(e) = update.download_and_install(|_, _| {}, || {}).await {
        app.dialog()
            .message(format!(
                "Error al descargar o instalar la actualización (tus datos están a salvo en la copia de seguridad):\n\n{e}"
            ))
            .title("Error al actualizar")
            .kind(MessageDialogKind::Error)
            .blocking_show();
        return;
    }

    app.restart();
}

#[cfg(feature = "gui")]
fn run_tauri_gui(
    desktop: DesktopConfig,
    cfg_path: std::path::PathBuf,
    target_url: String,
) -> ExitCode {
    use tauri::WebviewUrl;
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;
    use tauri::webview::WebviewWindowBuilder;

    let url: tauri::Url = match target_url.parse() {
        Ok(u) => u,
        Err(e) => {
            tracing::error!(url = %target_url, error = %e, "invalid desktop target URL");
            return ExitCode::FAILURE;
        }
    };

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .setup(move |app| {
            use tauri::Manager;
            if let Some(win) = app.get_webview_window("main") {
                win.navigate(url.clone())?;
            } else {
                let _win =
                    WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.clone()))
                        .title("Midas")
                        .inner_size(1280.0, 840.0)
                        .min_inner_size(900.0, 600.0)
                        .center()
                        .build()?;
            }

            let check_item = MenuItem::with_id(
                app,
                "check_updates",
                "Buscar actualizaciones",
                true,
                None::<&str>,
            )?;
            let quit_item = MenuItem::with_id(app, "quit", "Salir", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&check_item, &quit_item])?;

            let tray_desktop = desktop.clone();
            let tray_cfg_path = cfg_path.clone();
            let mut tray = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("Midas")
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "check_updates" => {
                        let handle = app.clone();
                        let d = tray_desktop.clone();
                        let p = tray_cfg_path.clone();
                        tauri::async_runtime::spawn(async move {
                            check_and_prompt_update(handle, d, p, true).await;
                        });
                    }
                    "quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            let _tray = tray.build(app)?;

            if desktop.check_updates {
                let handle = app.handle().clone();
                let d = desktop.clone();
                let p = cfg_path.clone();
                tauri::async_runtime::spawn(async move {
                    check_and_prompt_update(handle, d, p, false).await;
                });
            }
            Ok(())
        })
        .run(tauri::generate_context!());

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "Tauri runtime error");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();

    let cfg_path = DesktopConfig::default_config_path();
    let desktop = DesktopConfig::load(Some(&cfg_path));

    if args.iter().any(|a| a == "--print-config") {
        println!("{}", desktop.to_redacted_json());
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Midas Desktop v{}\n\nUsage:\n  midas-desktop [OPTIONS]\n\nOptions:\n  --print-config   Print resolved configuration as JSON and exit\n  -h, --help       Show this help message\n",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::SUCCESS;
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    if let Err(e) = desktop.validate() {
        tracing::error!(error = %e, "invalid desktop configuration");
        return ExitCode::FAILURE;
    }

    let rt = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "failed to start tokio runtime");
            return ExitCode::FAILURE;
        }
    };

    let target_url = match desktop.mode {
        DesktopMode::Remote => desktop.remote_url.clone().unwrap_or_default(),
        DesktopMode::Local | DesktopMode::SyncDocker => {
            let (addr, state) = match rt.block_on(start_embedded_server(&desktop)) {
                Ok(pair) => pair,
                Err(e) => {
                    tracing::error!(error = %e, "failed to start embedded server");
                    return ExitCode::FAILURE;
                }
            };
            if desktop.mode == DesktopMode::SyncDocker {
                let _guard = rt.enter();
                spawn_sync_loop(desktop.clone(), state);
            }
            format!("http://{addr}")
        }
    };

    tracing::info!(mode = ?desktop.mode, url = %target_url, "Midas Desktop ready");

    #[cfg(feature = "gui")]
    {
        return run_tauri_gui(desktop, cfg_path, target_url);
    }

    #[cfg(not(feature = "gui"))]
    {
        tracing::info!(
            "built without `gui` feature (headless mode); open {target_url} in your browser or press Ctrl+C to exit"
        );
        if desktop.mode == DesktopMode::Remote {
            return ExitCode::SUCCESS;
        }
        rt.block_on(async {
            let _ = tokio::signal::ctrl_c().await;
        });
        ExitCode::SUCCESS
    }
}
