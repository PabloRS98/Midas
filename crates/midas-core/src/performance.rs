use chrono::NaiveDate;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::round_dp;

/// Cashflow entry for XIRR calculation (negative = contribution, positive = value/withdrawal).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashFlow {
    pub date: NaiveDate,
    pub amount: Decimal,
}

/// Time-Weighted Return (TWR) from sub-period return ratios `(end_val - cashflow) / start_val - 1`.
pub fn compute_twr(sub_period_returns: &[f64]) -> Option<f64> {
    if sub_period_returns.is_empty() {
        return None;
    }
    let mut product = 1.0_f64;
    for r in sub_period_returns {
        if !r.is_finite() || *r <= -1.0 {
            return None;
        }
        product *= 1.0 + *r;
    }
    Some(product - 1.0)
}

/// Extended Internal Rate of Return (XIRR) using robust bisection.
pub fn compute_xirr(flows: &[CashFlow]) -> Option<f64> {
    if flows.len() < 2 {
        return None;
    }
    let min_date = flows.iter().map(|f| f.date).min()?;
    let amounts: Vec<(f64, f64)> = flows
        .iter()
        .filter_map(|f| {
            let days = (f.date - min_date).num_days() as f64;
            let amt = f.amount.to_f64()?;
            Some((amt, days / 365.0))
        })
        .collect();

    let has_pos = amounts.iter().any(|(a, _)| *a > 0.0);
    let has_neg = amounts.iter().any(|(a, _)| *a < 0.0);
    if !has_pos || !has_neg {
        return None;
    }

    let npv = |rate: f64| -> f64 {
        amounts
            .iter()
            .map(|(amt, yrs)| amt / (1.0 + rate).powf(*yrs))
            .sum()
    };

    let mut lo = -0.9999_f64;
    let mut hi = 10.0_f64;
    let f_lo = npv(lo);
    let mut f_hi = npv(hi);

    // Expand upper bound if needed.
    let mut expand = 0;
    while f_lo * f_hi > 0.0 && expand < 10 {
        hi *= 2.0;
        f_hi = npv(hi);
        expand += 1;
    }
    if f_lo * f_hi > 0.0 {
        return None;
    }

    for _ in 0..120 {
        let mid = (lo + hi) * 0.5;
        let f_mid = npv(mid);
        if f_mid.abs() < 1e-9 || (hi - lo) < 1e-9 {
            return Some(mid);
        }
        if f_lo * f_mid <= 0.0 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some((lo + hi) * 0.5)
}

/// Compound Annual Growth Rate (CAGR).
pub fn compute_cagr(start_value: f64, end_value: f64, years: f64) -> Option<f64> {
    if start_value <= 0.0 || end_value < 0.0 || years <= 0.0 {
        return None;
    }
    Some((end_value / start_value).powf(1.0 / years) - 1.0)
}

/// Calendar-year return comparison against a benchmark.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarYearReturn {
    pub year: i32,
    pub portfolio_return_pct: f64,
    pub benchmark_return_pct: Option<f64>,
    pub alpha_pct: Option<f64>,
}

/// Rolling period return summary (`periodos_rendimiento`: Semana / Mes / Año).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeriodosRendimiento {
    pub semana_pct: Option<f64>,
    pub mes_pct: Option<f64>,
    pub anio_pct: Option<f64>,
}

/// Compute savings rate: `(income - expenses) / income`.
pub fn compute_savings_rate(income: Decimal, expenses: Decimal) -> Option<Decimal> {
    if income <= Decimal::ZERO {
        return None;
    }
    Some(round_dp((income - expenses) / income, 4))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SankeyNode {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SankeyLink {
    pub source: String,
    pub target: String,
    pub value: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SankeyFlow {
    pub nodes: Vec<SankeyNode>,
    pub links: Vec<SankeyLink>,
}

/// Build Sankey flow nodes/links from income sources -> total -> expense categories + savings.
pub fn build_sankey_flow(
    income_sources: &[(String, Decimal)],
    expense_categories: &[(String, Decimal)],
) -> SankeyFlow {
    let mut nodes = vec![SankeyNode {
        id: "total_income".to_string(),
        label: "Ingresos".to_string(),
    }];
    let mut links = Vec::new();
    let mut total_income = Decimal::ZERO;
    let mut total_expense = Decimal::ZERO;

    for (name, amt) in income_sources {
        if *amt <= Decimal::ZERO {
            continue;
        }
        let id = format!("inc:{name}");
        nodes.push(SankeyNode {
            id: id.clone(),
            label: name.clone(),
        });
        links.push(SankeyLink {
            source: id,
            target: "total_income".to_string(),
            value: round_dp(*amt, 2),
        });
        total_income += *amt;
    }

    for (name, amt) in expense_categories {
        if *amt <= Decimal::ZERO {
            continue;
        }
        let id = format!("exp:{name}");
        nodes.push(SankeyNode {
            id: id.clone(),
            label: name.clone(),
        });
        links.push(SankeyLink {
            source: "total_income".to_string(),
            target: id,
            value: round_dp(*amt, 2),
        });
        total_expense += *amt;
    }

    let savings = total_income - total_expense;
    if savings > Decimal::ZERO {
        nodes.push(SankeyNode {
            id: "savings".to_string(),
            label: "Ahorro".to_string(),
        });
        links.push(SankeyLink {
            source: "total_income".to_string(),
            target: "savings".to_string(),
            value: round_dp(savings, 2),
        });
    }

    SankeyFlow { nodes, links }
}

/// Emergency Fund coverage in months.
pub fn emergency_fund_months(
    liquid_cash: Decimal,
    avg_monthly_essential_expense: Decimal,
) -> Option<Decimal> {
    if avg_monthly_essential_expense <= Decimal::ZERO {
        return None;
    }
    Some(round_dp(liquid_cash / avg_monthly_essential_expense, 2))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmortizationStrategy {
    ReducePayment,
    ReduceTerm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebtSimulationResult {
    pub original_months: u32,
    pub new_months: u32,
    pub original_monthly_payment: f64,
    pub new_monthly_payment: f64,
    pub interest_saved: f64,
}

/// Debt amortization simulator comparing baseline vs extra prepayment (reduce payment or reduce term).
pub fn simulate_debt_amortization(
    principal: f64,
    annual_rate: f64,
    months: u32,
    extra_prepayment: f64,
    strategy: AmortizationStrategy,
) -> Option<DebtSimulationResult> {
    if principal <= 0.0 || months == 0 || annual_rate < 0.0 || extra_prepayment < 0.0 {
        return None;
    }
    let r = annual_rate / 12.0;
    let base_pmt = if r == 0.0 {
        principal / months as f64
    } else {
        principal * (r * (1.0 + r).powi(months as i32)) / ((1.0 + r).powi(months as i32) - 1.0)
    };
    let base_interest = base_pmt * months as f64 - principal;

    let new_principal = (principal - extra_prepayment).max(0.0);
    if new_principal == 0.0 {
        return Some(DebtSimulationResult {
            original_months: months,
            new_months: 0,
            original_monthly_payment: (base_pmt * 100.0).round() / 100.0,
            new_monthly_payment: 0.0,
            interest_saved: (base_interest * 100.0).round() / 100.0,
        });
    }

    match strategy {
        AmortizationStrategy::ReducePayment => {
            let new_pmt = if r == 0.0 {
                new_principal / months as f64
            } else {
                new_principal * (r * (1.0 + r).powi(months as i32))
                    / ((1.0 + r).powi(months as i32) - 1.0)
            };
            let new_interest = new_pmt * months as f64 - new_principal;
            Some(DebtSimulationResult {
                original_months: months,
                new_months: months,
                original_monthly_payment: (base_pmt * 100.0).round() / 100.0,
                new_monthly_payment: (new_pmt * 100.0).round() / 100.0,
                interest_saved: ((base_interest - new_interest) * 100.0).round() / 100.0,
            })
        }
        AmortizationStrategy::ReduceTerm => {
            let mut bal = new_principal;
            let mut m = 0u32;
            let mut new_interest = 0.0;
            while bal > 0.01 && m < months * 2 {
                let interest = bal * r;
                new_interest += interest;
                let principal_paid = (base_pmt - interest).min(bal);
                if principal_paid <= 0.0 {
                    return None;
                }
                bal -= principal_paid;
                m += 1;
            }
            Some(DebtSimulationResult {
                original_months: months,
                new_months: m,
                original_monthly_payment: (base_pmt * 100.0).round() / 100.0,
                new_monthly_payment: (base_pmt * 100.0).round() / 100.0,
                interest_saved: ((base_interest - new_interest) * 100.0).round() / 100.0,
            })
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FireProjectionPoint {
    pub year: u32,
    pub balance: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FireProjection {
    pub target_number: f64,
    pub years_to_fire: Option<u32>,
    pub curve: Vec<FireProjectionPoint>,
}

/// FIRE compound projection using safe withdrawal rate (e.g. `0.04`).
pub fn project_fire(
    current_net_worth: f64,
    annual_contribution: f64,
    annual_expenses: f64,
    expected_real_return: f64,
    withdrawal_rate: f64,
    max_years: u32,
) -> Option<FireProjection> {
    if withdrawal_rate <= 0.0 || annual_expenses <= 0.0 {
        return None;
    }
    let target_number = annual_expenses / withdrawal_rate;
    let mut balance = current_net_worth.max(0.0);
    let mut curve = vec![FireProjectionPoint { year: 0, balance }];
    let mut years_to_fire = if balance >= target_number {
        Some(0)
    } else {
        None
    };

    for y in 1..=max_years {
        balance = balance * (1.0 + expected_real_return) + annual_contribution;
        if years_to_fire.is_none() && balance >= target_number {
            years_to_fire = Some(y);
        }
        curve.push(FireProjectionPoint {
            year: y,
            balance: (balance * 100.0).round() / 100.0,
        });
    }

    Some(FireProjection {
        target_number: (target_number * 100.0).round() / 100.0,
        years_to_fire,
        curve,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twr_and_xirr_work() {
        let twr = compute_twr(&[0.10, -0.05]).unwrap();
        assert!((twr - 0.045).abs() < 1e-6);

        let flows = vec![
            CashFlow {
                date: NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
                amount: "-1000".parse().unwrap(),
            },
            CashFlow {
                date: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
                amount: "1100".parse().unwrap(),
            },
        ];
        let xirr = compute_xirr(&flows).unwrap();
        assert!((xirr - 0.10).abs() < 1e-3);
    }

    #[test]
    fn debt_and_fire_simulators() {
        let reduce_term = simulate_debt_amortization(
            100_000.0,
            0.03,
            240,
            10_000.0,
            AmortizationStrategy::ReduceTerm,
        )
        .unwrap();
        assert!(reduce_term.new_months < reduce_term.original_months);
        assert!(reduce_term.interest_saved > 0.0);

        let fire = project_fire(50_000.0, 20_000.0, 30_000.0, 0.05, 0.04, 40).unwrap();
        assert_eq!(fire.target_number, 750_000.0);
        assert!(fire.years_to_fire.is_some());
    }
}
