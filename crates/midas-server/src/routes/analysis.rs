use std::collections::BTreeMap;

use axum::Extension;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::{Datelike, NaiveDate, Utc};
use midas_core::fire::{FireParams, simulate_fire};
use midas_core::performance::{CashFlow, compute_cagr, compute_twr, compute_xirr};
use minijinja::context;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::AppState;
use crate::templates::{
    format_es_number, format_eur, load_user_context, month_label_es, render_page,
};

/// `GET /analisis`
pub async fn analysis_get(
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
    let data = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);

        // Compute per-asset net quantity from confirmed operations.
        let mut op_qty: BTreeMap<i64, f64> = BTreeMap::new();
        let mut cashflows: Vec<CashFlow> = Vec::new();
        let mut total_dividends = 0.0_f64;
        let mut total_interest = 0.0_f64;
        let mut div_by_month: BTreeMap<String, f64> = BTreeMap::new();

        if let Ok(mut stmt) = conn.prepare(
            "SELECT o.asset_id, LOWER(o.type), o.date, o.quantity, o.unit_price, COALESCE(o.fee, 0)
             FROM operations o
             JOIN assets a ON a.id = o.asset_id
             WHERE a.usuario_id = ?1
               AND o.status NOT IN ('pendiente', 'pending', 'rejected')
             ORDER BY o.date ASC, o.id ASC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, f64>(5)?,
            ))
        }) {
            for (aid, otype, date_s, qty, price, fee) in rows.flatten() {
                let parsed_date = NaiveDate::parse_from_str(&date_s, "%Y-%m-%d").ok();
                match otype.as_str() {
                    "compra" | "buy" => {
                        *op_qty.entry(aid).or_insert(0.0) += qty;
                        if let Some(d) = parsed_date {
                            let amt = -(qty * price + fee);
                            if let Ok(dec) = format!("{amt:.2}").parse::<Decimal>() {
                                cashflows.push(CashFlow {
                                    date: d,
                                    amount: dec,
                                });
                            }
                        }
                    }
                    "venta" | "sell" => {
                        let prev = *op_qty.get(&aid).unwrap_or(&0.0);
                        op_qty.insert(aid, (prev - qty).max(0.0));
                        if let Some(d) = parsed_date {
                            let amt = qty * price - fee;
                            if let Ok(dec) = format!("{amt:.2}").parse::<Decimal>() {
                                cashflows.push(CashFlow {
                                    date: d,
                                    amount: dec,
                                });
                            }
                        }
                    }
                    "dividendo" | "dividend" => {
                        let amt = qty * price;
                        total_dividends += amt;
                        if let Some(ym) = date_s.get(..7) {
                            *div_by_month.entry(ym.to_string()).or_insert(0.0) += amt;
                        }
                    }
                    "interes" | "interest" => {
                        let amt = qty * price;
                        total_interest += amt;
                        if let Some(ym) = date_s.get(..7) {
                            *div_by_month.entry(ym.to_string()).or_insert(0.0) += amt;
                        }
                    }
                    _ => {}
                }
            }
        }

        // Load assets for X-Ray checks and breakdown charts.
        let mut divisa_map: BTreeMap<String, f64> = BTreeMap::new();
        let mut region_map: BTreeMap<String, f64> = BTreeMap::new();
        let mut sector_map: BTreeMap<String, f64> = BTreeMap::new();
        let mut pos_assets: Vec<(String, String, f64, bool, bool)> = Vec::new();
        let mut total_positive = 0.0_f64;
        let mut net_worth_now = 0.0_f64;

        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, COALESCE(asset_subtype, 'accion'), currency, COALESCE(exposure_currency, currency),
                    COALESCE(NULLIF(region,''), 'Sin asignar'), COALESCE(NULLIF(sector,''), 'Sin asignar'),
                    quantity, current_price, previous_close, manual_value, last_price_update
             FROM assets
             WHERE usuario_id = ?1 AND deleted_at IS NULL",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<f64>>(7)?,
                r.get::<_, Option<f64>>(8)?,
                r.get::<_, Option<f64>>(9)?,
                r.get::<_, Option<f64>>(10)?,
                r.get::<_, Option<String>>(11)?,
            ))
        }) {
            for (
                id,
                name,
                subtype,
                currency,
                exp_currency,
                region,
                sector,
                db_qty,
                cur_price,
                prev_close,
                manual_val,
                _last_update,
            ) in rows.flatten()
            {
                let qty = op_qty.get(&id).copied().or(db_qty).unwrap_or(0.0);
                let cp = cur_price.unwrap_or(0.0);
                let mut val =
                    crate::fx::to_eur(manual_val.unwrap_or(qty * cp), &currency, &fx_rates);
                if subtype == "pasivo_deuda" && val > 0.0 {
                    val = -val;
                }
                net_worth_now += val;
                if val <= 0.0 || subtype == "pasivo_deuda" {
                    continue;
                }
                total_positive += val;
                *divisa_map.entry(exp_currency.to_ascii_uppercase()).or_insert(0.0) += val;
                *region_map.entry(region).or_insert(0.0) += val;
                *sector_map.entry(sector).or_insert(0.0) += val;

                let is_invested = matches!(
                    subtype.as_str(),
                    "accion" | "etf" | "fondo" | "cripto" | "renta_fija" | "plan_pensiones"
                );
                let stale = is_invested
                    && (cur_price.unwrap_or(0.0) <= 0.0
                        || prev_close.is_some_and(|pc| (pc - cp).abs() < 1e-9));
                pos_assets.push((name, subtype, val, is_invested, stale));
            }
        }

        // X-Ray checks.
        let mut checks: Vec<serde_json::Value> = Vec::new();
        let mut has_warn = false;
        if total_positive > 0.0 {
            for (name, _subtype, val, is_invested, _stale) in &pos_assets {
                if *is_invested {
                    let w = (val / total_positive) * 100.0;
                    if w > 25.0 {
                        has_warn = true;
                        checks.push(json!({
                            "level": "warn",
                            "titulo": format!("Concentración alta en {name}"),
                            "detalle": format!("Representa el {}% de tus activos positivos (umbral recomendado: 25%).", format_es_number(w, 1)),
                        }));
                    }
                }
            }
            for (curr, val) in &divisa_map {
                let w = (val / total_positive) * 100.0;
                if w > 50.0 {
                    checks.push(json!({
                        "level": if curr == "EUR" { "info" } else { "warn" },
                        "titulo": format!("Alta exposición a {curr}"),
                        "detalle": format!("El {}% de tus activos está expuesto a {curr}.", format_es_number(w, 1)),
                    }));
                }
            }
            let stale_names: Vec<String> = pos_assets
                .iter()
                .filter(|(_, _, _, is_inv, stale)| *is_inv && *stale)
                .map(|(n, _, _, _, _)| n.clone())
                .collect();
            if !stale_names.is_empty() {
                checks.push(json!({
                    "level": "info",
                    "titulo": "Precios sin variación reciente",
                    "detalle": format!("{} activo(s) con precio estancado o sin actualizar: {}.", stale_names.len(), stale_names.join(", ")),
                }));
            }
        }
        if !has_warn {
            checks.insert(
                0,
                json!({
                    "level": "ok",
                    "titulo": "Cartera equilibrada",
                    "detalle": if total_positive > 0.0 {
                        "Ninguna posición individual supera el 25% de concentración."
                    } else {
                        "Añade activos para ejecutar el diagnóstico X-Ray."
                    },
                }),
            );
        }

        // Snapshots for TWR, CAGR, volatility, max drawdown, and annual returns.
        let mut snaps: Vec<(String, f64)> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT date, total_value FROM net_worth_snapshots
             WHERE usuario_id = ?1 ORDER BY date ASC",
        ) && let Ok(rows) =
            stmt.query_map([uid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
        {
            for row in rows.flatten() {
                snaps.push(row);
            }
        }

        let mut sub_returns = Vec::new();
        let mut peak = 0.0_f64;
        let mut max_dd = 0.0_f64;
        for w in snaps.windows(2) {
            let v0 = w[0].1;
            let v1 = w[1].1;
            if v0 > 0.0 {
                sub_returns.push((v1 - v0) / v0);
            }
            if v1 > peak {
                peak = v1;
            }
            if peak > 0.0 {
                let dd = (v1 - peak) / peak;
                if dd < max_dd {
                    max_dd = dd;
                }
            }
        }

        let twr = compute_twr(&sub_returns).map(|r| r * 100.0);
        let cagr = if snaps.len() >= 2 {
            let (d0, v0) = &snaps[0];
            let (d1, v1) = &snaps[snaps.len() - 1];
            match (
                NaiveDate::parse_from_str(d0, "%Y-%m-%d"),
                NaiveDate::parse_from_str(d1, "%Y-%m-%d"),
            ) {
                (Ok(a), Ok(b)) => {
                    let years = (b - a).num_days() as f64 / 365.25;
                    compute_cagr(*v0, *v1, years).map(|r| r * 100.0)
                }
                _ => None,
            }
        } else {
            None
        };

        if net_worth_now > 0.0
            && !cashflows.is_empty()
            && let Ok(dec) = format!("{net_worth_now:.2}").parse::<Decimal>()
        {
            cashflows.push(CashFlow {
                date: Utc::now().date_naive(),
                amount: dec,
            });
        }
        let xirr = compute_xirr(&cashflows).map(|r| r * 100.0);

        let volatility = if sub_returns.len() >= 2 {
            let mean = sub_returns.iter().sum::<f64>() / sub_returns.len() as f64;
            let var = sub_returns.iter().map(|r| (r - mean).powi(2)).sum::<f64>()
                / (sub_returns.len() - 1) as f64;
            Some(var.sqrt() * 100.0 * (12.0_f64).sqrt())
        } else {
            None
        };

        // Annual rows grouped by year.
        let mut by_year: BTreeMap<i32, (f64, f64)> = BTreeMap::new();
        for (date_s, val) in &snaps {
            if let Ok(year) = date_s.get(..4).unwrap_or("").parse::<i32>() {
                by_year
                    .entry(year)
                    .and_modify(|e| e.1 = *val)
                    .or_insert((*val, *val));
            }
        }
        let anual: Vec<serde_json::Value> = by_year
            .into_iter()
            .map(|(y, (start_v, end_v))| {
                let ret_pct = if start_v > 0.0 {
                    ((end_v - start_v) / start_v) * 100.0
                } else {
                    0.0
                };
                json!({
                    "year": y,
                    "start_value": start_v,
                    "start_value_fmt": format_eur(start_v),
                    "end_value": end_v,
                    "end_value_fmt": format_eur(end_v),
                    "return_pct": (ret_pct * 100.0).round() / 100.0,
                    "return_pct_fmt": format!("{}{}%", if ret_pct >= 0.0 { "+" } else { "" }, format_es_number(ret_pct, 2)),
                    "positive": ret_pct >= 0.0,
                })
            })
            .collect();

        let map_to_chart_json = |m: &BTreeMap<String, f64>| -> String {
            let labels: Vec<String> = m.keys().cloned().collect();
            let values: Vec<f64> = m.values().map(|v| (*v * 100.0).round() / 100.0).collect();
            serde_json::to_string(&json!({ "labels": labels, "values": values }))
                .unwrap_or_else(|_| r#"{"labels":[],"values":[]}"#.into())
        };
        let map_to_doughnut = |m: &BTreeMap<String, f64>| -> serde_json::Value {
            let labels: Vec<String> = m.keys().cloned().collect();
            let values: Vec<f64> = m.values().map(|v| (*v * 100.0).round() / 100.0).collect();
            json!({
                "type": "doughnut",
                "data": {
                    "labels": labels,
                    "datasets": [{
                        "data": values,
                    }],
                },
            })
        };
        let returns_chart = json!({
            "type": "line",
            "data": {
                "labels": snaps.iter().map(|(d, _)| d.clone()).collect::<Vec<_>>(),
                "datasets": [{
                    "label": "Patrimonio",
                    "data": snaps.iter().map(|(_, v)| (*v * 100.0).round() / 100.0).collect::<Vec<_>>(),
                }],
            },
        });
        let dividends_chart = json!({
            "type": "bar",
            "data": {
                "labels": div_by_month.keys().map(|ym| month_label_es(ym)).collect::<Vec<_>>(),
                "datasets": [{
                    "label": "Dividendos e intereses",
                    "data": div_by_month.values().map(|v| (*v * 100.0).round() / 100.0).collect::<Vec<_>>(),
                }],
            },
        });
        let xray_alerts: Vec<serde_json::Value> = checks
            .iter()
            .map(|c| {
                json!({
                    "level": c.get("level").and_then(|v| v.as_str()).unwrap_or("info"),
                    "title": c.get("titulo").and_then(|v| v.as_str()).unwrap_or(""),
                    "message": c.get("detalle").and_then(|v| v.as_str()).unwrap_or(""),
                })
            })
            .collect();
        let annual_returns: Vec<serde_json::Value> = anual
            .iter()
            .map(|r| {
                json!({
                    "year": r.get("year").and_then(|v| v.as_i64()).unwrap_or(0),
                    "start_fmt": r.get("start_value_fmt").and_then(|v| v.as_str()).unwrap_or("—"),
                    "end_fmt": r.get("end_value_fmt").and_then(|v| v.as_str()).unwrap_or("—"),
                    "return_fmt": r.get("return_pct_fmt").and_then(|v| v.as_str()).unwrap_or("—"),
                    "positive": r.get("positive").and_then(|v| v.as_bool()).unwrap_or(true),
                })
            })
            .collect();

        (
            user,
            checks,
            xray_alerts,
            twr,
            xirr,
            cagr,
            volatility,
            max_dd * 100.0,
            anual,
            annual_returns,
            map_to_chart_json(&divisa_map),
            map_to_chart_json(&region_map),
            map_to_chart_json(&sector_map),
            map_to_doughnut(&divisa_map),
            map_to_doughnut(&region_map),
            map_to_doughnut(&sector_map),
            returns_chart,
            dividends_chart,
            total_dividends,
            total_interest,
        )
    };

    let (
        user,
        checks,
        xray_alerts,
        twr,
        xirr,
        cagr,
        volatility,
        max_dd_pct,
        anual,
        annual_returns,
        divisa_json,
        region_json,
        sector_json,
        currency_chart,
        region_chart,
        sector_chart,
        returns_chart,
        dividends_chart,
        total_dividends,
        total_interest,
    ) = data;

    let fmt_opt_pct = |v: Option<f64>| -> String {
        match v {
            Some(p) => format!(
                "{}{}%",
                if p >= 0.0 { "+" } else { "" },
                format_es_number(p, 2)
            ),
            None => "—".to_string(),
        }
    };
    let total_income_inv = total_dividends + total_interest;

    render_page(
        &state,
        "analisis.html",
        "/analisis",
        user.as_ref(),
        &csrf,
        context! {
            year => Utc::now().year(),
            checks => checks,
            xray_alerts => xray_alerts,
            twr => twr,
            xirr => xirr,
            cagr => cagr,
            anual => anual,
            annual_returns => annual_returns,
            divisa_json => divisa_json,
            region_json => region_json,
            sector_json => sector_json,
            currency_chart => currency_chart,
            region_chart => region_chart,
            sector_chart => sector_chart,
            returns_chart => &returns_chart,
            perf_chart => &returns_chart,
            dividends_chart => dividends_chart,
            total_dividends => total_dividends,
            total_dividends_fmt => format_eur(total_dividends),
            total_interest => total_interest,
            total_interest_fmt => format_eur(total_interest),
            total_income_inv => total_income_inv,
            total_income_inv_fmt => format_eur(total_income_inv),
            metrics => json!({
                "twr_fmt": fmt_opt_pct(twr),
                "twr_positive": twr.unwrap_or(0.0) >= 0.0,
                "xirr_fmt": fmt_opt_pct(xirr),
                "xirr_positive": xirr.unwrap_or(0.0) >= 0.0,
                "cagr_fmt": fmt_opt_pct(cagr),
                "cagr_positive": cagr.unwrap_or(0.0) >= 0.0,
                "volatility_fmt": volatility.map(|v| format!("{}%", format_es_number(v, 2))).unwrap_or_else(|| "—".to_string()),
                "max_dd_fmt": format!("{}%", format_es_number(max_dd_pct, 2)),
            }),
        },
    )
}

/// `GET /analisis/rebalanceo`
pub async fn rebalance_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let _fx_rates = crate::fx::ensure_fx_rates(&state).await;
    let (user, targets) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut targets = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT asset_subtype, target_pct FROM asset_class_targets WHERE usuario_id = ?1 ORDER BY asset_subtype ASC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok(json!({
                "asset_subtype": r.get::<_, String>(0)?,
                "target_pct": r.get::<_, String>(1)?,
            }))
        }) {
            for row in rows.flatten() {
                targets.push(row);
            }
        }
        (user, targets)
    };
    render_page(
        &state,
        "rebalanceo.html",
        "/analisis/rebalanceo",
        user.as_ref(),
        &csrf,
        context! { targets => targets },
    )
}

/// `GET /analisis/fiscalidad`
pub async fn fiscal_get(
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
    let year = Utc::now().year();
    render_page(
        &state,
        "fiscalidad.html",
        "/analisis/fiscalidad",
        user.as_ref(),
        &csrf,
        context! {
            tax_year => year,
            year => year,
            lots => Vec::<serde_json::Value>::new(),
            summary => json!({
                "gains_positive": true,
                "realized_net_fmt": "0,00 €",
                "dividends_fmt": "0,00 €",
                "interest_fmt": "0,00 €",
                "withholding_fmt": "0,00 €",
            }),
        },
    )
}

#[derive(Debug, Default, Deserialize)]
pub struct FireQuery {
    pub gasto_anual: Option<f64>,
    pub aporte_mensual: Option<f64>,
    pub rentabilidad: Option<f64>,
    pub swr: Option<f64>,
    pub inflacion: Option<f64>,
    pub comisiones: Option<f64>,
    pub volatilidad: Option<f64>,
    pub horizonte: Option<u32>,
    pub semilla: Option<u64>,
}

/// `GET /analisis/fire` (and `/fire`)
pub async fn fire_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Query(q): Query<FireQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let fx_rates = crate::fx::ensure_fx_rates(&state).await;
    let (user, net_worth_now) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut nw = 0.0_f64;
        if let Ok(mut stmt) = conn.prepare(
            "SELECT COALESCE(asset_subtype, 'accion'), currency,
                    COALESCE(manual_value, COALESCE(quantity, 0) * COALESCE(current_price, 0))
             FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
            ))
        }) {
            for (subtype, currency, raw_val) in rows.flatten() {
                let mut val = crate::fx::to_eur(raw_val, &currency, &fx_rates);
                if subtype == "pasivo_deuda" && val > 0.0 {
                    val = -val;
                }
                nw += val;
            }
        }
        (user, nw)
    };

    let annual_expense = q
        .gasto_anual
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(24_000.0);
    let monthly_contribution = q
        .aporte_mensual
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(1_000.0);
    let annual_return_pct = q.rentabilidad.filter(|v| v.is_finite()).unwrap_or(7.0);
    let swr_pct = q.swr.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(4.0);
    let inflation_pct = q
        .inflacion
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(2.5);
    let fee_pct = q
        .comisiones
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.2);
    let annual_volatility_pct = q
        .volatilidad
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(15.0);
    let horizon_years = q.horizonte.unwrap_or(30).clamp(1, 60);
    let seed = q.semilla.unwrap_or(42);

    let sim = simulate_fire(&FireParams {
        current_net_worth: net_worth_now,
        monthly_contribution,
        annual_expense,
        annual_return_pct,
        inflation_pct,
        fee_pct,
        swr_pct,
        annual_volatility_pct,
        horizon_years,
        withdrawal_years: 30,
        scenarios: 500,
        seed,
    });

    let round2 = |v: f64| (v * 100.0).round() / 100.0;
    let target_line: Vec<f64> = vec![round2(sim.fire_target); sim.labels.len()];

    let fire_chart = json!({
        "type": "line",
        "data": {
            "labels": sim.labels,
            "datasets": [
                {
                    "label": "P95 (Optimista)",
                    "data": sim.p95.iter().map(|&v| round2(v)).collect::<Vec<_>>(),
                    "borderColor": "#34d399",
                    "backgroundColor": "rgba(52, 211, 153, 0.08)",
                    "fill": false,
                    "tension": 0.25,
                    "pointRadius": 0,
                },
                {
                    "label": "P50 (Mediana)",
                    "data": sim.p50.iter().map(|&v| round2(v)).collect::<Vec<_>>(),
                    "borderColor": "#4f8ef7",
                    "backgroundColor": "rgba(79, 142, 247, 0.14)",
                    "fill": false,
                    "tension": 0.25,
                    "pointRadius": 0,
                },
                {
                    "label": "P25",
                    "data": sim.p25.iter().map(|&v| round2(v)).collect::<Vec<_>>(),
                    "borderColor": "#fbbf24",
                    "backgroundColor": "rgba(251, 191, 36, 0.08)",
                    "fill": false,
                    "tension": 0.25,
                    "pointRadius": 0,
                },
                {
                    "label": "P5 (Pesimista)",
                    "data": sim.p5.iter().map(|&v| round2(v)).collect::<Vec<_>>(),
                    "borderColor": "#f87171",
                    "backgroundColor": "rgba(248, 113, 113, 0.08)",
                    "fill": false,
                    "tension": 0.25,
                    "pointRadius": 0,
                },
                {
                    "label": "Objetivo FIRE",
                    "data": target_line,
                    "borderColor": "#98a6bd",
                    "borderDash": [6, 4],
                    "fill": false,
                    "pointRadius": 0,
                },
            ],
        },
    });

    let years_to_fire = sim
        .years_to_fire
        .map(|y| y.to_string())
        .unwrap_or_else(|| "—".to_string());

    let scenarios_table: Vec<serde_json::Value> = sim
        .scenarios_table
        .iter()
        .map(|row| {
            json!({
                "label": row.label,
                "annual_return_pct_fmt": format!("{}%", format_es_number(row.annual_return_pct, 1)),
                "years_to_fire_fmt": row.years_to_fire.map(|y| y.to_string()).unwrap_or_else(|| "—".to_string()),
                "ending_real_p50_fmt": format_eur(row.ending_real_p50),
                "success_rate_pct_fmt": format!("{}%", format_es_number(row.success_rate_pct, 1)),
            })
        })
        .collect();

    let drawdown = json!({
        "withdrawal_years": sim.drawdown.withdrawal_years,
        "survival_rate_pct_fmt": format!("{}%", format_es_number(sim.drawdown.survival_rate_pct, 1)),
        "median_ending_real_fmt": format_eur(sim.drawdown.median_ending_real),
        "max_drawdown_pct_fmt": format!("{}%", format_es_number(sim.drawdown.max_drawdown_pct, 1)),
    });

    render_page(
        &state,
        "fire.html",
        "/analisis/fire",
        user.as_ref(),
        &csrf,
        context! {
            fire_chart => fire_chart,
            scenarios_table => scenarios_table,
            drawdown => drawdown,
            fire => json!({
                "current_fmt": format_eur(net_worth_now),
                "target_fmt": format_eur(sim.fire_target),
                "swr_pct": swr_pct,
                "swr_pct_fmt": format_es_number(swr_pct, 1),
                "progress_pct_fmt": format!("{}%", format_es_number(sim.progress_pct, 1)),
                "bar_pct": sim.progress_pct.clamp(0.0, 100.0).round(),
                "years_to_fire": years_to_fire,
                "real_net_return_pct_fmt": format_es_number(sim.real_net_return_pct, 2),
                "success_rate_pct_fmt": format!("{}%", format_es_number(sim.success_rate_pct, 1)),
                "wilson_low_fmt": format_es_number(sim.wilson_low_pct, 1),
                "wilson_high_fmt": format_es_number(sim.wilson_high_pct, 1),
                "expected_return_pct": annual_return_pct,
                "annual_expense": annual_expense,
                "monthly_contribution": monthly_contribution,
                "inflation_pct": inflation_pct,
                "fee_pct": fee_pct,
                "volatility_pct": annual_volatility_pct,
                "horizon_years": horizon_years,
                "seed": seed,
            }),
        },
    )
}
