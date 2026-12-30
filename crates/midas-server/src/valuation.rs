use std::collections::BTreeMap;

use rusqlite::Connection;

/// Aggregated portfolio totals for a user, all converted to EUR using the provided FX map.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NetWorthTotals {
    pub asset_count: i64,
    pub total_eur: f64,
    pub invested_value_eur: f64,
    pub invested_cost_eur: f64,
    pub cash_eur: f64,
    pub liabilities_eur: f64,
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

/// Compute a user's net worth and invested cost basis in EUR using the exact same rules as
/// the dashboard:
/// - Quantities and cost basis derive from confirmed `operations` (buy/sell average cost),
///   falling back to `assets.quantity` only when an asset has no confirmed operations.
/// - `manual_value` overrides `quantity * current_price` when present.
/// - `pasivo_deuda` is always negative.
/// - Non-EUR amounts are converted to EUR via `crate::fx::to_eur`.
pub fn compute_user_net_worth(
    conn: &Connection,
    uid: i64,
    fx_rates: &BTreeMap<String, f64>,
) -> NetWorthTotals {
    let mut op_qty: BTreeMap<i64, f64> = BTreeMap::new();
    let mut op_cost: BTreeMap<i64, f64> = BTreeMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT o.asset_id, LOWER(o.type), o.quantity, o.unit_price, COALESCE(o.fee, 0)
         FROM operations o
         JOIN assets a ON a.id = o.asset_id
         WHERE a.usuario_id = ?1 AND a.deleted_at IS NULL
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
                    *op_qty.entry(aid).or_insert(0.0) += qty;
                    *op_cost.entry(aid).or_insert(0.0) += qty * price + fee;
                }
                "venta" | "sell" => {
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

    let mut totals = NetWorthTotals::default();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT id, COALESCE(asset_subtype, 'accion'), quantity, current_price, manual_value, currency
         FROM assets
         WHERE usuario_id = ?1 AND deleted_at IS NULL",
    ) && let Ok(rows) = stmt.query_map([uid], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<f64>>(2)?,
            r.get::<_, Option<f64>>(3)?,
            r.get::<_, Option<f64>>(4)?,
            r.get::<_, String>(5)?,
        ))
    }) {
        for (id, subtype, db_qty, cur_price, manual_val, currency) in rows.flatten() {
            totals.asset_count += 1;
            let qty = op_qty.get(&id).copied().or(db_qty).unwrap_or(0.0);
            let cp = cur_price.unwrap_or(0.0);
            let raw_val = manual_val.unwrap_or(qty * cp);
            let mut val_eur = crate::fx::to_eur(raw_val, &currency, fx_rates);
            if subtype == "pasivo_deuda" && val_eur > 0.0 {
                val_eur = -val_eur;
            }
            totals.total_eur += val_eur;

            if subtype == "pasivo_deuda" || val_eur < 0.0 {
                totals.liabilities_eur += val_eur.abs();
            } else if is_cash_subtype(&subtype) {
                totals.cash_eur += val_eur;
            } else if is_invested_subtype(&subtype) {
                totals.invested_value_eur += val_eur;
                let cost_native = op_cost.get(&id).copied().unwrap_or(raw_val);
                let cost_eur = crate::fx::to_eur(cost_native, &currency, fx_rates);
                totals.invested_cost_eur += cost_eur;
            }
        }
    }

    totals
}
