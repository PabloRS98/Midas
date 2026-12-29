use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use midas_core::migrations::V2_SCHEMA_VERSION;
use serde_json::json;

use crate::state::AppState;

/// `GET /salud` — real DB readiness check (`SELECT 1 FROM assets LIMIT 1` + `schema_version`).
pub async fn salud(State(state): State<AppState>) -> Response {
    let result = {
        let conn = match state.conn.lock() {
            Ok(c) => c,
            Err(_) => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({ "status": "error", "reason": "db_lock_poisoned" })),
                )
                    .into_response();
            }
        };

        let table_ok = conn
            .prepare("SELECT 1 FROM assets LIMIT 1")
            .and_then(|mut s| {
                let mut rows = s.query([])?;
                let _ = rows.next()?;
                Ok(())
            })
            .is_ok();

        let schema_version: Option<String> = conn
            .query_row("SELECT version_num FROM alembic_version LIMIT 1", [], |r| {
                r.get(0)
            })
            .ok();

        (table_ok, schema_version)
    };

    match result {
        (true, Some(ver)) if ver == V2_SCHEMA_VERSION => (
            StatusCode::OK,
            Json(json!({
                "status": "ok",
                "schema_version": ver,
                "version": env!("CARGO_PKG_VERSION"),
            })),
        )
            .into_response(),
        (table_ok, ver) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "status": "degraded",
                "assets_table_ok": table_ok,
                "schema_version": ver,
                "expected_schema_version": V2_SCHEMA_VERSION,
            })),
        )
            .into_response(),
    }
}
