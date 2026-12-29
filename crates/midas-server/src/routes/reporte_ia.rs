use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::security::has_valid_reporte_token;
use crate::state::AppState;

/// `GET /api/reporte-ia/contexto` — protected by `X-Reporte-Token`.
pub async fn reporte_ia_contexto(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !has_valid_reporte_token(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid or missing X-Reporte-Token" })),
        )
            .into_response();
    }

    let (asset_count, tx_count, op_count) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let a: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let t: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM transactions WHERE deleted_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let o: i64 = conn
            .query_row("SELECT COUNT(*) FROM operations", [], |r| r.get(0))
            .unwrap_or(0);
        (a, t, o)
    };

    Json(json!({
        "base_currency": state.config.base_currency,
        "summary": {
            "assets": asset_count,
            "transactions": tx_count,
            "operations": op_count,
        }
    }))
    .into_response()
}

/// `POST /api/reporte-ia` — accepts a generic AI report payload, protected by `X-Reporte-Token`.
pub async fn reporte_ia_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    if !has_valid_reporte_token(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid or missing X-Reporte-Token" })),
        )
            .into_response();
    }
    let serialized = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    let _ = state.set_setting("last_ai_report_json", &serialized);
    Json(json!({ "ok": true, "stored": true })).into_response()
}
