use std::collections::VecDeque;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::round_dp;
use crate::models::{Operation, OperationType};
use crate::{MidasError, Result};

/// Cost-basis accounting method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostBasisMethod {
    AverageCost,
    Fifo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lot {
    pub buy_date: NaiveDate,
    pub quantity: Decimal,
    /// Cost per unit in asset currency (excluding fees, or amortized fee).
    pub unit_cost: Decimal,
    /// Unamortized buy fee remaining on this lot (asset currency).
    pub remaining_fee: Decimal,
    /// Historical FX rate to base currency on buy date (None if missing — never invented).
    pub fx_rate_to_base: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RealizedLotEvent {
    pub asset_id: i64,
    pub buy_date: NaiveDate,
    pub sell_date: NaiveDate,
    pub quantity: Decimal,
    pub buy_unit_cost: Decimal,
    pub sell_unit_price: Decimal,
    pub buy_fee_alloc: Decimal,
    pub sell_fee_alloc: Decimal,
    /// Realized P&L in asset currency (price + fees).
    pub realized_pnl_asset_ccy: Decimal,
    /// Price P&L converted to base currency when both FX rates are known.
    pub realized_pnl_base: Option<Decimal>,
    /// Price effect in base currency (using buy FX rate or sell FX rate).
    pub price_effect_base: Option<Decimal>,
    /// FX effect in base currency (`proceeds_base - (cost_asset * sell_fx)` vs buy_fx).
    pub fx_effect_base: Option<Decimal>,
    pub buy_fx_to_base: Option<Decimal>,
    pub sell_fx_to_base: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PositionSummary {
    pub asset_id: i64,
    pub method: CostBasisMethod,
    pub quantity: Decimal,
    pub cost_basis_asset_ccy: Decimal,
    pub avg_cost_asset_ccy: Decimal,
    pub total_dividends: Decimal,
    pub total_interest: Decimal,
    pub total_staking: Decimal,
    pub total_withholding_tax: Decimal,
    pub total_fees: Decimal,
    pub realized_pnl_asset_ccy: Decimal,
    /// Price-only unrealized P&L in asset currency (requires `current_price`).
    pub unrealized_price_pnl_asset_ccy: Option<Decimal>,
    /// Separated price vs FX unrealized breakdown in base currency (only if all FX known).
    pub unrealized_price_effect_base: Option<Decimal>,
    pub unrealized_fx_effect_base: Option<Decimal>,
    pub market_value_asset_ccy: Option<Decimal>,
    pub market_value_base: Option<Decimal>,
    pub missing_fx: bool,
    pub open_lots: Vec<Lot>,
    pub realized_events: Vec<RealizedLotEvent>,
}

/// Compute position summary for a single asset from its confirmed operations.
///
/// Never invents `FX = 1.0`: if any required FX rate is missing, the base-currency
/// breakdown is returned as `None` and `missing_fx` is set to `true`.
pub fn compute_position(
    asset_id: i64,
    operations: &[Operation],
    method: CostBasisMethod,
    current_price: Option<Decimal>,
    current_fx_to_base: Option<Decimal>,
    is_base_currency: bool,
) -> Result<PositionSummary> {
    let mut ops: Vec<&Operation> = operations
        .iter()
        .filter(|o| {
            o.asset_id == asset_id
                && !matches!(
                    o.status.trim().to_ascii_lowercase().as_str(),
                    "cancelled" | "draft" | "pendiente" | "pending"
                )
        })
        .collect();
    ops.sort_by_key(|o| (o.date, o.id));

    let mut lots: VecDeque<Lot> = VecDeque::new();
    let mut avg_qty = Decimal::ZERO;
    let mut avg_cost_total = Decimal::ZERO;
    let mut avg_fx_weighted_sum = Decimal::ZERO;
    let mut avg_fx_missing = false;

    let mut total_dividends = Decimal::ZERO;
    let mut total_interest = Decimal::ZERO;
    let mut total_staking = Decimal::ZERO;
    let mut total_withholding_tax = Decimal::ZERO;
    let mut total_fees = Decimal::ZERO;
    let mut realized_pnl_asset_ccy = Decimal::ZERO;
    let mut realized_events = Vec::new();
    let mut missing_fx = false;

    for op in ops {
        let op_fx = if is_base_currency {
            Some(Decimal::ONE)
        } else {
            op.fx_rate_to_base
        };

        match op.op_type {
            OperationType::Compra => {
                if op.quantity <= Decimal::ZERO {
                    return Err(MidasError::Validation(format!(
                        "buy operation {} has non-positive quantity",
                        op.id
                    )));
                }
                if op_fx.is_none() {
                    missing_fx = true;
                    avg_fx_missing = true;
                }
                total_fees += op.fee;
                lots.push_back(Lot {
                    buy_date: op.date,
                    quantity: op.quantity,
                    unit_cost: op.unit_price,
                    remaining_fee: op.fee,
                    fx_rate_to_base: op_fx,
                });
                let purchase_total = op.quantity * op.unit_price + op.fee;
                avg_qty += op.quantity;
                avg_cost_total += purchase_total;
                if let Some(fx) = op_fx {
                    avg_fx_weighted_sum += purchase_total * fx;
                }
            }
            OperationType::Venta => {
                if op.quantity <= Decimal::ZERO {
                    return Err(MidasError::Validation(format!(
                        "sell operation {} has non-positive quantity",
                        op.id
                    )));
                }
                total_fees += op.fee;
                if op_fx.is_none() {
                    missing_fx = true;
                }

                match method {
                    CostBasisMethod::Fifo => {
                        let mut to_sell = op.quantity;
                        while to_sell > Decimal::ZERO {
                            let Some(front) = lots.front_mut() else {
                                break;
                            };
                            let take = front.quantity.min(to_sell);
                            let buy_fee_alloc = if front.quantity > Decimal::ZERO {
                                front.remaining_fee * (take / front.quantity)
                            } else {
                                Decimal::ZERO
                            };
                            let sell_fee_alloc = op.fee * (take / op.quantity);
                            let cost_asset = take * front.unit_cost + buy_fee_alloc;
                            let proceeds_asset = take * op.unit_price - sell_fee_alloc;
                            let pnl_asset = proceeds_asset - cost_asset;
                            realized_pnl_asset_ccy += pnl_asset;

                            let (pnl_base, price_eff, fx_eff) = match (front.fx_rate_to_base, op_fx)
                            {
                                (Some(bfx), Some(sfx)) => {
                                    let cost_base = cost_asset * bfx;
                                    let proceeds_base = proceeds_asset * sfx;
                                    let total_base = proceeds_base - cost_base;
                                    let price_e = pnl_asset * sfx;
                                    let fx_e = total_base - price_e;
                                    (Some(total_base), Some(price_e), Some(fx_e))
                                }
                                _ => {
                                    missing_fx = true;
                                    (None, None, None)
                                }
                            };

                            realized_events.push(RealizedLotEvent {
                                asset_id,
                                buy_date: front.buy_date,
                                sell_date: op.date,
                                quantity: take,
                                buy_unit_cost: front.unit_cost,
                                sell_unit_price: op.unit_price,
                                buy_fee_alloc,
                                sell_fee_alloc,
                                realized_pnl_asset_ccy: pnl_asset,
                                realized_pnl_base: pnl_base,
                                price_effect_base: price_eff,
                                fx_effect_base: fx_eff,
                                buy_fx_to_base: front.fx_rate_to_base,
                                sell_fx_to_base: op_fx,
                            });

                            front.quantity -= take;
                            front.remaining_fee -= buy_fee_alloc;
                            to_sell -= take;
                            if front.quantity <= Decimal::ZERO {
                                lots.pop_front();
                            }
                        }
                    }
                    CostBasisMethod::AverageCost => {
                        let take = op.quantity.min(avg_qty);
                        let avg_unit = if avg_qty > Decimal::ZERO {
                            avg_cost_total / avg_qty
                        } else {
                            Decimal::ZERO
                        };
                        let avg_fx = if !avg_fx_missing && avg_cost_total > Decimal::ZERO {
                            Some(avg_fx_weighted_sum / avg_cost_total)
                        } else {
                            None
                        };
                        let cost_asset = take * avg_unit;
                        let proceeds_asset = take * op.unit_price - op.fee;
                        let pnl_asset = proceeds_asset - cost_asset;
                        realized_pnl_asset_ccy += pnl_asset;

                        let (pnl_base, price_eff, fx_eff) = match (avg_fx, op_fx) {
                            (Some(bfx), Some(sfx)) => {
                                let cost_base = cost_asset * bfx;
                                let proceeds_base = proceeds_asset * sfx;
                                let total_base = proceeds_base - cost_base;
                                let price_e = pnl_asset * sfx;
                                let fx_e = total_base - price_e;
                                (Some(total_base), Some(price_e), Some(fx_e))
                            }
                            _ => {
                                missing_fx = true;
                                (None, None, None)
                            }
                        };

                        realized_events.push(RealizedLotEvent {
                            asset_id,
                            buy_date: op.date,
                            sell_date: op.date,
                            quantity: take,
                            buy_unit_cost: avg_unit,
                            sell_unit_price: op.unit_price,
                            buy_fee_alloc: Decimal::ZERO,
                            sell_fee_alloc: op.fee,
                            realized_pnl_asset_ccy: pnl_asset,
                            realized_pnl_base: pnl_base,
                            price_effect_base: price_eff,
                            fx_effect_base: fx_eff,
                            buy_fx_to_base: avg_fx,
                            sell_fx_to_base: op_fx,
                        });

                        let proportion_left = if avg_qty > Decimal::ZERO {
                            (avg_qty - take) / avg_qty
                        } else {
                            Decimal::ZERO
                        };
                        avg_qty -= take;
                        avg_cost_total *= proportion_left;
                        avg_fx_weighted_sum *= proportion_left;
                    }
                }
            }
            OperationType::Dividendo => {
                let gross = if op.quantity > Decimal::ZERO {
                    op.quantity * op.unit_price
                } else {
                    op.unit_price
                };
                total_dividends += gross;
                total_withholding_tax += op.withholding_tax;
                total_fees += op.fee;
            }
            OperationType::Interes => {
                let gross = if op.quantity > Decimal::ZERO {
                    op.quantity * op.unit_price
                } else {
                    op.unit_price
                };
                total_interest += gross;
                total_withholding_tax += op.withholding_tax;
                total_fees += op.fee;
            }
            OperationType::Staking => {
                let reward_qty = op.quantity;
                total_staking += reward_qty * op.unit_price;
                total_withholding_tax += op.withholding_tax;
                total_fees += op.fee;
                if reward_qty > Decimal::ZERO {
                    lots.push_back(Lot {
                        buy_date: op.date,
                        quantity: reward_qty,
                        unit_cost: op.unit_price,
                        remaining_fee: Decimal::ZERO,
                        fx_rate_to_base: op_fx,
                    });
                    avg_qty += reward_qty;
                    let added = reward_qty * op.unit_price;
                    avg_cost_total += added;
                    if let Some(fx) = op_fx {
                        avg_fx_weighted_sum += added * fx;
                    } else {
                        avg_fx_missing = true;
                    }
                }
            }
            OperationType::Split => {
                let ratio = op.split_ratio.unwrap_or(op.quantity);
                if ratio <= Decimal::ZERO {
                    return Err(MidasError::Validation(format!(
                        "split operation {} has non-positive ratio",
                        op.id
                    )));
                }
                for lot in &mut lots {
                    lot.quantity *= ratio;
                    lot.unit_cost /= ratio;
                }
                avg_qty *= ratio;
            }
            OperationType::Traspaso => {
                // Traspasos preserve cost basis and lots (no realized gain/loss in Spain for fondos).
            }
        }
    }

    let (quantity, cost_basis_asset_ccy, cost_basis_base_opt) = match method {
        CostBasisMethod::Fifo => {
            let qty: Decimal = lots.iter().map(|l| l.quantity).sum();
            let cost: Decimal = lots
                .iter()
                .map(|l| l.quantity * l.unit_cost + l.remaining_fee)
                .sum();
            let all_fx_known = lots.iter().all(|l| l.fx_rate_to_base.is_some());
            let cost_base = if all_fx_known {
                Some(
                    lots.iter()
                        .map(|l| {
                            (l.quantity * l.unit_cost + l.remaining_fee)
                                * l.fx_rate_to_base.unwrap()
                        })
                        .sum(),
                )
            } else {
                None
            };
            (qty, cost, cost_base)
        }
        CostBasisMethod::AverageCost => {
            let cost_base = if !avg_fx_missing {
                Some(avg_fx_weighted_sum)
            } else {
                None
            };
            (avg_qty, avg_cost_total, cost_base)
        }
    };

    let avg_cost_asset_ccy = if quantity > Decimal::ZERO {
        round_dp(cost_basis_asset_ccy / quantity, 6)
    } else {
        Decimal::ZERO
    };

    let cur_fx = if is_base_currency {
        Some(Decimal::ONE)
    } else {
        current_fx_to_base
    };
    if !is_base_currency && cur_fx.is_none() && quantity > Decimal::ZERO {
        missing_fx = true;
    }

    let market_value_asset_ccy = current_price.map(|p| quantity * p);
    let market_value_base = match (market_value_asset_ccy, cur_fx) {
        (Some(mv), Some(fx)) => Some(mv * fx),
        _ => None,
    };

    let unrealized_price_pnl_asset_ccy = market_value_asset_ccy.map(|mv| mv - cost_basis_asset_ccy);

    let (unrealized_price_effect_base, unrealized_fx_effect_base) = match (
        unrealized_price_pnl_asset_ccy,
        market_value_base,
        cost_basis_base_opt,
        cur_fx,
    ) {
        (Some(price_pnl_asset), Some(mv_base), Some(cb_base), Some(fx_now)) => {
            let total_pnl_base = mv_base - cb_base;
            let price_effect = price_pnl_asset * fx_now;
            let fx_effect = total_pnl_base - price_effect;
            (Some(price_effect), Some(fx_effect))
        }
        _ => (None, None),
    };

    Ok(PositionSummary {
        asset_id,
        method,
        quantity,
        cost_basis_asset_ccy,
        avg_cost_asset_ccy,
        total_dividends,
        total_interest,
        total_staking,
        total_withholding_tax,
        total_fees,
        realized_pnl_asset_ccy,
        unrealized_price_pnl_asset_ccy,
        unrealized_price_effect_base,
        unrealized_fx_effect_base,
        market_value_asset_ccy,
        market_value_base,
        missing_fx,
        open_lots: lots.into_iter().collect(),
        realized_events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(
        id: i64,
        op_type: OperationType,
        date: &str,
        qty: &str,
        price: &str,
        fee: &str,
        fx: Option<&str>,
    ) -> Operation {
        Operation {
            id,
            asset_id: 1,
            account_id: Some(1),
            op_type,
            date: NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
            quantity: qty.parse().unwrap(),
            unit_price: price.parse().unwrap(),
            fee: fee.parse().unwrap(),
            withholding_tax: Decimal::ZERO,
            fx_rate_to_base: fx.map(|s| s.parse().unwrap()),
            split_ratio: None,
            target_account_id: None,
            notes: None,
            status: "confirmed".to_string(),
            source: "manual".to_string(),
            import_hash: None,
            created_at: String::new(),
        }
    }

    #[test]
    fn fifo_and_avg_cost_with_split_and_fx() {
        let ops = vec![
            op(
                1,
                OperationType::Compra,
                "2026-01-10",
                "10",
                "100",
                "2",
                Some("0.90"),
            ),
            op(2, OperationType::Split, "2026-02-01", "2", "0", "0", None),
            op(
                3,
                OperationType::Venta,
                "2026-03-01",
                "5",
                "60",
                "1",
                Some("0.95"),
            ),
        ];

        let fifo = compute_position(
            1,
            &ops,
            CostBasisMethod::Fifo,
            Some("65".parse().unwrap()),
            Some("0.96".parse().unwrap()),
            false,
        )
        .unwrap();
        assert_eq!(fifo.quantity, "15".parse::<Decimal>().unwrap());
        // After 2:1 split, lot has 20 units @ 50, fee 2. Selling 5 allocs fee 0.5 + sell fee 1.
        // Proceeds = 300 - 1 = 299. Cost = 250 + 0.5 = 250.5. Realized = 48.5
        assert_eq!(
            fifo.realized_pnl_asset_ccy,
            "48.5".parse::<Decimal>().unwrap()
        );
        assert!(!fifo.missing_fx);
        assert!(fifo.unrealized_price_effect_base.is_some());
        assert!(fifo.unrealized_fx_effect_base.is_some());
    }

    #[test]
    fn missing_fx_does_not_invent_one() {
        let ops = vec![op(
            1,
            OperationType::Compra,
            "2026-01-10",
            "1",
            "100",
            "0",
            None,
        )];
        let pos = compute_position(
            1,
            &ops,
            CostBasisMethod::Fifo,
            Some("110".parse().unwrap()),
            None,
            false,
        )
        .unwrap();
        assert!(pos.missing_fx);
        assert!(pos.market_value_base.is_none());
        assert!(pos.unrealized_fx_effect_base.is_none());
    }

    #[test]
    fn pendiente_and_pending_operations_are_excluded_and_confirmado_accepted() {
        let mut confirmed_v1 = op(
            1,
            OperationType::Compra,
            "2026-01-10",
            "10",
            "100",
            "0",
            Some("1.0"),
        );
        confirmed_v1.status = "confirmado".to_string();

        let mut pendiente = op(
            2,
            OperationType::Compra,
            "2026-01-15",
            "50",
            "90",
            "0",
            Some("1.0"),
        );
        pendiente.status = "pendiente".to_string();

        let mut pending = op(
            3,
            OperationType::Venta,
            "2026-01-20",
            "5",
            "120",
            "0",
            Some("1.0"),
        );
        pending.status = "pending".to_string();

        let pos = compute_position(
            1,
            &[confirmed_v1, pendiente, pending],
            CostBasisMethod::Fifo,
            Some("110".parse().unwrap()),
            Some("1.0".parse().unwrap()),
            true,
        )
        .unwrap();
        assert_eq!(pos.quantity, "10".parse::<Decimal>().unwrap());
        assert_eq!(pos.realized_pnl_asset_ccy, Decimal::ZERO);
    }
}
