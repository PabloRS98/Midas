use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use midas_core::voice_parser::parse_quick_command;
use serde::Deserialize;
use serde_json::json;

use crate::security::require_user;
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
pub struct PaletteQuery {
    #[serde(default)]
    pub q: String,
}

#[derive(Debug, Deserialize)]
pub struct PaletteExecuteBody {
    pub command: String,
}

/// `GET /api/paleta` — search actions and assets for `Ctrl+K` command palette.
pub async fn palette_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<PaletteQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return (StatusCode::UNAUTHORIZED, Json(json!({ "items": [] }))).into_response(),
    };
    let q = query.q.trim().to_ascii_lowercase();
    let mut items = vec![
        json!({ "kind": "nav", "label": "Inicio / Dashboard", "href": "/" }),
        json!({ "kind": "nav", "label": "Cartera / Activos", "href": "/activos" }),
        json!({ "kind": "nav", "label": "Operaciones", "href": "/operaciones" }),
        json!({ "kind": "nav", "label": "Movimientos", "href": "/transacciones" }),
        json!({ "kind": "nav", "label": "Presupuestos", "href": "/presupuestos" }),
        json!({ "kind": "nav", "label": "Metas", "href": "/metas" }),
        json!({ "kind": "nav", "label": "Recurrentes", "href": "/recurrentes" }),
        json!({ "kind": "nav", "label": "Calendario", "href": "/calendario" }),
        json!({ "kind": "nav", "label": "Compartidos", "href": "/compartidos" }),
        json!({ "kind": "nav", "label": "Rebalanceo", "href": "/analisis/rebalanceo" }),
        json!({ "kind": "nav", "label": "Fiscalidad", "href": "/analisis/fiscalidad" }),
        json!({ "kind": "nav", "label": "FIRE", "href": "/analisis/fire" }),
        json!({ "kind": "nav", "label": "Ajustes", "href": "/ajustes" }),
    ];

    if !q.is_empty() {
        items.retain(|it| {
            it.get("label")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase().contains(&q))
                .unwrap_or(false)
        });
    }

    if let Ok(conn) = state.conn.lock()
        && let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, ticker FROM assets
             WHERE usuario_id = ?1 AND deleted_at IS NULL
               AND (LOWER(name) LIKE ?2 OR LOWER(COALESCE(ticker,'')) LIKE ?2)
             LIMIT 10",
        )
    {
        let pat = format!("%{q}%");
        if let Ok(rows) = stmt.query_map(rusqlite::params![uid, pat], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        }) {
            for (id, name, ticker) in rows.flatten() {
                items.push(json!({
                    "kind": "asset",
                    "label": name,
                    "ticker": ticker,
                    "href": format!("/activos/{id}"),
                }));
            }
        }
    }

    Json(json!({ "query": query.q, "items": items })).into_response()
}

/// `POST /api/paleta/ejecutar` — parse a quick command from the command palette.
pub async fn palette_execute(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PaletteExecuteBody>,
) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return (StatusCode::UNAUTHORIZED, Json(json!({ "ok": false }))).into_response(),
    };
    let parsed = parse_quick_command(&body.command, Utc::now().date_naive());
    Json(json!({
        "ok": parsed.is_some(),
        "parsed": parsed,
    }))
    .into_response()
}
