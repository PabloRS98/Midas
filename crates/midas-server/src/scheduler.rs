use std::time::Duration;

use chrono::Utc;
use midas_core::backup::{create_online_backup, rotate_backups};
use rusqlite::params;
use tokio::time::interval;

use crate::state::AppState;

/// Spawn all periodic Tokio background tasks for Midas v2.0.
pub fn spawn_scheduler(state: AppState) {
    // 1. Price refresh & intraday sample loop (every 15 minutes).
    let st_prices = state.clone();
    tokio::spawn(async move {
        let mut tick = interval(Duration::from_secs(15 * 60));
        tick.tick().await; // skip immediate tick at boot
        loop {
            tick.tick().await;
            record_intraday_sample(&st_prices);
        }
    });

    // 2. Daily automatic net-worth snapshot (never overwrites `source = 'manual'`),
    //    recurring transaction generation placeholder, and daily online backup.
    let st_daily = state;
    tokio::spawn(async move {
        let mut tick = interval(Duration::from_secs(60 * 60));
        tick.tick().await;
        loop {
            tick.tick().await;
            record_daily_auto_snapshots(&st_daily);
            run_daily_backup(&st_daily);
        }
    });
}

/// Insert an intraday snapshot for each user without touching `asset.currency`.
pub fn record_intraday_sample(state: &AppState) {
    let now = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let Ok(conn) = state.conn.lock() else {
        return;
    };
    let mut users = Vec::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id FROM usuarios")
        && let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0))
    {
        for id in rows.flatten() {
            users.push(id);
        }
    }
    for uid in users {
        let total: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(COALESCE(manual_value, COALESCE(quantity, 0) * COALESCE(current_price, 0))), 0)
                 FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0.0);
        let _ = conn.execute(
            "INSERT INTO net_worth_intraday (usuario_id, ts, total_value, invested_value)
             VALUES (?1, ?2, ?3, ?3)",
            params![uid, now, total],
        );
    }
}

/// Record daily automatic snapshots using `source = 'auto'`, **never** overwriting `manual`.
pub fn record_daily_auto_snapshots(state: &AppState) {
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let Ok(conn) = state.conn.lock() else {
        return;
    };
    let mut users = Vec::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id FROM usuarios")
        && let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0))
    {
        for id in rows.flatten() {
            users.push(id);
        }
    }
    for uid in users {
        let total: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(COALESCE(manual_value, COALESCE(quantity, 0) * COALESCE(current_price, 0))), 0)
                 FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0.0);
        let _ = conn.execute(
            "INSERT INTO net_worth_snapshots (usuario_id, date, total_value, source)
             VALUES (?1, ?2, ?3, 'auto')
             ON CONFLICT(usuario_id, date, source) DO UPDATE SET total_value = excluded.total_value",
            params![uid, today, total],
        );
    }
}

/// Create daily online backup and rotate old ones according to `backup_retention`.
pub fn run_daily_backup(state: &AppState) {
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let path = state
        .config
        .backups_dir
        .join(format!("midas-auto-{today}.db"));
    if path.exists() {
        return;
    }
    let Ok(conn) = state.conn.lock() else {
        return;
    };
    if let Err(e) = create_online_backup(&conn, &path) {
        tracing::warn!(error = %e, "daily auto backup failed");
        return;
    }
    let _ = rotate_backups(
        &state.config.backups_dir,
        "midas-auto-",
        state.config.backup_retention,
    );
}
