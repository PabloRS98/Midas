use std::collections::BTreeMap;

use chrono::{Duration, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::round_money;
use crate::models::{Operation, OperationType};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyPortfolioPoint {
    pub date: NaiveDate,
    pub total_value_base: Option<Decimal>,
    pub invested_value_base: Option<Decimal>,
    pub complete: bool,
    pub missing_assets: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AssetMeta {
    pub id: i64,
    pub symbol: String,
    pub currency: String,
}

/// Build a daily portfolio value series without ever inventing `FX = 1.0`.
/// Any day where a held non-base-currency asset lacks an FX rate is marked `complete = false`.
pub fn build_daily_history(
    start: NaiveDate,
    end: NaiveDate,
    base_currency: &str,
    assets: &[AssetMeta],
    operations: &[Operation],
    price_map: &BTreeMap<(String, NaiveDate), Decimal>,
    fx_map: &BTreeMap<(String, NaiveDate), Decimal>,
) -> Vec<DailyPortfolioPoint> {
    if end < start {
        return Vec::new();
    }

    let mut ops_by_asset: BTreeMap<i64, Vec<&Operation>> = BTreeMap::new();
    for op in operations {
        if op.status != "cancelled" && op.status != "draft" {
            ops_by_asset.entry(op.asset_id).or_default().push(op);
        }
    }
    for list in ops_by_asset.values_mut() {
        list.sort_by_key(|o| (o.date, o.id));
    }

    let mut last_price: BTreeMap<String, Decimal> = BTreeMap::new();
    let mut last_fx: BTreeMap<String, Decimal> = BTreeMap::new();
    let mut out = Vec::new();

    let mut day = start;
    while day <= end {
        let mut total = Decimal::ZERO;
        let mut missing_assets = Vec::new();

        for asset in assets {
            if let Some(p) = price_map.get(&(asset.symbol.clone(), day)) {
                last_price.insert(asset.symbol.clone(), *p);
            }
            if !asset.currency.eq_ignore_ascii_case(base_currency)
                && let Some(fx) = fx_map.get(&(asset.currency.clone(), day))
            {
                last_fx.insert(asset.currency.clone(), *fx);
            }

            let mut qty = Decimal::ZERO;
            if let Some(ops) = ops_by_asset.get(&asset.id) {
                for op in ops {
                    if op.date > day {
                        break;
                    }
                    match op.op_type {
                        OperationType::Compra | OperationType::Staking => qty += op.quantity,
                        OperationType::Venta => qty -= op.quantity,
                        OperationType::Split => {
                            let ratio = op.split_ratio.unwrap_or(op.quantity);
                            if ratio > Decimal::ZERO {
                                qty *= ratio;
                            }
                        }
                        _ => {}
                    }
                }
            }

            if qty <= Decimal::ZERO {
                continue;
            }

            let Some(&price) = last_price.get(&asset.symbol) else {
                missing_assets.push(format!("{}:price", asset.symbol));
                continue;
            };

            let fx = if asset.currency.eq_ignore_ascii_case(base_currency) {
                Some(Decimal::ONE)
            } else {
                last_fx.get(&asset.currency).copied()
            };

            let Some(fx_rate) = fx else {
                missing_assets.push(format!("{}:fx_{}", asset.symbol, asset.currency));
                continue;
            };

            total += qty * price * fx_rate;
        }

        let complete = missing_assets.is_empty();
        out.push(DailyPortfolioPoint {
            date: day,
            total_value_base: if complete {
                Some(round_money(total))
            } else {
                None
            },
            invested_value_base: if complete {
                Some(round_money(total))
            } else {
                None
            },
            complete,
            missing_assets,
        });

        day += Duration::days(1);
    }

    out
}
