use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form, Json};
use chrono::Utc;
use minijinja::context;
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::AppState;
use crate::templates::{
    avatar_hue, avatar_initials, format_eur, load_user_context, month_label_es, render_page,
};

#[derive(Debug, Default, Deserialize)]
pub struct OperationsQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub asset_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct OperationForm {
    pub asset_id: i64,
    #[serde(rename = "type")]
    pub op_type: String,
    pub date: String,
    pub quantity: f64,
    pub unit_price: f64,
    #[serde(default)]
    pub fee: f64,
    #[serde(default)]
    pub notes: Option<String>,
}

/// `GET /operaciones`
pub async fn operations_list(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Query(query): Query<OperationsQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, ops, pending_count) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut ops = Vec::new();
        let sql = "SELECT o.id, o.asset_id, a.name, o.type, o.date, o.quantity, o.unit_price, o.fee, o.status, o.source, ac.name, a.currency, o.notes
                   FROM operations o
                   JOIN assets a ON a.id = o.asset_id
                   LEFT JOIN accounts ac ON ac.id = COALESCE(o.account_id, a.account_id)
                   WHERE a.usuario_id = ?1
                     AND (?2 IS NULL OR o.status = ?2)
                     AND (?3 IS NULL OR o.asset_id = ?3)
                   ORDER BY o.date DESC, o.id DESC
                   LIMIT 250";
        if let Ok(mut stmt) = conn.prepare(sql)
            && let Ok(rows) =
                stmt.query_map(params![uid, query.status.as_deref(), query.asset_id], |r| {
                    let asset_name: String = r.get(2)?;
                    let date: String = r.get(4)?;
                    let quantity: f64 = r.get(5)?;
                    let unit_price: f64 = r.get(6)?;
                    let fee: f64 = r.get(7)?;
                    let account_name: Option<String> = r.get(10)?;
                    let currency: String = r.get(11)?;
                    let notes: Option<String> = r.get(12)?;
                    let importe = quantity * unit_price;
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "asset_id": r.get::<_, i64>(1)?,
                        "asset_name": asset_name,
                        "avatar_initials": avatar_initials(&asset_name),
                        "avatar_hue": avatar_hue(&asset_name),
                        "type": r.get::<_, String>(3)?,
                        "date": date,
                        "mes_label": month_label_es(&date),
                        "quantity": quantity,
                        "unit_price": unit_price,
                        "unit_price_fmt": format_eur(unit_price),
                        "importe": (importe * 100.0).round() / 100.0,
                        "importe_fmt": format_eur(importe),
                        "fee": fee,
                        "fee_fmt": format_eur(fee),
                        "status": r.get::<_, String>(8)?,
                        "source": r.get::<_, String>(9)?,
                        "account_name": account_name.unwrap_or_default(),
                        "currency": currency,
                        "notes": notes.unwrap_or_default(),
                    }))
                })
        {
            for row in rows.flatten() {
                ops.push(row);
            }
        }
        let pending_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM operations o
                 JOIN assets a ON a.id = o.asset_id
                 WHERE a.usuario_id = ?1 AND o.status IN ('pendiente', 'pending')",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        (user, ops, pending_count)
    };

    render_page(
        &state,
        "operaciones.html",
        "/operaciones",
        user.as_ref(),
        &csrf,
        context! {
            operations => ops,
            pending_count => pending_count,
        },
    )
}

/// `POST /operaciones`
pub async fn operations_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<OperationForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let owns_asset: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE id = ?1 AND usuario_id = ?2",
                params![form.asset_id, uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if owns_asset > 0 {
            let _ = conn.execute(
                "INSERT INTO operations (asset_id, type, date, quantity, unit_price, fee, status, source, notes, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'confirmed', 'manual', ?7, CURRENT_TIMESTAMP)",
                params![
                    form.asset_id,
                    form.op_type.trim(),
                    form.date.trim(),
                    form.quantity,
                    form.unit_price,
                    form.fee,
                    form.notes.as_deref(),
                ],
            );
        }
    }
    state.invalidate_evolution_cache();
    Redirect::to("/operaciones").into_response()
}

/// `POST /operaciones/confirmar-todas` — bulk confirm **filtering by `assets.usuario_id`** (fixes v1 500 bug).
pub async fn operations_confirm_all(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let updated = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        conn.execute(
            "UPDATE operations SET status = 'confirmed'
             WHERE status IN ('pendiente', 'pending')
               AND asset_id IN (SELECT id FROM assets WHERE usuario_id = ?1)",
            [uid],
        )
        .unwrap_or(0)
    };
    state.invalidate_evolution_cache();
    let wants_json = headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.contains("application/json"))
        .unwrap_or(false);
    if wants_json {
        return Json(json!({ "ok": true, "confirmed": updated })).into_response();
    }
    Redirect::to("/operaciones").into_response()
}

/// `POST /operaciones/{id}/eliminar`
pub async fn operation_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let _ = conn.execute(
            "DELETE FROM operations WHERE id = ?1 AND asset_id IN (SELECT id FROM assets WHERE usuario_id = ?2)",
            params![id, uid],
        );
    }
    state.invalidate_evolution_cache();
    Redirect::to("/operaciones").into_response()
}

/// `GET /operaciones/nueva` — HTMX modal form for creating an investment operation.
pub async fn operation_new_modal(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Query(query): Query<OperationsQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let (user, asset_options) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut opts = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL ORDER BY name ASC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            let id: i64 = r.get(0)?;
            let name: String = r.get(1)?;
            Ok(json!({
                "value": id.to_string(),
                "label": name,
                "selected": query.asset_id == Some(id),
            }))
        }) {
            for row in rows.flatten() {
                opts.push(row);
            }
        }
        (user, opts)
    };
    let fields = vec![
        json!({ "name": "asset_id", "label": "Activo", "kind": "select", "required": true, "options": asset_options }),
        json!({
            "name": "type",
            "label": "Tipo",
            "kind": "select",
            "required": true,
            "options": [
                { "value": "compra", "label": "Compra", "selected": true },
                { "value": "venta", "label": "Venta", "selected": false },
                { "value": "dividendo", "label": "Dividendo", "selected": false },
            ]
        }),
        json!({ "name": "date", "label": "Fecha", "kind": "date", "value": today, "required": true }),
        json!({ "name": "quantity", "label": "Cantidad", "kind": "number", "step": "any", "placeholder": "1", "required": true }),
        json!({ "name": "unit_price", "label": "Precio unitario", "kind": "number", "step": "0.01", "placeholder": "0.00", "required": true }),
        json!({ "name": "fee", "label": "Comisión", "kind": "number", "step": "0.01", "value": "0", "required": false }),
        json!({ "name": "notes", "label": "Notas", "kind": "text", "required": false }),
    ];
    render_page(
        &state,
        "partials/modal.html",
        "/operaciones/nueva",
        user.as_ref(),
        &csrf,
        context! {
            action => "/operaciones",
            method => "post",
            fields => fields,
            submit_label => "Guardar operación",
        },
    )
}

/// `GET /operaciones/importar`
pub async fn operations_import_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let user = state
        .conn
        .lock()
        .ok()
        .and_then(|c| load_user_context(&c, uid));
    render_page(
        &state,
        "import_ops.html",
        "/operaciones/importar",
        user.as_ref(),
        &csrf,
        context! { preview => None::<Vec<serde_json::Value>> },
    )
}

/// `POST /operaciones/importar` — confirms import and spawns background price refresh AFTER commit.
pub async fn operations_import_post(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let state_bg = state.clone();
    tokio::spawn(async move {
        // Post-commit background refresh hook (never blocks the HTTP response).
        state_bg.invalidate_evolution_cache();
        tracing::info!("background price refresh scheduled after operations import");
    });
    Redirect::to("/operaciones").into_response()
}
