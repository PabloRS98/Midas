use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use chrono::{Datelike, NaiveDate, Utc};
use minijinja::context;
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::AppState;
use crate::templates::{format_eur, load_user_context, month_label_es, render_page};

#[derive(Debug, Deserialize)]
pub struct RecurringForm {
    pub name: String,
    #[serde(rename = "type")]
    pub tx_type: String,
    pub amount: f64,
    #[serde(default = "default_eur")]
    pub currency: String,
    #[serde(default = "default_period")]
    pub recurring_period: String,
    #[serde(default = "default_day")]
    pub day_of_month: i32,
    pub start_date: String,
}

fn default_eur() -> String {
    "EUR".to_string()
}
fn default_period() -> String {
    "monthly".to_string()
}
fn default_day() -> i32 {
    1
}

/// `GET /recurrentes`
pub async fn recurring_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, items) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        (load_user_context(&conn, uid), query_recurring(&conn, uid))
    };
    let mut gasto_mensual = 0.0_f64;
    let mut ingreso_mensual = 0.0_f64;
    let mut pausadas: i64 = 0;
    for it in &items {
        let active = it.get("active").and_then(|v| v.as_bool()).unwrap_or(false);
        if !active {
            pausadas += 1;
            continue;
        }
        let monthly = it
            .get("monthly_amount")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let ty = it.get("type").and_then(|v| v.as_str()).unwrap_or("expense");
        if ty == "income" || ty == "ingreso" {
            ingreso_mensual += monthly;
        } else {
            gasto_mensual += monthly;
        }
    }
    let gasto_anual = gasto_mensual * 12.0;
    let neto_mensual = ingreso_mensual - gasto_mensual;
    render_page(
        &state,
        "recurrentes.html",
        "/recurrentes",
        user.as_ref(),
        &csrf,
        context! {
            items => items,
            recurring => items,
            gasto_mensual => (gasto_mensual * 100.0).round() / 100.0,
            gasto_anual => (gasto_anual * 100.0).round() / 100.0,
            ingreso_mensual => (ingreso_mensual * 100.0).round() / 100.0,
            neto_mensual => (neto_mensual * 100.0).round() / 100.0,
            pausadas => pausadas,
            summary => json!({
                "gasto_mensual": (gasto_mensual * 100.0).round() / 100.0,
                "gasto_mensual_fmt": format_eur(gasto_mensual),
                "gasto_anual": (gasto_anual * 100.0).round() / 100.0,
                "gasto_anual_fmt": format_eur(gasto_anual),
                "ingreso_mensual": (ingreso_mensual * 100.0).round() / 100.0,
                "ingreso_mensual_fmt": format_eur(ingreso_mensual),
                "neto_mensual": (neto_mensual * 100.0).round() / 100.0,
                "neto_mensual_fmt": format_eur(neto_mensual),
                "net_monthly_fmt": format_eur(neto_mensual),
                "income_monthly_fmt": format_eur(ingreso_mensual),
                "expense_monthly_fmt": format_eur(gasto_mensual),
                "neto_positive": neto_mensual >= 0.0,
                "pausadas": pausadas,
            }),
        },
    )
}

/// `POST /recurrentes`
pub async fn recurring_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<RecurringForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let interval_months = match form.recurring_period.as_str() {
        "bimonthly" => 2,
        "quarterly" => 3,
        "semiannual" => 6,
        "annual" => 12,
        _ => 1,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "INSERT INTO recurring_transactions (usuario_id, name, type, amount, currency, interval_months, recurring_period, day_of_month, start_date, active, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, CURRENT_TIMESTAMP)",
        params![
            uid,
            form.name.trim(),
            form.tx_type.trim(),
            form.amount,
            form.currency.trim().to_ascii_uppercase(),
            interval_months,
            form.recurring_period.trim(),
            form.day_of_month.clamp(1, 28),
            form.start_date.trim(),
        ],
    );
    Redirect::to("/recurrentes").into_response()
}

/// `GET /recurrentes/nuevo` — HTMX modal form for creating a recurring transaction.
pub async fn recurring_new_modal(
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
    let user = state
        .conn
        .lock()
        .ok()
        .and_then(|c| load_user_context(&c, uid));
    let fields = vec![
        json!({ "name": "name", "label": "Nombre", "kind": "text", "placeholder": "Alquiler", "required": true }),
        json!({
            "name": "type",
            "label": "Tipo",
            "kind": "select",
            "required": true,
            "options": [
                { "value": "expense", "label": "Gasto", "selected": true },
                { "value": "income", "label": "Ingreso", "selected": false },
            ]
        }),
        json!({ "name": "amount", "label": "Importe", "kind": "number", "step": "0.01", "placeholder": "0.00", "required": true }),
        json!({ "name": "currency", "label": "Divisa", "kind": "text", "value": "EUR", "required": true }),
        json!({
            "name": "recurring_period",
            "label": "Periodicidad",
            "kind": "select",
            "required": true,
            "options": [
                { "value": "monthly", "label": "Mensual", "selected": true },
                { "value": "bimonthly", "label": "Bimestral", "selected": false },
                { "value": "quarterly", "label": "Trimestral", "selected": false },
                { "value": "semiannual", "label": "Semestral", "selected": false },
                { "value": "annual", "label": "Anual", "selected": false },
            ]
        }),
        json!({ "name": "day_of_month", "label": "Día del mes", "kind": "number", "value": "1", "required": true }),
        json!({ "name": "start_date", "label": "Fecha inicio", "kind": "date", "value": today, "required": true }),
    ];
    render_page(
        &state,
        "partials/modal.html",
        "/recurrentes/nuevo",
        user.as_ref(),
        &csrf,
        context! {
            action => "/recurrentes",
            method => "post",
            fields => fields,
            submit_label => "Guardar recurrente",
        },
    )
}

/// `GET /calendario`
pub async fn calendar_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, items) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        (load_user_context(&conn, uid), query_recurring(&conn, uid))
    };

    let today = Utc::now().date_naive();
    let year = today.year();
    let month = today.month();
    let ym = format!("{year:04}-{month:02}");
    let (prev_y, prev_m) = if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    };
    let (next_y, next_m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(today);
    let next_first = NaiveDate::from_ymd_opt(next_y, next_m, 1).unwrap_or(today);
    let days_in_month = (next_first - first).num_days().max(28) as u32;
    let leading_empty = first.weekday().num_days_from_monday();

    let mut income_sum = 0.0_f64;
    let mut expense_sum = 0.0_f64;
    let mut calendar_days = Vec::new();
    for _ in 0..leading_empty {
        calendar_days.push(json!({ "empty": true }));
    }
    for d in 1..=days_in_month {
        let mut events = Vec::new();
        for it in &items {
            let active = it.get("active").and_then(|v| v.as_bool()).unwrap_or(false);
            let dom = it.get("day_of_month").and_then(|v| v.as_i64()).unwrap_or(1) as u32;
            if active && dom == d {
                let amt = it.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let is_inc = it
                    .get("is_income")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if is_inc {
                    income_sum += amt;
                } else {
                    expense_sum += amt;
                }
                events.push(json!({
                    "title": it.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    "is_income": is_inc,
                    "amount_fmt": format_eur(amt),
                }));
            }
        }
        calendar_days.push(json!({
            "empty": false,
            "day": d,
            "is_today": d == today.day(),
            "events": events,
        }));
    }
    let net = income_sum - expense_sum;

    render_page(
        &state,
        "calendario.html",
        "/calendario",
        user.as_ref(),
        &csrf,
        context! {
            items => items,
            month_label => month_label_es(&ym),
            prev_month => format!("{prev_y:04}-{prev_m:02}"),
            next_month => format!("{next_y:04}-{next_m:02}"),
            calendar_days => calendar_days,
            month_summary => json!({
                "income_fmt": format_eur(income_sum),
                "expense_fmt": format_eur(expense_sum),
                "net_fmt": format_eur(net),
            }),
        },
    )
}

/// `GET /calendario.ics` — iCalendar feed of active recurring entries.
pub async fn calendar_ics(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let items = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        query_recurring(&conn, uid)
    };
    let mut ics = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Midas v2.0//Finance//ES\r\nCALSCALE:GREGORIAN\r\n",
    );
    for it in items {
        let id = it.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let name = it.get("name").and_then(|v| v.as_str()).unwrap_or("Entry");
        let start = it
            .get("start_date")
            .and_then(|v| v.as_str())
            .unwrap_or("2026-01-01")
            .replace('-', "");
        ics.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:midas-rec-{id}@local\r\nDTSTART;VALUE=DATE:{start}\r\nSUMMARY:{name}\r\nEND:VEVENT\r\n"
        ));
    }
    ics.push_str("END:VCALENDAR\r\n");

    let mut resp = (StatusCode::OK, ics).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/calendar; charset=utf-8"),
    );
    resp
}

fn period_divisor(period: &str) -> (f64, &'static str) {
    match period.trim().to_ascii_lowercase().as_str() {
        "bimonthly" => (2.0, "Bimestral"),
        "quarterly" => (3.0, "Trimestral"),
        "semiannual" => (6.0, "Semestral"),
        "annual" | "yearly" => (12.0, "Anual"),
        "weekly" => (12.0 / 52.0, "Semanal"),
        _ => (1.0, "Mensual"),
    }
}

fn query_recurring(conn: &rusqlite::Connection, uid: i64) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT r.id, r.name, r.type, r.amount, r.currency, COALESCE(r.recurring_period,'monthly'),
                r.day_of_month, r.start_date, r.active, c.name, c.color
         FROM recurring_transactions r
         LEFT JOIN categories c ON c.id = r.category_id
         WHERE r.usuario_id = ?1
         ORDER BY r.active DESC, r.day_of_month ASC, r.name ASC",
    ) && let Ok(rows) = stmt.query_map([uid], |r| {
        let amount = r.get::<_, f64>(3).unwrap_or(0.0);
        let period: String = r.get(5)?;
        let tx_type: String = r.get(2)?;
        let is_income = tx_type.eq_ignore_ascii_case("income") || tx_type.eq_ignore_ascii_case("ingreso");
        let start_date: String = r.get(7)?;
        let (div, period_label) = period_divisor(&period);
        let monthly = amount / div;
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "name": r.get::<_, String>(1)?,
            "type": tx_type,
            "is_income": is_income,
            "amount": amount,
            "amount_fmt": format_eur(amount),
            "monthly_amount": (monthly * 100.0).round() / 100.0,
            "monthly_amount_fmt": format_eur(monthly),
            "currency": r.get::<_, String>(4)?,
            "recurring_period": period,
            "period_label": period_label,
            "frequency": period_label,
            "day_of_month": r.get::<_, i32>(6)?,
            "start_date": start_date,
            "next_date": start_date,
            "active": r.get::<_, i64>(8)? != 0,
            "category_name": r.get::<_, Option<String>>(9)?.unwrap_or_default(),
            "category_color": r.get::<_, Option<String>>(10)?.unwrap_or_else(|| "#64748b".to_string()),
        }))
    }) {
        for row in rows.flatten() {
            out.push(row);
        }
    }
    out
}
