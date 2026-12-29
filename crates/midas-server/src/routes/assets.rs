use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form, Json};
use midas_core::models::AssetSubtype;
use minijinja::context;
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::AppState;
use crate::templates::{
    avatar_hue, avatar_initials, format_es_number, format_eur, format_qty, load_user_context,
    render_page, subtype_label,
};

#[derive(Debug, Default, Deserialize)]
pub struct AssetForm {
    pub name: String,
    #[serde(default = "default_asset_type")]
    pub asset_type: String,
    #[serde(default)]
    pub asset_subtype: Option<String>,
    #[serde(default = "default_eur")]
    pub currency: String,
    #[serde(default)]
    pub ticker: Option<String>,
    #[serde(default)]
    pub isin: Option<String>,
    #[serde(default)]
    pub quantity: Option<f64>,
    #[serde(default)]
    pub current_price: Option<f64>,
    #[serde(default)]
    pub manual_value: Option<f64>,
}

fn default_asset_type() -> String {
    "stock".to_string()
}

fn default_eur() -> String {
    "EUR".to_string()
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub q: String,
}

#[derive(Debug, Deserialize)]
pub struct WatchlistForm {
    pub ticker: String,
    pub name: String,
    #[serde(default = "default_asset_type")]
    pub asset_type: String,
    #[serde(default = "default_eur")]
    pub currency: String,
}

#[derive(Debug, Deserialize)]
pub struct AlertForm {
    pub asset_id: i64,
    pub tipo: String,
    pub valor: f64,
}

/// `GET /activos`
pub async fn assets_list(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let fx_rates = crate::fx::ensure_fx_rates(&state).await;
    let (user, assets, groups, deleted_assets, watchlist, alerts, total_net_worth) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let assets = query_assets(&conn, uid, false, &fx_rates);
        let groups = group_assets(&assets);
        let total_net_worth: f64 = assets
            .iter()
            .filter_map(|a| a.get("value").and_then(|v| v.as_f64()))
            .sum();
        let deleted = query_assets(&conn, uid, true, &fx_rates);
        let watchlist = query_watchlist(&conn, uid);
        let alerts = query_alerts(&conn, uid);
        (
            user,
            assets,
            groups,
            deleted,
            watchlist,
            alerts,
            total_net_worth,
        )
    };
    let subtypes = vec![
        json!({ "value": "accion", "label": "Acción" }),
        json!({ "value": "etf", "label": "ETF" }),
        json!({ "value": "fondo", "label": "Fondo" }),
        json!({ "value": "cripto", "label": "Cripto" }),
        json!({ "value": "cuenta_bancaria", "label": "Cuenta" }),
        json!({ "value": "cuenta_remunerada", "label": "Cuenta remunerada" }),
        json!({ "value": "renta_fija", "label": "Renta fija" }),
        json!({ "value": "plan_pensiones", "label": "Plan de pensiones" }),
        json!({ "value": "inmueble_otro", "label": "Inmueble / Otro" }),
        json!({ "value": "pasivo_deuda", "label": "Pasivo / Deuda" }),
    ];
    render_page(
        &state,
        "activos.html",
        "/activos",
        user.as_ref(),
        &csrf,
        context! {
            assets => assets,
            groups => groups,
            subtypes => subtypes,
            total_net_worth => total_net_worth,
            total_net_worth_fmt => format_eur(total_net_worth),
            deleted_assets => deleted_assets,
            watchlist => watchlist,
            alerts => alerts,
        },
    )
}

/// `POST /activos`
pub async fn assets_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<AssetForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let subtype = form
        .asset_subtype
        .as_deref()
        .and_then(AssetSubtype::parse)
        .unwrap_or_else(|| AssetSubtype::classify_from_v1(&form.asset_type, &form.name));
    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let _ = conn.execute(
            "INSERT INTO assets (usuario_id, name, asset_type, asset_subtype, currency, ticker, isin, quantity, current_price, manual_value, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, CURRENT_TIMESTAMP)",
            params![
                uid,
                form.name.trim(),
                form.asset_type.trim(),
                subtype.as_str(),
                form.currency.trim().to_ascii_uppercase(),
                form.ticker.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                form.isin.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                form.quantity,
                form.current_price,
                form.manual_value,
            ],
        );
    }
    state.invalidate_evolution_cache();
    Redirect::to("/activos").into_response()
}

/// `GET /activos/nuevo` — HTMX modal form for creating an asset.
pub async fn asset_new_modal(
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
        json!({ "name": "name", "label": "Nombre", "kind": "text", "placeholder": "Ej. MSCI World", "required": true }),
        json!({
            "name": "asset_type",
            "label": "Tipo",
            "kind": "select",
            "required": true,
            "options": [
                { "value": "stock", "label": "Acción / ETF", "selected": true },
                { "value": "fund", "label": "Fondo", "selected": false },
                { "value": "crypto", "label": "Cripto", "selected": false },
                { "value": "bond", "label": "Renta fija", "selected": false },
                { "value": "cash", "label": "Efectivo", "selected": false },
                { "value": "real_estate", "label": "Inmueble", "selected": false },
                { "value": "other", "label": "Otro", "selected": false },
            ]
        }),
        json!({ "name": "ticker", "label": "Ticker", "kind": "text", "placeholder": "IWDA.AS", "required": false }),
        json!({ "name": "isin", "label": "ISIN", "kind": "text", "placeholder": "IE00B4L5Y983", "required": false }),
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
        json!({ "name": "manual_value", "label": "Valor manual (opcional)", "kind": "number", "step": "0.01", "required": false }),
    ];
    render_page(
        &state,
        "partials/modal.html",
        "/activos/nuevo",
        user.as_ref(),
        &csrf,
        context! {
            action => "/activos",
            method => "post",
            fields => fields,
            submit_label => "Guardar activo",
        },
    )
}

/// `POST /activos/fusionar` — safe redirect stub to `/activos/duplicados`.
pub async fn assets_merge_post(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    Redirect::to("/activos/duplicados").into_response()
}

/// `GET /activos/{id}`
pub async fn asset_detail(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let fx_rates = crate::fx::ensure_fx_rates(&state).await;
    let (user, asset, operations, history_chart) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let raw_asset = conn
            .query_row(
                "SELECT id, name, asset_type, COALESCE(asset_subtype, 'accion'), currency, ticker, isin, quantity, current_price, manual_value, avg_cost_override
                 FROM assets WHERE id = ?1 AND usuario_id = ?2",
                params![id, uid],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, Option<f64>>(7)?,
                        r.get::<_, Option<f64>>(8)?,
                        r.get::<_, Option<f64>>(9)?,
                        r.get::<_, Option<f64>>(10)?,
                    ))
                },
            )
            .ok();

        let mut ops_out = Vec::new();
        let mut op_qty = 0.0_f64;
        let mut op_cost = 0.0_f64;
        let mut has_ops = false;
        let mut op_price_points: Vec<(String, f64)> = Vec::new();
        let mut currency_for_fmt = "EUR".to_string();
        if let Some((_, _, _, _, ref ccy, _, _, _, _, _, _)) = raw_asset {
            currency_for_fmt = ccy.to_ascii_uppercase();
        }
        let fmt_native = |amount: f64, ccy: &str| -> String {
            if ccy.eq_ignore_ascii_case("EUR") {
                format_eur(amount)
            } else {
                format!(
                    "{} {}",
                    format_es_number(amount, 2),
                    ccy.to_ascii_uppercase()
                )
            }
        };

        if let Ok(mut stmt) = conn.prepare(
            "SELECT o.id, o.date, LOWER(o.type), o.quantity, o.unit_price, COALESCE(o.fee, 0)
             FROM operations o
             JOIN assets a ON a.id = o.asset_id
             WHERE o.asset_id = ?1 AND a.usuario_id = ?2
               AND o.status NOT IN ('pendiente', 'pending', 'rejected')
             ORDER BY o.date ASC, o.id ASC",
        ) && let Ok(rows) = stmt.query_map(params![id, uid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, f64>(5)?,
            ))
        }) {
            for (op_id, date, otype, qty, price, fee) in rows.flatten() {
                has_ops = true;
                match otype.as_str() {
                    "compra" | "buy" => {
                        op_qty += qty;
                        op_cost += qty * price + fee;
                    }
                    "venta" | "sell" => {
                        let avg = if op_qty > 0.0 { op_cost / op_qty } else { 0.0 };
                        op_qty = (op_qty - qty).max(0.0);
                        op_cost = (op_cost - avg * qty).max(0.0);
                    }
                    _ => {}
                }
                if price > 0.0 {
                    op_price_points.push((date.clone(), price));
                }
                let type_label = match otype.as_str() {
                    "compra" | "buy" => "Compra",
                    "venta" | "sell" => "Venta",
                    "dividendo" | "dividend" => "Dividendo",
                    other => other,
                };
                let total = qty * price + fee;
                ops_out.push(json!({
                    "id": op_id,
                    "op_date": date,
                    "op_type": type_label,
                    "quantity": format_qty(qty),
                    "price": price,
                    "price_fmt": fmt_native(price, &currency_for_fmt),
                    "fee": fee,
                    "fee_fmt": fmt_native(fee, &currency_for_fmt),
                    "total_fmt": fmt_native(total, &currency_for_fmt),
                }));
            }
        }
        ops_out.reverse();

        let mut hist_labels: Vec<String> = Vec::new();
        let mut hist_values: Vec<f64> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT date, price FROM price_history WHERE asset_id = ?1 ORDER BY date ASC LIMIT 365",
        ) && let Ok(rows) =
            stmt.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
        {
            for (d, p) in rows.flatten() {
                hist_labels.push(d);
                hist_values.push((p * 10000.0).round() / 10000.0);
            }
        }
        if hist_labels.len() < 2 && !op_price_points.is_empty() {
            hist_labels.clear();
            hist_values.clear();
            for (d, p) in op_price_points {
                hist_labels.push(d);
                hist_values.push((p * 10000.0).round() / 10000.0);
            }
            if let Some((_, _, _, _, _, _, _, _, Some(cp), _, _)) = raw_asset
                && cp > 0.0
            {
                hist_labels.push("Actual".to_string());
                hist_values.push((cp * 10000.0).round() / 10000.0);
            }
        }
        let history_chart = json!({
            "type": "line",
            "data": {
                "labels": hist_labels,
                "datasets": [{
                    "label": format!("Precio ({currency_for_fmt})"),
                    "data": hist_values,
                    "fill": true,
                    "tension": 0.28,
                    "pointRadius": 1.5,
                }],
            },
        });

        let asset = raw_asset.map(
            |(
                asset_id,
                name,
                asset_type,
                asset_subtype,
                currency,
                ticker,
                isin,
                db_qty,
                current_price,
                manual_value,
                avg_override,
            )| {
                let qty_opt = if has_ops { Some(op_qty) } else { db_qty };
                let qty = qty_opt.unwrap_or(0.0);
                let cp = current_price.unwrap_or(0.0);
                let raw_val = manual_value.unwrap_or(qty * cp);
                let mut val_eur = crate::fx::to_eur(raw_val, &currency, &fx_rates);
                if asset_subtype == "pasivo_deuda" && val_eur > 0.0 {
                    val_eur = -val_eur;
                }
                let avg_cost = avg_override
                    .or_else(|| {
                        if qty > 0.0 && op_cost > 0.0 {
                            Some(op_cost / qty)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0.0);
                let cost_eur = crate::fx::to_eur(avg_cost * qty, &currency, &fx_rates);
                let pnl_abs = if avg_cost > 0.0 && qty > 0.0 && manual_value.is_none() {
                    val_eur - cost_eur
                } else {
                    0.0
                };
                let pnl_pct = if avg_cost > 0.0 && cp > 0.0 && manual_value.is_none() {
                    ((cp - avg_cost) / avg_cost) * 100.0
                } else {
                    0.0
                };
                let price_fmt = match current_price {
                    Some(p) if p > 0.0 => fmt_native(p, &currency),
                    _ => "—".to_string(),
                };
                let avg_cost_fmt = if avg_cost > 0.0 {
                    fmt_native(avg_cost, &currency)
                } else {
                    "—".to_string()
                };
                json!({
                    "id": asset_id,
                    "name": name,
                    "asset_type": asset_type,
                    "asset_subtype": asset_subtype,
                    "currency": currency,
                    "ticker": ticker,
                    "isin": isin,
                    "quantity": qty_opt,
                    "quantity_fmt": qty_opt.map(format_qty).unwrap_or_else(|| "0".to_string()),
                    "current_price": current_price,
                    "price_fmt": price_fmt,
                    "avg_cost_fmt": avg_cost_fmt,
                    "manual_value": manual_value,
                    "value": (val_eur * 100.0).round() / 100.0,
                    "value_fmt": format_eur(val_eur),
                    "pnl_fmt": format_eur(pnl_abs),
                    "pnl_positive": pnl_abs >= 0.0,
                    "pnl_pct_fmt": format!("{}{}%", if pnl_pct >= 0.0 { "+" } else { "" }, format_es_number(pnl_pct, 2)),
                })
            },
        );
        (user, asset, ops_out, history_chart)
    };
    render_page(
        &state,
        "activo_detail.html",
        &format!("/activos/{id}"),
        user.as_ref(),
        &csrf,
        context! {
            asset => asset,
            operations => operations,
            history_chart => history_chart,
        },
    )
}

/// `GET /activos/{id}/intradia`
pub async fn asset_intraday(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return Json(json!({ "points": [] })).into_response(),
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE id = ?1 AND usuario_id = ?2",
            params![id, uid],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if exists == 0 {
        return Json(json!({ "points": [] })).into_response();
    }
    let mut points = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT ts, total_value FROM net_worth_intraday WHERE usuario_id = ?1 ORDER BY ts ASC LIMIT 200",
    ) && let Ok(rows) = stmt.query_map([uid], |r| {
        Ok(json!({
            "ts": r.get::<_, String>(0)?,
            "value": r.get::<_, f64>(1)?,
        }))
    }) {
        for p in rows.flatten() {
            points.push(p);
        }
    }
    Json(json!({ "asset_id": id, "points": points })).into_response()
}

/// `GET /activos/buscar`
pub async fn assets_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SearchQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return Json(json!({ "results": [] })).into_response(),
    };
    let pattern = format!("%{}%", q.q.trim());
    let conn = state.conn.lock().expect("db mutex poisoned");
    let mut results = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT id, name, ticker, isin, currency FROM assets
         WHERE usuario_id = ?1 AND deleted_at IS NULL
           AND (name LIKE ?2 OR COALESCE(ticker,'') LIKE ?2 OR COALESCE(isin,'') LIKE ?2)
         LIMIT 25",
    ) && let Ok(rows) = stmt.query_map(params![uid, pattern], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "name": r.get::<_, String>(1)?,
            "ticker": r.get::<_, Option<String>>(2)?,
            "isin": r.get::<_, Option<String>>(3)?,
            "currency": r.get::<_, String>(4)?,
        }))
    }) {
        for row in rows.flatten() {
            results.push(row);
        }
    }
    Json(json!({ "results": results })).into_response()
}

/// `GET /activos/duplicados`
pub async fn assets_duplicates(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return Json(json!({ "duplicates": [] })).into_response(),
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let mut dups = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT LOWER(COALESCE(NULLIF(isin,''), NULLIF(ticker,''), name)) AS key, COUNT(*) AS cnt
         FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL
         GROUP BY key HAVING cnt > 1",
    ) && let Ok(rows) = stmt.query_map([uid], |r| {
        Ok(json!({
            "key": r.get::<_, String>(0)?,
            "count": r.get::<_, i64>(1)?,
        }))
    }) {
        for row in rows.flatten() {
            dups.push(row);
        }
    }
    Json(json!({ "duplicates": dups })).into_response()
}

/// `POST /activos/{id}/eliminar` (soft-delete)
pub async fn asset_soft_delete(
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
        "UPDATE assets SET deleted_at = CURRENT_TIMESTAMP WHERE id = ?1 AND usuario_id = ?2",
        params![id, uid],
    );
    state.invalidate_evolution_cache();
    Redirect::to("/activos").into_response()
}

/// `POST /activos/{id}/restaurar`
pub async fn asset_restore(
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
        "UPDATE assets SET deleted_at = NULL WHERE id = ?1 AND usuario_id = ?2",
        params![id, uid],
    );
    state.invalidate_evolution_cache();
    Redirect::to("/activos").into_response()
}

/// `POST /activos/watchlist`
pub async fn watchlist_add(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<WatchlistForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "INSERT OR IGNORE INTO watchlist (usuario_id, ticker, name, asset_type, currency, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, CURRENT_TIMESTAMP)",
        params![
            uid,
            form.ticker.trim().to_ascii_uppercase(),
            form.name.trim(),
            form.asset_type.trim(),
            form.currency.trim().to_ascii_uppercase(),
        ],
    );
    Redirect::to("/activos").into_response()
}

/// `POST /activos/alertas`
pub async fn alert_add(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<AlertForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let conn = state.conn.lock().expect("db mutex poisoned");
    let _ = conn.execute(
        "INSERT INTO alertas (usuario_id, asset_id, tipo, valor, activa, created_at)
         VALUES (?1, ?2, ?3, ?4, 1, CURRENT_TIMESTAMP)",
        params![uid, form.asset_id, form.tipo.trim(), form.valor],
    );
    Redirect::to("/activos").into_response()
}

fn asset_group_meta(subtype: &str) -> (&'static str, &'static str, usize) {
    match subtype {
        "accion" | "etf" | "fondo" => ("Inversión", "trending-up", 0),
        "cripto" => ("Cripto", "coins", 1),
        "cuenta_bancaria" | "cuenta_remunerada" => ("Cuentas", "banknote", 2),
        "renta_fija" | "plan_pensiones" => ("Renta Fija y Planes", "landmark", 3),
        "pasivo_deuda" => ("Pasivos / Deuda", "credit-card", 5),
        _ => ("Inmuebles / Otro", "tag", 4),
    }
}

fn group_assets(assets: &[serde_json::Value]) -> Vec<serde_json::Value> {
    let defs: [(&str, &str); 6] = [
        ("Inversión", "trending-up"),
        ("Cripto", "coins"),
        ("Cuentas", "banknote"),
        ("Renta Fija y Planes", "landmark"),
        ("Inmuebles / Otro", "tag"),
        ("Pasivos / Deuda", "credit-card"),
    ];
    let mut buckets: [Vec<serde_json::Value>; 6] = Default::default();
    let mut subtotals = [0.0_f64; 6];
    for a in assets {
        let st = a
            .get("asset_subtype")
            .and_then(|v| v.as_str())
            .unwrap_or("inmueble_otro");
        let (_, _, idx) = asset_group_meta(st);
        let val = a.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0);
        subtotals[idx] += val;
        buckets[idx].push(a.clone());
    }
    let mut out = Vec::new();
    for (idx, (label, icon)) in defs.iter().enumerate() {
        if buckets[idx].is_empty() {
            continue;
        }
        let st = (subtotals[idx] * 100.0).round() / 100.0;
        out.push(json!({
            "label": label,
            "icon": icon,
            "subtotal": st,
            "subtotal_fmt": format_eur(st),
            "count": buckets[idx].len(),
            "rows": buckets[idx],
        }));
    }
    out
}

fn query_assets(
    conn: &rusqlite::Connection,
    uid: i64,
    deleted: bool,
    fx_rates: &BTreeMap<String, f64>,
) -> Vec<serde_json::Value> {
    let cond = if deleted {
        "deleted_at IS NOT NULL"
    } else {
        "deleted_at IS NULL"
    };

    // Aggregate confirmed buy/sell operations for accurate quantity and avg_cost.
    let mut op_qty: BTreeMap<i64, f64> = BTreeMap::new();
    let mut op_cost: BTreeMap<i64, f64> = BTreeMap::new();
    let mut has_ops: BTreeMap<i64, bool> = BTreeMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT o.asset_id, LOWER(o.type), o.quantity, o.unit_price, COALESCE(o.fee, 0)
         FROM operations o
         JOIN assets a ON a.id = o.asset_id
         WHERE a.usuario_id = ?1
           AND o.status NOT IN ('pendiente', 'pending', 'rejected')
         ORDER BY o.date ASC, o.id ASC",
    ) && let Ok(rows) = stmt.query_map([uid], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, f64>(2)?,
            r.get::<_, f64>(3)?,
            r.get::<_, f64>(4)?,
        ))
    }) {
        for (aid, otype, qty, price, fee) in rows.flatten() {
            match otype.as_str() {
                "compra" | "buy" => {
                    has_ops.insert(aid, true);
                    *op_qty.entry(aid).or_insert(0.0) += qty;
                    *op_cost.entry(aid).or_insert(0.0) += qty * price + fee;
                }
                "venta" | "sell" => {
                    has_ops.insert(aid, true);
                    let prev_q = *op_qty.get(&aid).unwrap_or(&0.0);
                    let prev_c = *op_cost.get(&aid).unwrap_or(&0.0);
                    let avg = if prev_q > 0.0 { prev_c / prev_q } else { 0.0 };
                    let new_q = (prev_q - qty).max(0.0);
                    op_qty.insert(aid, new_q);
                    op_cost.insert(aid, (prev_c - avg * qty).max(0.0));
                }
                _ => {}
            }
        }
    }

    let mut out = Vec::new();
    let sql = format!(
        "SELECT id, name, asset_type, COALESCE(asset_subtype,'accion'), currency, ticker,
                quantity, current_price, previous_close, manual_value, avg_cost_override
         FROM assets WHERE usuario_id = ?1 AND {cond} ORDER BY name ASC"
    );
    if let Ok(mut stmt) = conn.prepare(&sql)
        && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<f64>>(6)?,
                r.get::<_, Option<f64>>(7)?,
                r.get::<_, Option<f64>>(8)?,
                r.get::<_, Option<f64>>(9)?,
                r.get::<_, Option<f64>>(10)?,
            ))
        })
    {
        for (
            id,
            name,
            asset_type,
            asset_subtype,
            currency,
            ticker,
            db_qty,
            cur_price,
            prev_close,
            manual_val,
            avg_override,
        ) in rows.flatten()
        {
            let qty_opt = if has_ops.get(&id).copied().unwrap_or(false) {
                op_qty.get(&id).copied()
            } else {
                db_qty
            };
            let qty = qty_opt.unwrap_or(0.0);
            let cp = cur_price.unwrap_or(0.0);
            let pc = prev_close.unwrap_or(0.0);
            let mut value = crate::fx::to_eur(manual_val.unwrap_or(qty * cp), &currency, fx_rates);
            if asset_subtype == "pasivo_deuda" && value > 0.0 {
                value = -value;
            }
            let day_change_pct = if pc > 0.0 && cp > 0.0 {
                ((cp - pc) / pc) * 100.0
            } else {
                0.0
            };
            let avg_cost = avg_override
                .or_else(|| {
                    let c = *op_cost.get(&id).unwrap_or(&0.0);
                    if qty > 0.0 && c > 0.0 {
                        Some(c / qty)
                    } else {
                        None
                    }
                })
                .unwrap_or(0.0);
            let cost_eur = crate::fx::to_eur(avg_cost * qty, &currency, fx_rates);
            let pnl_abs = if avg_cost > 0.0 && qty > 0.0 && manual_val.is_none() {
                value - cost_eur
            } else {
                0.0
            };
            let pnl_pct = if avg_cost > 0.0 && cp > 0.0 && manual_val.is_none() {
                ((cp - avg_cost) / avg_cost) * 100.0
            } else {
                0.0
            };
            let quantity_fmt = qty_opt.map(format_qty).unwrap_or_default();
            let is_cash_or_debt = matches!(
                asset_subtype.as_str(),
                "cuenta_bancaria" | "cuenta_remunerada" | "pasivo_deuda"
            );
            let price_fmt = match cur_price {
                Some(p) if p > 0.0 && !is_cash_or_debt => {
                    if currency.eq_ignore_ascii_case("EUR") {
                        format_eur(p)
                    } else {
                        format!(
                            "{} {}",
                            format_es_number(p, 2),
                            currency.to_ascii_uppercase()
                        )
                    }
                }
                _ => "—".to_string(),
            };
            let initials = avatar_initials(&name);
            let hue = avatar_hue(&name);
            let st_label = subtype_label(&asset_subtype);

            out.push(json!({
                "id": id,
                "name": name,
                "asset_type": asset_type,
                "asset_subtype": asset_subtype,
                "subtype_label": st_label,
                "currency": currency,
                "ticker": ticker,
                "quantity": qty_opt,
                "quantity_fmt": quantity_fmt,
                "current_price": cur_price,
                "current_price_fmt": cur_price.map(format_eur).unwrap_or_default(),
                "price_fmt": price_fmt,
                "previous_close": prev_close,
                "day_change_pct": (day_change_pct * 100.0).round() / 100.0,
                "day_change_pct_fmt": format!("{}{}%", if day_change_pct >= 0.0 { "+" } else { "" }, format_es_number(day_change_pct, 2)),
                "value": (value * 100.0).round() / 100.0,
                "value_fmt": format_eur(value),
                "avg_cost": if avg_cost > 0.0 { Some((avg_cost * 100.0).round() / 100.0) } else { None },
                "avg_cost_fmt": if avg_cost > 0.0 { format_eur(avg_cost) } else { String::new() },
                "pnl_abs": (pnl_abs * 100.0).round() / 100.0,
                "pnl_abs_fmt": format_eur(pnl_abs),
                "pnl_fmt": format_eur(pnl_abs),
                "pnl_positive": pnl_abs >= 0.0,
                "pnl_pct": (pnl_pct * 100.0).round() / 100.0,
                "pnl_pct_fmt": format!("{}{}%", if pnl_pct >= 0.0 { "+" } else { "" }, format_es_number(pnl_pct, 2)),
                "manual_value": manual_val,
                "avatar_initials": initials,
                "avatar_hue": hue,
            }));
        }
    }
    out
}

fn query_watchlist(conn: &rusqlite::Connection, uid: i64) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT id, ticker, name, asset_type, currency, current_price FROM watchlist
         WHERE usuario_id = ?1 ORDER BY ticker ASC",
    ) && let Ok(rows) = stmt.query_map([uid], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "ticker": r.get::<_, String>(1)?,
            "name": r.get::<_, String>(2)?,
            "asset_type": r.get::<_, String>(3)?,
            "currency": r.get::<_, String>(4)?,
            "current_price": r.get::<_, Option<f64>>(5)?,
        }))
    }) {
        for row in rows.flatten() {
            out.push(row);
        }
    }
    out
}

fn query_alerts(conn: &rusqlite::Connection, uid: i64) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT id, asset_id, tipo, valor, activa FROM alertas WHERE usuario_id = ?1 ORDER BY id DESC",
    ) && let Ok(rows) = stmt.query_map([uid], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "asset_id": r.get::<_, i64>(1)?,
            "tipo": r.get::<_, String>(2)?,
            "valor": r.get::<_, f64>(3)?,
            "activa": r.get::<_, i64>(4)? != 0,
        }))
    }) {
        for row in rows.flatten() {
            out.push(row);
        }
    }
    out
}
