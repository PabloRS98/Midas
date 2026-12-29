use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form, Json};
use chrono::Utc;
use midas_core::transfers::{TransferRequest, execute_transfer, plan_transfer};
use midas_core::voice_parser::parse_quick_command;
use minijinja::context;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::params;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use subtle::ConstantTimeEq;

use crate::security::{CSRF_COOKIE, CsrfToken, ensure_csrf_for_render, get_cookie, require_user};
use crate::state::AppState;
use crate::templates::{
    format_es_number, format_eur, load_user_context, month_label_es, render_page,
};

#[derive(Debug, Default, Deserialize)]
pub struct TransactionsQuery {
    pub toast: Option<String>,
    pub toast_type: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TransferForm {
    #[serde(default)]
    pub csrf_token: String,
    pub source_account_id: i64,
    pub target_account_id: i64,
    pub source_currency: String,
    pub target_currency: String,
    pub amount: String,
    #[serde(default)]
    pub exchange_rate: Option<String>,
    #[serde(default)]
    pub fee_amount: Option<String>,
    pub date: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TxForm {
    pub date: String,
    #[serde(rename = "type")]
    pub tx_type: String,
    pub amount: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category_id: Option<i64>,
    #[serde(default)]
    pub account_id: Option<i64>,
    #[serde(default)]
    pub original_amount: Option<String>,
    #[serde(default)]
    pub original_currency: Option<String>,
    #[serde(default)]
    pub fx_rate: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct VoiceForm {
    pub text: String,
}

#[derive(Debug, Deserialize)]
pub struct CategoryForm {
    pub name: String,
    #[serde(default)]
    pub keywords: String,
    #[serde(default)]
    pub budget_limit: Option<f64>,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RuleForm {
    pub name: String,
    pub pattern: String,
    #[serde(default = "default_match_type")]
    pub match_type: String,
    #[serde(default)]
    pub category_id: Option<i64>,
    #[serde(default)]
    pub rename_to: Option<String>,
}

fn default_match_type() -> String {
    "contains".to_string()
}

/// Sanitize CSV cell values against formula injection (Excel/LibreOffice).
fn csv_safe_cell(s: &str) -> String {
    if matches!(s.chars().next(), Some('=' | '+' | '-' | '@' | '\t' | '\r')) {
        format!("'{s}")
    } else {
        s.to_string()
    }
}

/// `GET /transacciones`
pub async fn transactions_list(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Query(q): Query<TransactionsQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (
        user,
        txs,
        categories,
        accounts,
        target_ym,
        ingresos_mes,
        gastos_mes,
        balance_mes,
        savings_rate,
    ) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut txs = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT t.id, t.date, t.type, t.amount, t.description, t.status, c.name, c.color
             FROM transactions t
             LEFT JOIN categories c ON c.id = t.category_id
             WHERE t.usuario_id = ?1 AND t.deleted_at IS NULL
             ORDER BY t.date DESC, t.id DESC LIMIT 250",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            let amt = r.get::<_, f64>(3).unwrap_or(0.0);
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "date": r.get::<_, String>(1)?,
                "type": r.get::<_, String>(2)?,
                "amount": format!("{amt:.2}"),
                "amount_num": amt,
                "amount_fmt": format_eur(amt),
                "description": r.get::<_, String>(4)?,
                "status": r.get::<_, String>(5)?,
                "category": r.get::<_, Option<String>>(6)?,
                "category_color": r.get::<_, Option<String>>(7)?.unwrap_or_else(|| "#64748b".to_string()),
            }))
        }) {
            for row in rows.flatten() {
                txs.push(row);
            }
        }

        let current_ym = Utc::now().format("%Y-%m").to_string();
        let has_current: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM transactions WHERE usuario_id = ?1 AND deleted_at IS NULL AND substr(date,1,7) = ?2",
                params![uid, current_ym],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let target_ym = if has_current > 0 {
            current_ym
        } else {
            conn.query_row(
                "SELECT MAX(substr(date,1,7)) FROM transactions WHERE usuario_id = ?1 AND deleted_at IS NULL",
                [uid],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .unwrap_or(current_ym)
        };

        let mut ingresos_mes = 0.0_f64;
        let mut gastos_mes = 0.0_f64;
        if let Ok(mut stmt) = conn.prepare(
            "SELECT LOWER(type), COALESCE(SUM(CAST(amount AS REAL)), 0)
             FROM transactions
             WHERE usuario_id = ?1 AND deleted_at IS NULL AND substr(date,1,7) = ?2
             GROUP BY LOWER(type)",
        ) && let Ok(rows) = stmt.query_map(params![uid, target_ym], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        }) {
            for (ty, amt) in rows.flatten() {
                match ty.as_str() {
                    "income" | "ingreso" => ingresos_mes += amt.abs(),
                    "expense" | "gasto" => gastos_mes += amt.abs(),
                    _ => {}
                }
            }
        }
        let balance_mes = ingresos_mes - gastos_mes;
        let savings_rate = if ingresos_mes > 0.0 {
            (balance_mes / ingresos_mes) * 100.0
        } else {
            0.0
        };

        let cats = query_categories(&conn, uid);
        let mut accounts = Vec::new();
        if let Ok(mut stmt) = conn
            .prepare("SELECT id, name, kind FROM accounts WHERE usuario_id = ?1 ORDER BY name ASC")
            && let Ok(rows) = stmt.query_map([uid], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "kind": r.get::<_, String>(2)?,
                }))
            })
        {
            for row in rows.flatten() {
                accounts.push(row);
            }
        }
        (
            user,
            txs,
            cats,
            accounts,
            target_ym,
            ingresos_mes,
            gastos_mes,
            balance_mes,
            savings_rate,
        )
    };

    let flash_toast = q
        .toast
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|msg| {
            let kind = match q.toast_type.as_deref() {
                Some("success") => "success",
                Some("error") => "error",
                Some("warning") => "warning",
                _ => "info",
            };
            json!({ "message": msg, "kind": kind })
        });
    let today = Utc::now().format("%Y-%m-%d").to_string();

    render_page(
        &state,
        "transacciones.html",
        "/transacciones",
        user.as_ref(),
        &csrf,
        context! {
            transactions => txs,
            categories => categories,
            accounts => accounts,
            today => today,
            flash_toast => flash_toast,
            mes_label => month_label_es(&target_ym),
            ingresos_mes => ingresos_mes,
            gastos_mes => gastos_mes,
            balance_mes => balance_mes,
            savings_rate => savings_rate,
            summary => json!({
                "mes_label": month_label_es(&target_ym),
                "ingresos_mes": (ingresos_mes * 100.0).round() / 100.0,
                "ingresos_mes_fmt": format_eur(ingresos_mes),
                "gastos_mes": (gastos_mes * 100.0).round() / 100.0,
                "gastos_mes_fmt": format_eur(gastos_mes),
                "balance_mes": (balance_mes * 100.0).round() / 100.0,
                "balance_mes_fmt": format_eur(balance_mes),
                "balance_positive": balance_mes >= 0.0,
                "savings_rate": (savings_rate * 10.0).round() / 10.0,
                "savings_rate_fmt": format!("{}%", format_es_number(savings_rate, 1)),
            }),
        },
    )
}

fn redirect_with_toast(msg: &str, kind: &str) -> Response {
    let encoded = utf8_percent_encode(msg, NON_ALPHANUMERIC).to_string();
    Redirect::to(&format!("/transacciones?toast={encoded}&toast_type={kind}")).into_response()
}

fn parse_optional_decimal(raw: Option<&str>) -> Result<Option<Decimal>, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => s
            .replace(',', ".")
            .parse::<Decimal>()
            .map(Some)
            .map_err(|_| format!("valor numérico inválido: {s}")),
    }
}

/// `POST /transacciones/transferencia` — immutable same- or cross-currency transfer.
pub async fn transfer_create_post(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Form(form): Form<TransferForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };

    // Defensive CSRF check against cookie/extension in addition to global middleware.
    let expected_csrf = csrf_ext
        .as_ref()
        .map(|e| e.0.0.clone())
        .or_else(|| get_cookie(&headers, CSRF_COOKIE));
    if let Some(expected) = expected_csrf {
        let header_tok = headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let form_ok = !form.csrf_token.is_empty()
            && bool::from(form.csrf_token.as_bytes().ct_eq(expected.as_bytes()));
        let hdr_ok =
            !header_tok.is_empty() && bool::from(header_tok.as_bytes().ct_eq(expected.as_bytes()));
        if !form_ok && !hdr_ok {
            return (StatusCode::FORBIDDEN, "Invalid CSRF token").into_response();
        }
    }

    let amount = match form.amount.trim().replace(',', ".").parse::<Decimal>() {
        Ok(v) => v,
        Err(_) => return redirect_with_toast("Importe inválido en la transferencia", "error"),
    };
    let exchange_rate = match parse_optional_decimal(form.exchange_rate.as_deref()) {
        Ok(v) => v,
        Err(e) => return redirect_with_toast(&format!("Tipo de cambio inválido: {e}"), "error"),
    };
    let fee_amount = match parse_optional_decimal(form.fee_amount.as_deref()) {
        Ok(v) => v,
        Err(e) => return redirect_with_toast(&format!("Comisión inválida: {e}"), "error"),
    };

    let req = TransferRequest {
        source_account_id: form.source_account_id,
        target_account_id: form.target_account_id,
        source_currency: form.source_currency.clone(),
        target_currency: form.target_currency.clone(),
        amount,
        exchange_rate,
        fee_amount,
        fee_currency: None,
        date: form.date.clone(),
    };

    let plan = match plan_transfer(&req) {
        Ok(p) => p,
        Err(e) => return redirect_with_toast(&format!("Transferencia inválida: {e}"), "error"),
    };

    let desc = form
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Transferencia entre cuentas");

    let exec_res = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let owns_src: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM accounts WHERE id = ?1 AND usuario_id = ?2",
                params![req.source_account_id, uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let owns_tgt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM accounts WHERE id = ?1 AND usuario_id = ?2",
                params![req.target_account_id, uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if owns_src == 0 || owns_tgt == 0 {
            Err("Una o ambas cuentas no pertenecen a tu perfil".to_string())
        } else {
            execute_transfer(&conn, uid, &plan, desc).map_err(|e| e.to_string())
        }
    };

    match exec_res {
        Ok(_) => {
            let msg = if !plan.rounding_difference.is_zero() {
                format!(
                    "Transferencia registrada (diferencia de redondeo FX: {})",
                    plan.rounding_difference
                )
            } else {
                "Transferencia registrada correctamente".to_string()
            };
            redirect_with_toast(&msg, "success")
        }
        Err(e) => redirect_with_toast(&format!("Error al ejecutar transferencia: {e}"), "error"),
    }
}

/// `POST /transacciones`
pub async fn transactions_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<TxForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let _ = conn.execute(
            "INSERT INTO transactions (usuario_id, date, type, category_id, amount, description, status, source, account_id, original_amount, original_currency, fx_rate, notes, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'confirmed', 'manual', ?7, ?8, ?9, ?10, ?11, CURRENT_TIMESTAMP)",
            params![
                uid,
                form.date.trim(),
                form.tx_type.trim(),
                form.category_id,
                form.amount.trim(),
                form.description.trim(),
                form.account_id,
                form.original_amount.as_deref(),
                form.original_currency.as_deref(),
                form.fx_rate.as_deref(),
                form.notes.as_deref(),
            ],
        );
    }
    Redirect::to("/transacciones").into_response()
}

/// `POST /transacciones/confirmar-todas`
pub async fn transactions_confirm_all(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "UPDATE transactions SET status = 'confirmed'
         WHERE usuario_id = ?1 AND status IN ('pendiente', 'pending')",
        [uid],
    );
    Redirect::to("/transacciones").into_response()
}

/// `GET /transacciones/exportar.csv` — formula-injection-safe CSV export.
pub async fn transactions_export_csv(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let mut wtr = csv::Writer::from_writer(Vec::new());
    let _ = wtr.write_record(["date", "type", "amount", "description", "status"]);
    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        if let Ok(mut stmt) = conn.prepare(
            "SELECT date, type, amount, description, status FROM transactions
             WHERE usuario_id = ?1 AND deleted_at IS NULL ORDER BY date DESC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_default(),
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        }) {
            for (d, ty, amt, desc, st) in rows.flatten() {
                let _ = wtr.write_record([
                    csv_safe_cell(&d),
                    csv_safe_cell(&ty),
                    amt,
                    csv_safe_cell(&desc),
                    csv_safe_cell(&st),
                ]);
            }
        }
    }
    let bytes = wtr.into_inner().unwrap_or_default();
    let mut resp = (StatusCode::OK, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"transacciones.csv\""),
    );
    resp
}

/// `POST /transacciones/voz` — deterministic ES/EN text voice command parser.
pub async fn transactions_voice_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<VoiceForm>,
) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return (StatusCode::UNAUTHORIZED, Json(json!({ "ok": false }))).into_response(),
    };
    let today = Utc::now().date_naive();
    let parsed = parse_quick_command(&form.text, today);
    Json(json!({ "ok": parsed.is_some(), "parsed": parsed })).into_response()
}

/// `POST /transacciones/voz-audio` — STT audio upload endpoint (scaffold using configured BYOK/local STT).
pub async fn transactions_voice_audio_post(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return (StatusCode::UNAUTHORIZED, Json(json!({ "ok": false }))).into_response(),
    };
    Json(json!({
        "ok": false,
        "message": "Configura un proveedor STT en Ajustes -> Voz/IA para transcribir audio.",
    }))
    .into_response()
}

/// `POST /api/undo/{kind}/{id}` — restore soft-deleted items.
pub async fn undo_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((kind, id)): Path<(String, i64)>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return (StatusCode::UNAUTHORIZED, Json(json!({ "ok": false }))).into_response(),
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let rows = match kind.as_str() {
        "transaccion" | "transaction" => conn
            .execute(
                "UPDATE transactions SET deleted_at = NULL WHERE id = ?1 AND usuario_id = ?2",
                params![id, uid],
            )
            .unwrap_or(0),
        "activo" | "asset" => conn
            .execute(
                "UPDATE assets SET deleted_at = NULL WHERE id = ?1 AND usuario_id = ?2",
                params![id, uid],
            )
            .unwrap_or(0),
        _ => 0,
    };
    Json(json!({ "ok": rows > 0, "restored": rows })).into_response()
}

/// `GET /transacciones/nuevo` — HTMX modal form for creating a transaction.
pub async fn transaction_new_modal(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let (user, categories) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        (load_user_context(&conn, uid), query_categories(&conn, uid))
    };
    let mut cat_options = vec![json!({ "value": "", "label": "Sin categoría", "selected": true })];
    for c in categories {
        if let (Some(id), Some(name)) = (
            c.get("id").and_then(|v| v.as_i64()),
            c.get("name").and_then(|v| v.as_str()),
        ) {
            cat_options.push(json!({ "value": id.to_string(), "label": name, "selected": false }));
        }
    }
    let fields = vec![
        json!({ "name": "date", "label": "Fecha", "kind": "date", "value": today, "required": true }),
        json!({
            "name": "type",
            "label": "Tipo",
            "kind": "select",
            "required": true,
            "options": [
                { "value": "expense", "label": "Gasto", "selected": true },
                { "value": "income", "label": "Ingreso", "selected": false },
                { "value": "transfer", "label": "Transferencia", "selected": false },
            ]
        }),
        json!({ "name": "amount", "label": "Importe", "kind": "number", "step": "0.01", "placeholder": "0.00", "required": true }),
        json!({ "name": "description", "label": "Descripción", "kind": "text", "placeholder": "Concepto", "required": false }),
        json!({ "name": "category_id", "label": "Categoría", "kind": "select", "required": false, "options": cat_options }),
    ];
    render_page(
        &state,
        "partials/modal.html",
        "/transacciones/nuevo",
        user.as_ref(),
        &csrf,
        context! {
            action => "/transacciones",
            method => "post",
            fields => fields,
            submit_label => "Guardar movimiento",
        },
    )
}

/// `POST /transacciones/{id}/borrar` — soft-delete a transaction.
pub async fn transaction_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "UPDATE transactions SET deleted_at = CURRENT_TIMESTAMP WHERE id = ?1 AND usuario_id = ?2",
        params![id, uid],
    );
    Redirect::to("/transacciones").into_response()
}

/// `POST /transacciones/importar` — safe import handler redirecting back to `/transacciones`.
pub async fn transactions_import_post(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    Redirect::to("/transacciones").into_response()
}

/// `GET /transacciones/importar`
pub async fn transactions_import_get(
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
        "import_banco.html",
        "/transacciones/importar",
        user.as_ref(),
        &csrf,
        context! {
            formats => vec!["CSV", "OFX", "QFX", "QIF", "Norma 43", "CAMT.053"],
        },
    )
}

/// `GET /categorias`
pub async fn categories_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, categories) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        (load_user_context(&conn, uid), query_categories(&conn, uid))
    };
    render_page(
        &state,
        "categorias.html",
        "/categorias",
        user.as_ref(),
        &csrf,
        context! { categories => categories },
    )
}

/// `POST /categorias`
pub async fn categories_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<CategoryForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "INSERT OR IGNORE INTO categories (usuario_id, name, keywords, budget_limit, color)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            uid,
            form.name.trim(),
            form.keywords.trim(),
            form.budget_limit,
            form.color.as_deref(),
        ],
    );
    Redirect::to("/categorias").into_response()
}

/// `POST /categorias/{id}/borrar`
pub async fn category_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "DELETE FROM categories WHERE id = ?1 AND usuario_id = ?2",
        params![id, uid],
    );
    Redirect::to("/categorias").into_response()
}

/// `GET /reglas`
pub async fn rules_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, rules, categories) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut rules = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, pattern, match_type, category_id, rename_to, priority, active
             FROM auto_rules WHERE usuario_id = ?1 ORDER BY priority ASC, id ASC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "pattern": r.get::<_, String>(2)?,
                "match_type": r.get::<_, String>(3)?,
                "category_id": r.get::<_, Option<i64>>(4)?,
                "rename_to": r.get::<_, Option<String>>(5)?,
                "priority": r.get::<_, i64>(6)?,
                "active": r.get::<_, i64>(7)? != 0,
            }))
        }) {
            for row in rows.flatten() {
                rules.push(row);
            }
        }
        (user, rules, query_categories(&conn, uid))
    };
    render_page(
        &state,
        "reglas.html",
        "/reglas",
        user.as_ref(),
        &csrf,
        context! { rules => rules, categories => categories },
    )
}

/// `POST /reglas`
pub async fn rules_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<RuleForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "INSERT INTO auto_rules (usuario_id, name, pattern, match_type, category_id, rename_to)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            uid,
            form.name.trim(),
            form.pattern.trim(),
            form.match_type.trim(),
            form.category_id,
            form.rename_to.as_deref(),
        ],
    );
    Redirect::to("/reglas").into_response()
}

/// `POST /reglas/{id}/borrar`
pub async fn rule_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "DELETE FROM auto_rules WHERE id = ?1 AND usuario_id = ?2",
        params![id, uid],
    );
    Redirect::to("/reglas").into_response()
}

fn query_categories(conn: &rusqlite::Connection, uid: i64) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT id, name, keywords, budget_limit, color FROM categories WHERE usuario_id = ?1 ORDER BY name ASC",
    ) && let Ok(rows) = stmt.query_map([uid], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "name": r.get::<_, String>(1)?,
            "keywords": r.get::<_, String>(2)?,
            "budget_limit": r.get::<_, Option<f64>>(3)?,
            "color": r.get::<_, Option<String>>(4)?,
        }))
    }) {
        for row in rows.flatten() {
            out.push(row);
        }
    }
    out
}
