use std::collections::BTreeMap;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use midas_core::splitwise::simplify_debts;
use minijinja::context;
use rusqlite::params;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::AppState;
use crate::templates::{format_eur, load_user_context, render_page};

#[derive(Debug, Deserialize)]
pub struct SharedGroupForm {
    pub name: String,
    #[serde(default = "default_eur")]
    pub currency: String,
}

fn default_eur() -> String {
    "EUR".to_string()
}

/// `GET /compartidos`
pub async fn shared_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, groups, total_te_deben, total_debes) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut raw_groups: Vec<(i64, String, String, String)> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, currency, created_at FROM shared_groups WHERE usuario_id = ?1 ORDER BY id DESC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        }) {
            for row in rows.flatten() {
                raw_groups.push(row);
            }
        }

        let mut groups = Vec::new();
        let mut total_te_deben = 0.0_f64;
        let mut total_debes = 0.0_f64;

        for (gid, gname, gcurr, gcreated) in raw_groups {
            let mut member_names: BTreeMap<i64, String> = BTreeMap::new();
            let mut balances: BTreeMap<i64, Decimal> = BTreeMap::new();
            let mut owner_member_id: Option<i64> = None;
            if let Ok(mut stmt) = conn.prepare(
                "SELECT id, name, is_owner FROM shared_members WHERE group_id = ?1 ORDER BY id ASC",
            ) && let Ok(rows) = stmt.query_map([gid], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? != 0,
                ))
            }) {
                for (mid, mname, is_owner) in rows.flatten() {
                    if is_owner {
                        owner_member_id = Some(mid);
                    }
                    member_names.insert(mid, mname);
                    balances.insert(mid, Decimal::ZERO);
                }
            }

            let mut expenses = Vec::new();
            let mut total_spent = Decimal::ZERO;
            if let Ok(mut stmt) = conn.prepare(
                "SELECT e.id, e.paid_by_member_id, e.date, e.description, e.amount, e.split_mode
                 FROM shared_expenses e
                 WHERE e.group_id = ?1
                 ORDER BY e.date DESC, e.id DESC",
            ) && let Ok(rows) = stmt.query_map([gid], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, f64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            }) {
                for (eid, paid_by, date, desc, amt_f64, split_mode) in rows.flatten() {
                    let amt = Decimal::from_f64_retain(amt_f64)
                        .or_else(|| format!("{amt_f64:.2}").parse::<Decimal>().ok())
                        .unwrap_or(Decimal::ZERO);
                    total_spent += amt;
                    *balances.entry(paid_by).or_insert(Decimal::ZERO) += amt;
                    let paid_by_name = member_names
                        .get(&paid_by)
                        .cloned()
                        .unwrap_or_else(|| "?".to_string());
                    expenses.push(json!({
                        "id": eid,
                        "date": date,
                        "description": desc,
                        "amount": (amt_f64 * 100.0).round() / 100.0,
                        "amount_fmt": format_eur(amt_f64),
                        "paid_by": paid_by_name,
                        "split_mode": split_mode,
                    }));
                }
            }

            if let Ok(mut stmt) = conn.prepare(
                "SELECT s.member_id, s.share_amount
                 FROM shared_expense_shares s
                 JOIN shared_expenses e ON e.id = s.expense_id
                 WHERE e.group_id = ?1",
            ) && let Ok(rows) =
                stmt.query_map([gid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?)))
            {
                for (mid, share_f64) in rows.flatten() {
                    let share = Decimal::from_f64_retain(share_f64)
                        .or_else(|| format!("{share_f64:.2}").parse::<Decimal>().ok())
                        .unwrap_or(Decimal::ZERO);
                    *balances.entry(mid).or_insert(Decimal::ZERO) -= share;
                }
            }

            let owner_net = owner_member_id
                .and_then(|oid| balances.get(&oid))
                .and_then(|d| d.to_f64())
                .unwrap_or(0.0);
            let te_deben = if owner_net > 0.0 { owner_net } else { 0.0 };
            let debes = if owner_net < 0.0 {
                owner_net.abs()
            } else {
                0.0
            };
            total_te_deben += te_deben;
            total_debes += debes;

            let transfers = simplify_debts(&balances);
            let settlements: Vec<serde_json::Value> = transfers
                .into_iter()
                .map(|t| {
                    let from = member_names
                        .get(&t.from_member_id)
                        .cloned()
                        .unwrap_or_else(|| "?".to_string());
                    let to = member_names
                        .get(&t.to_member_id)
                        .cloned()
                        .unwrap_or_else(|| "?".to_string());
                    let amt = t.amount.to_f64().unwrap_or(0.0);
                    json!({
                        "from": from,
                        "to": to,
                        "amount": (amt * 100.0).round() / 100.0,
                        "amount_fmt": format_eur(amt),
                    })
                })
                .collect();

            let member_balances: Vec<serde_json::Value> = balances
                .iter()
                .map(|(mid, bal)| {
                    let b = bal.to_f64().unwrap_or(0.0);
                    json!({
                        "name": member_names.get(mid).cloned().unwrap_or_default(),
                        "balance": (b * 100.0).round() / 100.0,
                        "balance_fmt": format_eur(b),
                        "is_owner": Some(*mid) == owner_member_id,
                    })
                })
                .collect();

            let total_spent_f64 = total_spent.to_f64().unwrap_or(0.0);
            groups.push(json!({
                "id": gid,
                "name": gname,
                "currency": gcurr,
                "created_at": gcreated,
                "member_count": member_names.len(),
                "total_spent": (total_spent_f64 * 100.0).round() / 100.0,
                "total_spent_fmt": format_eur(total_spent_f64),
                "net_balance": (owner_net * 100.0).round() / 100.0,
                "net_balance_fmt": format_eur(owner_net),
                "te_deben": (te_deben * 100.0).round() / 100.0,
                "te_deben_fmt": format_eur(te_deben),
                "debes": (debes * 100.0).round() / 100.0,
                "debes_fmt": format_eur(debes),
                "members": member_balances,
                "expenses": expenses,
                "settlements": settlements,
            }));
        }

        (user, groups, total_te_deben, total_debes)
    };
    let total_neto = total_te_deben - total_debes;
    render_page(
        &state,
        "compartidos.html",
        "/compartidos",
        user.as_ref(),
        &csrf,
        context! {
            groups => groups,
            te_deben => (total_te_deben * 100.0).round() / 100.0,
            te_deben_fmt => format_eur(total_te_deben),
            debes => (total_debes * 100.0).round() / 100.0,
            debes_fmt => format_eur(total_debes),
            total_neto => (total_neto * 100.0).round() / 100.0,
            total_neto_fmt => format_eur(total_neto),
        },
    )
}

/// `POST /compartidos`
pub async fn shared_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<SharedGroupForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "INSERT INTO shared_groups (usuario_id, name, currency) VALUES (?1, ?2, ?3)",
        params![
            uid,
            form.name.trim(),
            form.currency.trim().to_ascii_uppercase()
        ],
    );
    Redirect::to("/compartidos").into_response()
}

/// `GET /compartidos/nuevo` — HTMX modal form for creating a shared expense group.
pub async fn shared_new_modal(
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
        json!({ "name": "name", "label": "Nombre del grupo", "kind": "text", "placeholder": "Viaje verano", "required": true }),
        json!({
            "name": "currency",
            "label": "Divisa",
            "kind": "select",
            "required": true,
            "options": [
                { "value": "EUR", "label": "EUR", "selected": true },
                { "value": "USD", "label": "USD", "selected": false },
                { "value": "GBP", "label": "GBP", "selected": false },
            ]
        }),
    ];
    render_page(
        &state,
        "partials/modal.html",
        "/compartidos/nuevo",
        user.as_ref(),
        &csrf,
        context! {
            action => "/compartidos",
            method => "post",
            fields => fields,
            submit_label => "Crear grupo",
        },
    )
}
