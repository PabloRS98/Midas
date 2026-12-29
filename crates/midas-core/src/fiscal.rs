use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::decimal_ext::round_money;
use crate::models::{Operation, OperationType};
use crate::portfolio::{CostBasisMethod, RealizedLotEvent, compute_position};

/// A single realized sale lot flagged or cleared for Spain's 2-month wash-sale rule
/// (*regla antiaplicación de pérdidas de 2 meses*).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FiscalSaleLine {
    pub asset_id: i64,
    pub buy_date: NaiveDate,
    pub sell_date: NaiveDate,
    pub quantity: Decimal,
    pub realized_pnl_base: Option<Decimal>,
    pub realized_pnl_asset_ccy: Decimal,
    pub fees_total: Decimal,
    pub wash_sale_flagged: bool,
    pub wash_sale_reason: Option<String>,
}

/// Annual Spanish AEAT / IRPF fiscal summary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnnualFiscalSummary {
    pub tax_year: i32,
    pub total_realized_gains_base: Decimal,
    pub total_realized_losses_base: Decimal,
    pub net_realized_pnl_base: Decimal,
    pub wash_sale_disallowed_losses_base: Decimal,
    pub total_dividends_gross: Decimal,
    pub total_interest_gross: Decimal,
    pub total_staking_gross: Decimal,
    pub total_withholding_tax: Decimal,
    pub total_fees: Decimal,
    pub incomplete_fx_count: usize,
    pub sales: Vec<FiscalSaleLine>,
}

/// Compute annual Spanish AEAT / IRPF fiscal summary across all assets using FIFO.
///
/// Implements the 2-month wash-sale rule (`regla antiaplicación de 2 meses`):
/// a loss on selling `asset_id` on `sell_date` is flagged if a purchase (`compra`)
/// of the same asset occurs within ±60 calendar days of `sell_date` (excluding the
/// sold lot's own buy if it happened before and wasn't a repurchase? Actually in Spain,
/// any homogeneous repurchase within 2 months before or after the loss sale triggers it).
pub fn compute_annual_fiscal_summary(
    tax_year: i32,
    all_operations: &[Operation],
    base_currency_assets: &[i64],
) -> Result<AnnualFiscalSummary> {
    let mut by_asset: BTreeMap<i64, Vec<Operation>> = BTreeMap::new();
    for op in all_operations {
        if matches!(
            op.status.trim().to_ascii_lowercase().as_str(),
            "cancelled" | "draft" | "pendiente" | "pending"
        ) {
            continue;
        }
        by_asset.entry(op.asset_id).or_default().push(op.clone());
    }

    let mut total_realized_gains_base = Decimal::ZERO;
    let mut total_realized_losses_base = Decimal::ZERO;
    let mut wash_sale_disallowed_losses_base = Decimal::ZERO;
    let mut total_dividends_gross = Decimal::ZERO;
    let mut total_interest_gross = Decimal::ZERO;
    let mut total_staking_gross = Decimal::ZERO;
    let mut total_withholding_tax = Decimal::ZERO;
    let mut total_fees = Decimal::ZERO;
    let mut incomplete_fx_count = 0usize;
    let mut sales = Vec::new();

    for (asset_id, ops) in &by_asset {
        let is_base = base_currency_assets.contains(asset_id);
        let pos = compute_position(*asset_id, ops, CostBasisMethod::Fifo, None, None, is_base)?;

        // Gather dividend / interest / staking / fee totals for the tax year.
        for op in ops {
            if op.date.year() != tax_year {
                continue;
            }
            let fx = if is_base {
                Decimal::ONE
            } else {
                op.fx_rate_to_base.unwrap_or(Decimal::ZERO)
            };
            if !is_base && op.fx_rate_to_base.is_none() {
                incomplete_fx_count += 1;
            }
            let gross_asset = if op.quantity > Decimal::ZERO {
                op.quantity * op.unit_price
            } else {
                op.unit_price
            };
            match op.op_type {
                OperationType::Dividendo => {
                    total_dividends_gross += gross_asset * fx;
                    total_withholding_tax += op.withholding_tax * fx;
                    total_fees += op.fee * fx;
                }
                OperationType::Interes => {
                    total_interest_gross += gross_asset * fx;
                    total_withholding_tax += op.withholding_tax * fx;
                    total_fees += op.fee * fx;
                }
                OperationType::Staking => {
                    total_staking_gross += gross_asset * fx;
                    total_withholding_tax += op.withholding_tax * fx;
                    total_fees += op.fee * fx;
                }
                OperationType::Compra | OperationType::Venta => {
                    total_fees += op.fee * fx;
                }
                OperationType::Split | OperationType::Traspaso => {}
            }
        }

        // Evaluate realized FIFO sales in `tax_year`.
        let buy_dates: Vec<NaiveDate> = ops
            .iter()
            .filter(|o| o.op_type == OperationType::Compra)
            .map(|o| o.date)
            .collect();

        for ev in pos.realized_events {
            if ev.sell_date.year() != tax_year {
                continue;
            }
            let (wash_flagged, wash_reason) = detect_wash_sale(&ev, &buy_dates);
            let pnl_opt = ev.realized_pnl_base;

            if let Some(pnl) = pnl_opt {
                if pnl >= Decimal::ZERO {
                    total_realized_gains_base += pnl;
                } else {
                    total_realized_losses_base += pnl;
                    if wash_flagged {
                        wash_sale_disallowed_losses_base += pnl.abs();
                    }
                }
            } else {
                incomplete_fx_count += 1;
            }

            sales.push(FiscalSaleLine {
                asset_id: ev.asset_id,
                buy_date: ev.buy_date,
                sell_date: ev.sell_date,
                quantity: ev.quantity,
                realized_pnl_base: pnl_opt.map(round_money),
                realized_pnl_asset_ccy: round_money(ev.realized_pnl_asset_ccy),
                fees_total: round_money(ev.buy_fee_alloc + ev.sell_fee_alloc),
                wash_sale_flagged: wash_flagged,
                wash_sale_reason: wash_reason,
            });
        }
    }

    let net_realized_pnl_base = total_realized_gains_base + total_realized_losses_base;

    Ok(AnnualFiscalSummary {
        tax_year,
        total_realized_gains_base: round_money(total_realized_gains_base),
        total_realized_losses_base: round_money(total_realized_losses_base),
        net_realized_pnl_base: round_money(net_realized_pnl_base),
        wash_sale_disallowed_losses_base: round_money(wash_sale_disallowed_losses_base),
        total_dividends_gross: round_money(total_dividends_gross),
        total_interest_gross: round_money(total_interest_gross),
        total_staking_gross: round_money(total_staking_gross),
        total_withholding_tax: round_money(total_withholding_tax),
        total_fees: round_money(total_fees),
        incomplete_fx_count,
        sales,
    })
}

fn detect_wash_sale(ev: &RealizedLotEvent, buy_dates: &[NaiveDate]) -> (bool, Option<String>) {
    let is_loss = ev
        .realized_pnl_base
        .map(|p| p < Decimal::ZERO)
        .unwrap_or(ev.realized_pnl_asset_ccy < Decimal::ZERO);
    if !is_loss {
        return (false, None);
    }

    for &bd in buy_dates {
        let diff_days = (bd - ev.sell_date).num_days().abs();
        if diff_days <= 60 && bd != ev.buy_date {
            return (
                true,
                Some(format!(
                    "recompra/compra homogénea en {bd} ({diff_days}d de la venta)"
                )),
            );
        }
    }
    (false, None)
}

/// Export the fiscal summary sales lines as RFC 4180 CSV.
pub fn export_fiscal_csv(summary: &AnnualFiscalSummary) -> Result<String> {
    let mut wtr = csv::Writer::from_writer(Vec::new());
    wtr.write_record([
        "tax_year",
        "asset_id",
        "buy_date",
        "sell_date",
        "quantity",
        "realized_pnl_asset_ccy",
        "realized_pnl_base",
        "fees_total",
        "wash_sale_flagged",
        "wash_sale_reason",
    ])?;

    for s in &summary.sales {
        wtr.write_record([
            summary.tax_year.to_string(),
            s.asset_id.to_string(),
            s.buy_date.to_string(),
            s.sell_date.to_string(),
            s.quantity.to_string(),
            s.realized_pnl_asset_ccy.to_string(),
            s.realized_pnl_base
                .map(|d| d.to_string())
                .unwrap_or_default(),
            s.fees_total.to_string(),
            s.wash_sale_flagged.to_string(),
            s.wash_sale_reason.clone().unwrap_or_default(),
        ])?;
    }

    let bytes = wtr
        .into_inner()
        .map_err(|e| crate::MidasError::Validation(format!("csv flush error: {e}")))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: i64, op_type: OperationType, date: &str, qty: &str, price: &str) -> Operation {
        Operation {
            id,
            asset_id: 7,
            account_id: None,
            op_type,
            date: NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
            quantity: qty.parse().unwrap(),
            unit_price: price.parse().unwrap(),
            fee: Decimal::ZERO,
            withholding_tax: Decimal::ZERO,
            fx_rate_to_base: Some(Decimal::ONE),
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
    fn detects_two_month_wash_sale_and_exports_csv() {
        let ops = vec![
            mk(1, OperationType::Compra, "2025-01-10", "10", "100"),
            mk(2, OperationType::Venta, "2026-04-01", "10", "80"),
            mk(3, OperationType::Compra, "2026-04-20", "10", "82"),
        ];
        let summary = compute_annual_fiscal_summary(2026, &ops, &[7]).unwrap();
        assert_eq!(
            summary.net_realized_pnl_base,
            "-200".parse::<Decimal>().unwrap()
        );
        assert_eq!(
            summary.wash_sale_disallowed_losses_base,
            "200".parse::<Decimal>().unwrap()
        );
        assert!(summary.sales[0].wash_sale_flagged);
        let csv = export_fiscal_csv(&summary).unwrap();
        assert!(csv.contains("wash_sale_flagged"));
        assert!(csv.contains("true"));
    }

    #[test]
    fn pendiente_operation_does_not_alter_fiscal_summary() {
        let mut buy_v1 = mk(1, OperationType::Compra, "2025-01-10", "10", "100");
        buy_v1.status = "confirmado".to_string();
        let sell = mk(2, OperationType::Venta, "2026-04-01", "10", "120");
        let mut pending_div = mk(3, OperationType::Dividendo, "2026-05-01", "1", "50");
        pending_div.status = "pendiente".to_string();
        let mut pending_sell = mk(4, OperationType::Venta, "2026-05-02", "5", "500");
        pending_sell.status = "pending".to_string();

        let summary =
            compute_annual_fiscal_summary(2026, &[buy_v1, sell, pending_div, pending_sell], &[7])
                .unwrap();
        assert_eq!(
            summary.net_realized_pnl_base,
            "200".parse::<Decimal>().unwrap()
        );
        assert_eq!(summary.total_dividends_gross, Decimal::ZERO);
        assert_eq!(summary.sales.len(), 1);
    }
}
