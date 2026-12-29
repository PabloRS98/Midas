use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use midas_core::sync::{SyncChange, changes_since, ingest_remote_changes};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::security::{current_user_id, has_valid_sync_token};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SyncChangesQuery {
    #[serde(default)]
    pub since: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SyncApplyPayload {
    pub changes: Vec<SyncChange>,
}

fn is_sync_authorized(state: &AppState, headers: &HeaderMap) -> bool {
    has_valid_sync_token(state, headers) || current_user_id(state, headers).is_some()
}

/// `GET /api/sync/changes?since=<id>` — Return differential changelog entries after `since`.
pub async fn sync_changes_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SyncChangesQuery>,
) -> Response {
    if !is_sync_authorized(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }

    let result = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        changes_since(&conn, q.since)
    };

    match result {
        Ok(changes) => {
            let last_id = changes.last().map(|c| c.id).unwrap_or(q.since);
            Json(json!({
                "changes": changes,
                "last_id": last_id,
                "count": changes.len(),
            }))
            .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// `POST /api/sync/apply` — Idempotently ingest remote differential sync entries.
pub async fn sync_apply_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<SyncApplyPayload>,
) -> Response {
    if !is_sync_authorized(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }

    let total_received = payload.changes.len();
    let result = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        ingest_remote_changes(&conn, &payload.changes)
    };

    match result {
        Ok(applied) => Json(json!({
            "applied": applied,
            "total_received": total_received,
        }))
        .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}
