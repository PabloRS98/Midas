use std::net::SocketAddr;
use std::process::ExitCode;

use midas_core::config::AppConfig;
use midas_core::db::open_db;
use midas_core::migrations::migrate;
use midas_server::build_router;
use midas_server::scheduler::spawn_scheduler;
use midas_server::state::AppState;
use midas_server::telegram_bot::spawn_telegram_bot;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    let config = AppConfig::from_env();

    // Container/CLI healthcheck mode: query local /salud and exit 0/1.
    if std::env::args().any(|a| a == "--healthcheck") {
        let url = format!("http://127.0.0.1:{}/salud", config.port);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        return match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let mut conn = match open_db(&config.db_path) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, db = %config.db_path.display(), "failed to open database");
            return ExitCode::FAILURE;
        }
    };

    match migrate(&mut conn, Some(&config.backups_dir)) {
        Ok(report) => {
            tracing::info!(
                schema_version = %report.schema_version,
                previous = ?report.previous_version,
                integrity_ok = report.integrity_ok,
                "database ready"
            );
        }
        Err(e) => {
            tracing::error!(error = %e, "database migration failed");
            return ExitCode::FAILURE;
        }
    }

    let addr_str = format!("{}:{}", config.host, config.port);
    let addr: SocketAddr = match addr_str.parse() {
        Ok(a) => a,
        Err(e) => {
            tracing::error!(addr = %addr_str, error = %e, "invalid bind address");
            return ExitCode::FAILURE;
        }
    };

    let state = match AppState::new(conn, config) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "failed to initialize application state");
            return ExitCode::FAILURE;
        }
    };

    let _ = midas_server::fx::ensure_fx_rates(&state).await;

    spawn_scheduler(state.clone());
    spawn_telegram_bot(state.clone());

    let app = build_router(state);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(addr = %addr, error = %e, "failed to bind TCP listener");
            return ExitCode::FAILURE;
        }
    };

    tracing::info!(addr = %addr, "Midas v2.0 server listening");
    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        tracing::error!(error = %e, "server error");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("graceful shutdown initiated");
}
