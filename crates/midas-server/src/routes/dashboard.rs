use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form, Json};
use chrono::{NaiveDate, Utc};
use midas_core::backup::create_online_backup;
use midas_core::performance::compute_cagr;
use minijinja::context;
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::AppState;
use crate::templates::{
    format_es_number, format_eur, load_user_context, month_label_es, render_page, subtype_label,
};

#[derive(Debug, Default, Deserialize)]
pub struct DashboardQuery {
    pub rango: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ManualSnapshotForm {
    pub date: String,
    pub total_value: f64,
    #[serde(default)]
    pub manual_value: Option<f64>,
}

fn is_invested_subtype(st: &str) -> bool {
    matches!(
        st,
        "accion" | "etf" | "fondo" | "cripto" | "renta_fija" | "plan_pensiones"
    )
}

fn is_cash_subtype(st: &str) -> bool {
    matches!(st, "cuenta_bancaria" | "cuenta_remunerada")
}

/// `GET /` — Main dashboard.
pub async fn dashboard_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Query(query): Query<DashboardQuery>,
) -> Response {
    let range = match query
        .rango
        .as_deref()
        .unwrap_or("MAX")
        .trim()
        .to_ascii_uppercase()
        .as_str()
    {
        "1D" => "1D",
        "1W" => "1W",
        "1M" => "1M",
        "6M" => "6M",
        "1Y" => "1Y",
        _ => "MAX",
    };
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let fx_rates = crate::fx::ensure_fx_rates(&state).await;
    let data = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);

        // Compute per-asset net quantity and cost basis from confirmed buy/sell ops.
        let mut op_qty: BTreeMap<i64, f64> = BTreeMap::new();
        let mut op_cost: BTreeMap<i64, f64> = BTreeMap::new();
        let mut op_flows: Vec<(String, f64)> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT o.asset_id, LOWER(o.type), o.date, o.quantity, o.unit_price, COALESCE(o.fee, 0)
             FROM operations o
             JOIN assets a ON a.id = o.asset_id
             WHERE a.usuario_id = ?1 AND a.deleted_at IS NULL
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
            for (aid, otype, date, qty, price, fee) in rows.flatten() {
                match otype.as_str() {
                    "compra" | "buy" => {
                        *op_qty.entry(aid).or_insert(0.0) += qty;
                        *op_cost.entry(aid).or_insert(0.0) += qty * price + fee;
                        op_flows.push((date, qty * price + fee));
                    }
                    "venta" | "sell" => {
                        let prev_q = *op_qty.get(&aid).unwrap_or(&0.0);
                        let prev_c = *op_cost.get(&aid).unwrap_or(&0.0);
                        let avg = if prev_q > 0.0 { prev_c / prev_q } else { 0.0 };
                        let new_q = (prev_q - qty).max(0.0);
                        op_qty.insert(aid, new_q);
                        op_cost.insert(aid, (prev_c - avg * qty).max(0.0));
                        op_flows.push((date, -(qty * price - fee)));
                    }
                    _ => {}
                }
            }
        }

        let mut asset_count: i64 = 0;
        let mut net_worth_now: f64 = 0.0;
        let mut invested_now: f64 = 0.0;
        let mut invested_cost: f64 = 0.0;
        let mut cash_now: f64 = 0.0;
        let mut liabilities_now: f64 = 0.0;
        let mut day_change: f64 = 0.0;
        let mut day_base: f64 = 0.0;
        let mut breakdown_map: BTreeMap<String, f64> = BTreeMap::new();
        let mut heatmap_points: Vec<serde_json::Value> = Vec::new();

        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, ticker, COALESCE(asset_subtype, 'accion'), quantity, current_price, previous_close, manual_value, currency
             FROM assets
             WHERE usuario_id = ?1 AND deleted_at IS NULL
             ORDER BY name ASC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<f64>>(4)?,
                r.get::<_, Option<f64>>(5)?,
                r.get::<_, Option<f64>>(6)?,
                r.get::<_, Option<f64>>(7)?,
                r.get::<_, String>(8)?,
            ))
        }) {
            for (id, name, ticker, subtype, db_qty, cur_price, prev_close, manual_val, currency) in
                rows.flatten()
            {
                asset_count += 1;
                let qty = op_qty.get(&id).copied().or(db_qty).unwrap_or(0.0);
                let cp = cur_price.unwrap_or(0.0);
                let mut val =
                    crate::fx::to_eur(manual_val.unwrap_or(qty * cp), &currency, &fx_rates);
                if subtype == "pasivo_deuda" && val > 0.0 {
                    val = -val;
                }
                net_worth_now += val;

                if subtype == "pasivo_deuda" || val < 0.0 {
                    liabilities_now += val.abs();
                } else if is_cash_subtype(&subtype) {
                    cash_now += val;
                } else if is_invested_subtype(&subtype) {
                    invested_now += val;
                    let cost = op_cost
                        .get(&id)
                        .copied()
                        .map(|c| crate::fx::to_eur(c, &currency, &fx_rates))
                        .unwrap_or(val);
                    invested_cost += cost;

                    let pc = prev_close.unwrap_or(cp);
                    let var_pct = if pc > 0.0 {
                        ((cp - pc) / pc) * 100.0
                    } else {
                        0.0
                    };
                    if pc > 0.0 && cp > 0.0 && qty > 0.0 {
                        day_change += crate::fx::to_eur(qty * (cp - pc), &currency, &fx_rates);
                        day_base += crate::fx::to_eur(qty * pc, &currency, &fx_rates);
                    }
                    if val > 0.0 {
                        heatmap_points.push(json!({
                            "id": id,
                            "nombre": name,
                            "ticker": ticker.unwrap_or_else(|| name.chars().take(6).collect()),
                            "valor": (val * 100.0).round() / 100.0,
                            "variacion": (var_pct * 100.0).round() / 100.0,
                        }));
                    }
                }

                if val > 0.0 {
                    let cls = subtype_label(&subtype).to_string();
                    *breakdown_map.entry(cls).or_insert(0.0) += val;
                }
            }
        }

        let day_change_pct = if day_base > 0.0 {
            (day_change / day_base) * 100.0
        } else {
            0.0
        };
        let unrealized = invested_now - invested_cost;
        let pnl_pct = if invested_cost > 0.0 {
            (unrealized / invested_cost) * 100.0
        } else {
            0.0
        };

        // Snapshots (ordered DESC for table, ASC for charts).
        let snapshot_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM net_worth_snapshots WHERE usuario_id = ?1",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let mut snaps_desc = Vec::new();
        let mut snaps_asc: Vec<(String, f64)> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, date, total_value, source FROM net_worth_snapshots
             WHERE usuario_id = ?1 ORDER BY date DESC LIMIT 30",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, String>(3)?,
            ))
        }) {
            for (id, date, val, source) in rows.flatten() {
                snaps_asc.push((date.clone(), val));
                snaps_desc.push(json!({
                    "id": id,
                    "date": date,
                    "total_value": val,
                    "total_value_fmt": format_eur(val),
                    "source": source,
                }));
            }
        }
        snaps_asc.reverse();

        let sparkline_points: Vec<serde_json::Value> = snaps_asc
            .iter()
            .map(|(d, v)| json!({ "fecha": d, "total": (*v * 100.0).round() / 100.0 }))
            .collect();

        let net_cash_minus_debt = cash_now - liabilities_now;
        let evolution_points: Vec<serde_json::Value> = snaps_asc
            .iter()
            .map(|(d, v)| {
                let aportado: f64 = op_flows
                    .iter()
                    .filter(|(fd, _)| fd.as_str() <= d.as_str())
                    .map(|(_, amt)| *amt)
                    .sum();
                let inv_est = if net_worth_now.abs() > 0.01 {
                    (*v - net_cash_minus_debt).max(0.0)
                } else {
                    *v
                };
                json!({
                    "fecha": d,
                    "total": (*v * 100.0).round() / 100.0,
                    "invertido": (inv_est * 100.0).round() / 100.0,
                    "aportado": (aportado.max(0.0) * 100.0).round() / 100.0,
                })
            })
            .collect();

        let cagr = if snaps_asc.len() >= 2 {
            let (d0, v0) = &snaps_asc[0];
            let (d1, v1) = &snaps_asc[snaps_asc.len() - 1];
            match (
                NaiveDate::parse_from_str(d0, "%Y-%m-%d"),
                NaiveDate::parse_from_str(d1, "%Y-%m-%d"),
            ) {
                (Ok(a), Ok(b)) => {
                    let years = (b - a).num_days() as f64 / 365.25;
                    compute_cagr(*v0, *v1, years)
                        .map(|r| r * 100.0)
                        .unwrap_or(0.0)
                }
                _ => 0.0,
            }
        } else {
            0.0
        };

        // Determine target month for monthly KPIs (current UTC month if data exists, else latest tx month).
        let current_ym = Utc::now().format("%Y-%m").to_string();
        let has_current_tx: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM transactions WHERE usuario_id = ?1 AND deleted_at IS NULL AND substr(date,1,7) = ?2",
                params![uid, current_ym],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let target_ym = if has_current_tx > 0 {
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

        let mut ingresos_mes = 0.0;
        let mut gastos_mes = 0.0;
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

        // Last 6 months income vs expense.
        let mut monthly_map: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT substr(date,1,7) AS ym, LOWER(type), COALESCE(SUM(CAST(amount AS REAL)), 0)
             FROM transactions
             WHERE usuario_id = ?1 AND deleted_at IS NULL
             GROUP BY ym, LOWER(type)
             ORDER BY ym DESC
             LIMIT 24",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
            ))
        }) {
            for (ym, ty, amt) in rows.flatten() {
                let entry = monthly_map.entry(ym).or_insert((0.0, 0.0));
                match ty.as_str() {
                    "income" | "ingreso" => entry.0 += amt.abs(),
                    "expense" | "gasto" => entry.1 += amt.abs(),
                    _ => {}
                }
            }
        }
        let mut ym_keys: Vec<String> = monthly_map.keys().cloned().collect();
        if ym_keys.len() > 6 {
            ym_keys = ym_keys.split_off(ym_keys.len() - 6);
        }
        let ie_labels: Vec<String> = ym_keys.iter().map(|ym| month_label_es(ym)).collect();
        let ie_ingresos: Vec<f64> = ym_keys
            .iter()
            .map(|ym| (monthly_map[ym].0 * 100.0).round() / 100.0)
            .collect();
        let ie_gastos: Vec<f64> = ym_keys
            .iter()
            .map(|ym| (monthly_map[ym].1 * 100.0).round() / 100.0)
            .collect();

        // Budgets for target_ym.
        let mut budgets = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT c.id, c.name, c.budget_limit, COALESCE(c.color, '#6366f1'),
                    COALESCE((
                        SELECT SUM(CAST(t.amount AS REAL))
                        FROM transactions t
                        WHERE t.usuario_id = c.usuario_id
                          AND t.category_id = c.id
                          AND t.deleted_at IS NULL
                          AND LOWER(t.type) IN ('expense', 'gasto')
                          AND substr(t.date,1,7) = ?2
                    ), 0) AS spent
             FROM categories c
             WHERE c.usuario_id = ?1 AND COALESCE(c.budget_limit, 0) > 0
             ORDER BY c.name ASC",
        ) && let Ok(rows) = stmt.query_map(params![uid, target_ym], |r| {
            let id: i64 = r.get(0)?;
            let name: String = r.get(1)?;
            let limit: f64 = r.get(2)?;
            let color: String = r.get(3)?;
            let spent: f64 = r.get::<_, f64>(4)?.abs();
            let pct = if limit > 0.0 {
                (spent / limit) * 100.0
            } else {
                0.0
            };
            Ok(json!({
                "id": id,
                "name": name,
                "color": color,
                "limit": limit,
                "limit_fmt": format_eur(limit),
                "spent": spent,
                "spent_fmt": format_eur(spent),
                "pct": (pct * 10.0).round() / 10.0,
                "bar_pct": pct.clamp(0.0, 100.0).round(),
                "over_budget": spent > limit,
            }))
        }) {
            for b in rows.flatten() {
                budgets.push(b);
            }
        }

        let breakdown_labels: Vec<String> = breakdown_map.keys().cloned().collect();
        let breakdown_values: Vec<f64> = breakdown_map
            .values()
            .map(|v| (*v * 100.0).round() / 100.0)
            .collect();

        (
            user,
            asset_count,
            net_worth_now,
            day_change,
            day_change_pct,
            invested_now,
            invested_cost,
            unrealized,
            pnl_pct,
            cagr,
            cash_now,
            liabilities_now,
            ingresos_mes,
            gastos_mes,
            balance_mes,
            savings_rate,
            target_ym,
            snapshot_count,
            snaps_desc,
            sparkline_points,
            evolution_points,
            heatmap_points,
            breakdown_labels,
            breakdown_values,
            ie_labels,
            ie_ingresos,
            ie_gastos,
            budgets,
        )
    };

    let (
        user,
        asset_count,
        net_worth_now,
        day_change,
        day_change_pct,
        invested_now,
        invested_cost,
        unrealized,
        pnl_pct,
        cagr,
        cash_now,
        liabilities_now,
        ingresos_mes,
        gastos_mes,
        balance_mes,
        savings_rate,
        target_ym,
        snapshot_count,
        recent_snapshots,
        sparkline_points,
        evolution_points,
        heatmap_points,
        breakdown_labels,
        breakdown_values,
        ie_labels,
        ie_ingresos,
        ie_gastos,
        budgets,
    ) = data;

    let evolution_points: Vec<serde_json::Value> = {
        let cutoff_days: Option<i64> = match range {
            "1D" => Some(2),
            "1W" => Some(7),
            "1M" => Some(31),
            "6M" => Some(183),
            "1Y" => Some(365),
            _ => None,
        };
        if let Some(days) = cutoff_days {
            let last_date = evolution_points
                .last()
                .and_then(|p| p.get("fecha").and_then(|v| v.as_str()))
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            if let Some(end) = last_date {
                let cutoff = end - chrono::Duration::days(days);
                let filtered: Vec<serde_json::Value> = evolution_points
                    .iter()
                    .filter(|p| {
                        p.get("fecha")
                            .and_then(|v| v.as_str())
                            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                            .is_some_and(|d| d >= cutoff)
                    })
                    .cloned()
                    .collect();
                if filtered.len() < 2 && evolution_points.len() >= 2 {
                    evolution_points[evolution_points.len() - 2..].to_vec()
                } else {
                    filtered
                }
            } else {
                evolution_points
            }
        } else {
            evolution_points
        }
    };

    let sparkline_json = serde_json::to_string(&sparkline_points).unwrap_or_else(|_| "[]".into());
    let evolution_json = serde_json::to_string(&evolution_points).unwrap_or_else(|_| "[]".into());
    let heatmap_json = serde_json::to_string(&heatmap_points).unwrap_or_else(|_| "[]".into());
    let breakdown_json = serde_json::to_string(&json!({
        "labels": breakdown_labels,
        "values": breakdown_values,
    }))
    .unwrap_or_else(|_| r#"{"labels":[],"values":[]}"#.into());
    let income_expense_json = serde_json::to_string(&json!({
        "labels": ie_labels,
        "ingresos": ie_ingresos,
        "gastos": ie_gastos,
    }))
    .unwrap_or_else(|_| r#"{"labels":[],"ingresos":[],"gastos":[]}"#.into());

    let sparkline_chart = json!({
        "type": "line",
        "data": {
            "labels": sparkline_points
                .iter()
                .filter_map(|p| p.get("fecha").and_then(|v| v.as_str()))
                .collect::<Vec<_>>(),
            "datasets": [{
                "label": "Patrimonio",
                "data": sparkline_points
                    .iter()
                    .filter_map(|p| p.get("total").and_then(|v| v.as_f64()))
                    .collect::<Vec<_>>(),
            }],
        },
    });
    let evolution_chart = json!({
        "type": "line",
        "data": {
            "labels": evolution_points
                .iter()
                .filter_map(|p| p.get("fecha").and_then(|v| v.as_str()))
                .collect::<Vec<_>>(),
            "datasets": [
                {
                    "label": "Patrimonio",
                    "data": evolution_points
                        .iter()
                        .filter_map(|p| p.get("total").and_then(|v| v.as_f64()))
                        .collect::<Vec<_>>(),
                    "fill": true,
                },
                {
                    "label": "Invertido",
                    "data": evolution_points
                        .iter()
                        .filter_map(|p| p.get("invertido").and_then(|v| v.as_f64()))
                        .collect::<Vec<_>>(),
                    "borderDash": [5, 4],
                },
            ],
        },
    });
    let breakdown_chart = json!({
        "type": "doughnut",
        "data": {
            "labels": breakdown_labels,
            "datasets": [{
                "data": breakdown_values,
            }],
        },
    });
    let cashflow_chart = json!({
        "type": "bar",
        "data": {
            "labels": ie_labels,
            "datasets": [
                {
                    "label": "Ingresos",
                    "data": ie_ingresos,
                },
                {
                    "label": "Gastos",
                    "data": ie_gastos,
                },
            ],
        },
    });
    let total_hm_val: f64 = heatmap_points
        .iter()
        .filter_map(|p| p.get("valor").and_then(|v| v.as_f64()))
        .map(|v| v.abs())
        .sum();
    let heatmap_items: Vec<serde_json::Value> = heatmap_points
        .iter()
        .map(|p| {
            let id = p.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let name = p.get("nombre").and_then(|v| v.as_str()).unwrap_or("—");
            let label = p
                .get("ticker")
                .or_else(|| p.get("nombre"))
                .and_then(|v| v.as_str())
                .unwrap_or("—");
            let value = p.get("valor").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let weight_pct = if total_hm_val > 0.0 {
                (value.abs() / total_hm_val * 1000.0).round() / 10.0
            } else {
                0.0
            };
            let change = p.get("variacion").and_then(|v| v.as_f64()).unwrap_or(0.0);
            json!({
                "id": id,
                "name": name,
                "label": label,
                "value": value,
                "value_fmt": format_eur(value),
                "weight_pct": weight_pct,
                "change": change,
                "href": format!("/activos/{id}"),
            })
        })
        .collect();
    let budgets_summary: Vec<serde_json::Value> = budgets
        .iter()
        .map(|b| {
            json!({
                "category": b.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                "spent_fmt": b.get("spent_fmt").and_then(|v| v.as_str()).unwrap_or("0,00 €"),
                "limit_fmt": b.get("limit_fmt").and_then(|v| v.as_str()).unwrap_or("0,00 €"),
                "pct": b.get("pct").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "bar_pct": b.get("bar_pct").and_then(|v| v.as_f64()).unwrap_or(0.0),
            })
        })
        .collect();

    let invested = json!({
        "value": (invested_now * 100.0).round() / 100.0,
        "value_fmt": format_eur(invested_now),
        "cost_basis": (invested_cost * 100.0).round() / 100.0,
        "cost_basis_fmt": format_eur(invested_cost),
        "unrealized": (unrealized * 100.0).round() / 100.0,
        "unrealized_fmt": format_eur(unrealized),
        "pnl_pct": (pnl_pct * 100.0).round() / 100.0,
        "pnl_pct_fmt": format!("{}{}%", if pnl_pct >= 0.0 { "+" } else { "" }, format_es_number(pnl_pct, 2)),
        "fx_effect_pct": 0.0,
        "cagr": (cagr * 100.0).round() / 100.0,
        "cagr_fmt": format!("{}{}%", if cagr >= 0.0 { "+" } else { "" }, format_es_number(cagr, 2)),
    });

    render_page(
        &state,
        "dashboard.html",
        "/",
        user.as_ref(),
        &csrf,
        context! {
            range => range,
            asset_count => asset_count,
            total_value => net_worth_now,
            net_worth_now => net_worth_now,
            day_change => day_change,
            day_change_pct => day_change_pct,
            invested => invested,
            ingresos_mes => ingresos_mes,
            gastos_mes => gastos_mes,
            balance_mes => balance_mes,
            savings_rate => savings_rate,
            mes_label => month_label_es(&target_ym),
            snapshot_count => snapshot_count,
            snapshots => recent_snapshots,
            sparkline_json => sparkline_json,
            evolution_json => evolution_json,
            heatmap_json => heatmap_json,
            breakdown_json => breakdown_json,
            income_expense_json => income_expense_json,
            sparkline_chart => sparkline_chart,
            evolution_chart => evolution_chart,
            breakdown_chart => breakdown_chart,
            cashflow_chart => cashflow_chart,
            heatmap_items => heatmap_items,
            budgets => budgets,
            budgets_summary => budgets_summary,
            kpis => json!({
                "net_worth_fmt": format_eur(net_worth_now),
                "invested_fmt": format_eur(invested_now),
                "cashflow_fmt": format_eur(balance_mes),
                "liabilities_fmt": format_eur(liabilities_now),
                "cash_fmt": format_eur(cash_now),
                "pnl_fmt": format_eur(unrealized),
                "pnl_pct_fmt": format!("{}{}%", if pnl_pct >= 0.0 { "+" } else { "" }, format_es_number(pnl_pct, 1)),
                "day_change_fmt": format_eur(day_change),
                "day_change_pct_fmt": format!("{}{}%", if day_change_pct >= 0.0 { "+" } else { "" }, format_es_number(day_change_pct, 2)),
                "savings_rate_fmt": format!("{}%", format_es_number(savings_rate, 0)),
                "net_worth_positive": net_worth_now >= 0.0,
                "pnl_positive": unrealized >= 0.0,
                "day_positive": day_change >= 0.0,
                "cashflow_positive": balance_mes >= 0.0,
            }),
        },
    )
}

/// `GET /fx` — Return cached FX rates.
pub async fn fx_get(State(state): State<AppState>) -> Response {
    let rates = state
        .fx_cache
        .lock()
        .ok()
        .and_then(|c| c.clone())
        .map(|entry| {
            let map: serde_json::Map<String, serde_json::Value> = entry
                .rates
                .into_iter()
                .map(|(k, v)| (k, json!(v.to_string())))
                .collect();
            json!({ "base": state.config.base_currency, "rates": map })
        })
        .unwrap_or_else(|| json!({ "base": state.config.base_currency, "rates": {} }));
    Json(rates).into_response()
}

/// `GET /patrimonio/backup` — Download a consistent online SQLite backup.
pub async fn backup_download(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let tmp_name = format!("midas-backup-{}.db", Utc::now().format("%Y%m%d-%H%M%S"));
    let tmp_path = state.config.backups_dir.join(&tmp_name);
    let ok = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        create_online_backup(&conn, &tmp_path).is_ok()
    };
    if !ok {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Backup failed").into_response();
    }
    let bytes = match std::fs::read(&tmp_path) {
        Ok(b) => b,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Read backup failed").into_response(),
    };
    let _ = std::fs::remove_file(&tmp_path);

    let mut resp = (StatusCode::OK, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(hv) = HeaderValue::from_str(&format!("attachment; filename=\"{tmp_name}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, hv);
    }
    resp
}

/// `POST /patrimonio/snapshot-manual` — Save a manual net worth snapshot (never overwritten by auto).
pub async fn snapshot_manual_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<ManualSnapshotForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let _ = conn.execute(
            "INSERT INTO net_worth_snapshots (usuario_id, date, total_value, manual_value, source)
             VALUES (?1, ?2, ?3, ?4, 'manual')
             ON CONFLICT(usuario_id, date, source) DO UPDATE SET
               total_value = excluded.total_value,
               manual_value = excluded.manual_value",
            params![uid, form.date.trim(), form.total_value, form.manual_value],
        );
    }
    state.invalidate_evolution_cache();
    Redirect::to("/").into_response()
}

/// `POST /patrimonio/snapshot-manual/{id}/eliminar`
pub async fn snapshot_manual_delete(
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
            "DELETE FROM net_worth_snapshots WHERE id = ?1 AND usuario_id = ?2 AND source = 'manual'",
            params![id, uid],
        );
    }
    state.invalidate_evolution_cache();
    Redirect::to("/").into_response()
}

/// `POST /api/refresh-prices` — Trigger price refresh (background safe).
pub async fn refresh_prices_post(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return (StatusCode::UNAUTHORIZED, Json(json!({ "ok": false }))).into_response(),
    };
    state.invalidate_evolution_cache();
    Json(json!({ "ok": true, "queued": true })).into_response()
}
