use std::collections::BTreeMap;
use std::time::Duration;

use chrono::Utc;
use midas_core::backup::{create_online_backup, rotate_backups};
use rusqlite::{Connection, params};
use tokio::time::interval;

use crate::state::AppState;
use crate::valuation::compute_user_net_worth;

/// Spawn all periodic Tokio background tasks for Midas v2.0.
pub fn spawn_scheduler(state: AppState) {
    // 1. Intraday sample loop (every 15 minutes).
    let st_prices = state.clone();
    tokio::spawn(async move {
        let mut tick = interval(Duration::from_secs(15 * 60));
        tick.tick().await; // skip immediate tick at boot
        loop {
            tick.tick().await;
            record_intraday_sample(&st_prices).await;
        }
    });

    // 2. Daily automatic net-worth snapshot (never overwrites `source = 'manual'`)
    //    and daily online backup.
    let st_daily = state;
    tokio::spawn(async move {
        let mut tick = interval(Duration::from_secs(60 * 60));
        tick.tick().await;
        loop {
            tick.tick().await;
            record_daily_auto_snapshots(&st_daily).await;
            run_daily_backup(&st_daily);
        }
    });
}

fn list_user_ids(conn: &Connection) -> Vec<i64> {
    let mut users = Vec::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id FROM usuarios")
        && let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0))
    {
        for id in rows.flatten() {
            users.push(id);
        }
    }
    users
}

/// Insert an intraday snapshot for each user using `operations` + FX rates to EUR,
/// storing the invested cost basis in `invested_value`.
pub fn record_intraday_sample_with_rates(
    conn: &Connection,
    ts: &str,
    fx_rates: &BTreeMap<String, f64>,
) {
    for uid in list_user_ids(conn) {
        let totals = compute_user_net_worth(conn, uid, fx_rates);
        let total_eur = (totals.total_eur * 100.0).round() / 100.0;
        let invested_cost_eur = (totals.invested_cost_eur * 100.0).round() / 100.0;
        let _ = conn.execute(
            "INSERT INTO net_worth_intraday (usuario_id, ts, total_value, invested_value)
             VALUES (?1, ?2, ?3, ?4)",
            params![uid, ts, total_eur, invested_cost_eur],
        );
    }
}

/// Record daily automatic snapshots using `source = 'auto'`, **never** overwriting `manual`.
pub fn record_daily_auto_snapshots_with_rates(
    conn: &Connection,
    date: &str,
    fx_rates: &BTreeMap<String, f64>,
) {
    for uid in list_user_ids(conn) {
        let totals = compute_user_net_worth(conn, uid, fx_rates);
        let total_eur = (totals.total_eur * 100.0).round() / 100.0;
        let _ = conn.execute(
            "INSERT INTO net_worth_snapshots (usuario_id, date, total_value, source)
             VALUES (?1, ?2, ?3, 'auto')
             ON CONFLICT(usuario_id, date, source) DO UPDATE SET total_value = excluded.total_value",
            params![uid, date, total_eur],
        );
    }
}

/// Fetch FX rates outside the DB mutex, then insert an intraday sample for each user.
pub async fn record_intraday_sample(state: &AppState) {
    let fx_rates = crate::fx::ensure_fx_rates(state).await;
    let now = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let Ok(conn) = state.conn.lock() else {
        return;
    };
    record_intraday_sample_with_rates(&conn, &now, &fx_rates);
}

/// Fetch FX rates outside the DB mutex, then upsert daily `auto` snapshots (never `manual`).
pub async fn record_daily_auto_snapshots(state: &AppState) {
    let fx_rates = crate::fx::ensure_fx_rates(state).await;
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let Ok(conn) = state.conn.lock() else {
        return;
    };
    record_daily_auto_snapshots_with_rates(&conn, &today, &fx_rates);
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

#[cfg(test)]
mod tests {
    use super::*;
    use midas_core::db::open_in_memory;
    use midas_core::migrations::migrate;

    #[test]
    fn snapshots_use_operations_quantity_fx_and_invested_cost() {
        let mut conn = open_in_memory().unwrap();
        migrate(&mut conn, None).unwrap();

        conn.execute(
            "INSERT INTO usuarios (nombre, is_admin, created_at) VALUES ('Test', 1, CURRENT_TIMESTAMP)",
            [],
        )
        .unwrap();
        let uid = conn.last_insert_rowid();

        // Asset in USD with quantity = NULL (quantity comes ONLY from operations).
        conn.execute(
            "INSERT INTO assets (usuario_id, name, asset_type, asset_subtype, currency, ticker, quantity, current_price, created_at)
             VALUES (?1, 'Demo Stock', 'accion_etf_fondo', 'accion', 'USD', 'DEMO', NULL, 150.0, CURRENT_TIMESTAMP)",
            [uid],
        )
        .unwrap();
        let aid = conn.last_insert_rowid();

        // Buy 4 shares @ 100 USD + 4 USD fee => cost = 404 USD, current value = 600 USD.
        conn.execute(
            "INSERT INTO operations (asset_id, type, date, quantity, unit_price, fee, status, source, created_at)
             VALUES (?1, 'compra', '2026-10-01', 4.0, 100.0, 4.0, 'confirmado', 'manual', CURRENT_TIMESTAMP)",
            [aid],
        )
        .unwrap();

        // EUR -> USD = 1.10
        let mut fx = BTreeMap::new();
        fx.insert("EUR".to_string(), 1.0);
        fx.insert("USD".to_string(), 1.10);

        record_intraday_sample_with_rates(&conn, "2026-12-30 12:00:00", &fx);
        record_daily_auto_snapshots_with_rates(&conn, "2026-12-30", &fx);

        let (intra_total, intra_invested): (f64, f64) = conn
            .query_row(
                "SELECT total_value, invested_value FROM net_worth_intraday WHERE usuario_id = ?1",
                [uid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let snap_total: f64 = conn
            .query_row(
                "SELECT total_value FROM net_worth_snapshots WHERE usuario_id = ?1 AND date = '2026-12-30' AND source = 'auto'",
                [uid],
                |r| r.get(0),
            )
            .unwrap();

        let expected_total = ((600.0_f64 / 1.10) * 100.0).round() / 100.0; // 545.45
        let expected_cost = ((404.0_f64 / 1.10) * 100.0).round() / 100.0; // 367.27

        assert_eq!(intra_total, expected_total);
        assert_eq!(snap_total, expected_total);
        assert_eq!(intra_invested, expected_cost);
        assert_ne!(intra_invested, intra_total);
    }
}
