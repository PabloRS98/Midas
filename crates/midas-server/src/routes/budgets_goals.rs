use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use chrono::Utc;
use minijinja::context;
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::AppState;
use crate::templates::{load_user_context, render_page};

#[derive(Debug, Deserialize)]
pub struct EnvelopeForm {
    pub category_id: i64,
    pub month: String,
    pub assigned: String,
}

#[derive(Debug, Deserialize)]
pub struct GoalForm {
    pub name: String,
    pub target_amount: String,
    #[serde(default)]
    pub target_date: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
}

/// `GET /presupuestos`
pub async fn budgets_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, envelopes, categories) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut envelopes = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT e.id, e.category_id, c.name, e.month, e.assigned, e.carryover
             FROM budget_envelopes e
             JOIN categories c ON c.id = e.category_id
             WHERE e.usuario_id = ?1 ORDER BY e.month DESC, c.name ASC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "category_id": r.get::<_, i64>(1)?,
                "category_name": r.get::<_, String>(2)?,
                "month": r.get::<_, String>(3)?,
                "assigned": r.get::<_, String>(4)?,
                "carryover": r.get::<_, String>(5)?,
            }))
        }) {
            for row in rows.flatten() {
                envelopes.push(row);
            }
        }
        let mut cats = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, budget_limit FROM categories WHERE usuario_id = ?1 ORDER BY name ASC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "budget_limit": r.get::<_, Option<f64>>(2)?,
            }))
        }) {
            for row in rows.flatten() {
                cats.push(row);
            }
        }
        (user, envelopes, cats)
    };
    render_page(
        &state,
        "presupuestos.html",
        "/presupuestos",
        user.as_ref(),
        &csrf,
        context! { envelopes => envelopes, categories => categories },
    )
}

/// `POST /presupuestos`
pub async fn budgets_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<EnvelopeForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "INSERT INTO budget_envelopes (usuario_id, category_id, month, assigned)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(usuario_id, category_id, month) DO UPDATE SET assigned = excluded.assigned",
        params![
            uid,
            form.category_id,
            form.month.trim(),
            form.assigned.trim()
        ],
    );
    Redirect::to("/presupuestos").into_response()
}

/// `GET /presupuestos/nuevo` — HTMX modal form for creating/updating a budget envelope.
pub async fn budget_new_modal(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let month = Utc::now().format("%Y-%m").to_string();
    let (user, cat_options) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut opts = Vec::new();
        if let Ok(mut stmt) =
            conn.prepare("SELECT id, name FROM categories WHERE usuario_id = ?1 ORDER BY name ASC")
            && let Ok(rows) = stmt.query_map([uid], |r| {
                let id: i64 = r.get(0)?;
                let name: String = r.get(1)?;
                Ok(json!({ "value": id.to_string(), "label": name, "selected": false }))
            })
        {
            for row in rows.flatten() {
                opts.push(row);
            }
        }
        (user, opts)
    };
    let fields = vec![
        json!({ "name": "category_id", "label": "Categoría", "kind": "select", "required": true, "options": cat_options }),
        json!({ "name": "month", "label": "Mes", "kind": "month", "value": month, "required": true }),
        json!({ "name": "assigned", "label": "Importe asignado", "kind": "number", "step": "0.01", "placeholder": "0.00", "required": true }),
    ];
    render_page(
        &state,
        "partials/modal.html",
        "/presupuestos/nuevo",
        user.as_ref(),
        &csrf,
        context! {
            action => "/presupuestos",
            method => "post",
            fields => fields,
            submit_label => "Guardar presupuesto",
        },
    )
}

/// `GET /metas`
pub async fn goals_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, goals) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut goals = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, target_amount, current_amount, target_date, color
             FROM savings_goals WHERE usuario_id = ?1 ORDER BY id DESC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "target_amount": r.get::<_, String>(2)?,
                "current_amount": r.get::<_, String>(3)?,
                "target_date": r.get::<_, Option<String>>(4)?,
                "color": r.get::<_, Option<String>>(5)?,
            }))
        }) {
            for row in rows.flatten() {
                goals.push(row);
            }
        }
        (user, goals)
    };
    render_page(
        &state,
        "metas.html",
        "/metas",
        user.as_ref(),
        &csrf,
        context! { goals => goals },
    )
}

/// `POST /metas`
pub async fn goals_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<GoalForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "INSERT INTO savings_goals (usuario_id, name, target_amount, current_amount, target_date, color)
         VALUES (?1, ?2, ?3, '0', ?4, ?5)",
        params![
            uid,
            form.name.trim(),
            form.target_amount.trim(),
            form.target_date.as_deref().filter(|s| !s.is_empty()),
            form.color.as_deref(),
        ],
    );
    Redirect::to("/metas").into_response()
}

/// `GET /metas/nueva` — HTMX modal form for creating a savings goal.
pub async fn goal_new_modal(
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
    let fields = vec![
        json!({ "name": "name", "label": "Nombre", "kind": "text", "placeholder": "Fondo de emergencia", "required": true }),
        json!({ "name": "target_amount", "label": "Objetivo", "kind": "number", "step": "0.01", "placeholder": "10000", "required": true }),
        json!({ "name": "target_date", "label": "Fecha objetivo", "kind": "date", "required": false }),
    ];
    render_page(
        &state,
        "partials/modal.html",
        "/metas/nueva",
        user.as_ref(),
        &csrf,
        context! {
            action => "/metas",
            method => "post",
            fields => fields,
            submit_label => "Guardar meta",
        },
    )
}
