use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::{round_dp, round_money};

/// Budget mode row for classic Limits + optional rollover.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetLimitStatus {
    pub category_id: i64,
    pub category_name: String,
    pub month_limit: Decimal,
    pub rollover_in: Decimal,
    pub effective_limit: Decimal,
    pub spent: Decimal,
    pub remaining: Decimal,
    pub rollover_out: Decimal,
    pub over_budget: bool,
}

/// Evaluate a category budget in **Limits + optional rollover** mode.
pub fn evaluate_limit_budget(
    category_id: i64,
    category_name: &str,
    month_limit: Decimal,
    rollover_enabled: bool,
    previous_rollover: Decimal,
    spent: Decimal,
) -> BudgetLimitStatus {
    let rollover_in = if rollover_enabled {
        previous_rollover
    } else {
        Decimal::ZERO
    };
    let effective_limit = round_money(month_limit + rollover_in);
    let remaining = round_money(effective_limit - spent);
    let rollover_out = if rollover_enabled {
        remaining.max(Decimal::ZERO)
    } else {
        Decimal::ZERO
    };

    BudgetLimitStatus {
        category_id,
        category_name: category_name.to_string(),
        month_limit: round_money(month_limit),
        rollover_in: round_money(rollover_in),
        effective_limit,
        spent: round_money(spent),
        remaining,
        rollover_out,
        over_budget: remaining < Decimal::ZERO,
    }
}

/// Zero-based **Envelope** (YNAB / Actual Budget style).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvelopeStatus {
    pub category_id: i64,
    pub month: String,
    pub carryover: Decimal,
    pub assigned: Decimal,
    pub activity: Decimal,
    pub available: Decimal,
}

/// Evaluate a zero-based budget envelope for a month.
pub fn evaluate_envelope(
    category_id: i64,
    month: &str,
    carryover: Decimal,
    assigned: Decimal,
    spent_positive: Decimal,
) -> EnvelopeStatus {
    let activity = -spent_positive;
    let available = round_money(carryover + assigned + activity);
    EnvelopeStatus {
        category_id,
        month: month.to_string(),
        carryover: round_money(carryover),
        assigned: round_money(assigned),
        activity: round_money(activity),
        available,
    }
}

/// Savings goal / Sinking fund status with suggested monthly contribution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavingsGoalStatus {
    pub name: String,
    pub target_amount: Decimal,
    pub current_amount: Decimal,
    pub remaining: Decimal,
    pub progress_pct: Decimal,
    pub target_date: Option<NaiveDate>,
    pub suggested_monthly_contribution: Option<Decimal>,
}

/// Calculate savings goal progress and suggested monthly contribution from `today` to `target_date`.
pub fn evaluate_savings_goal(
    name: &str,
    target_amount: Decimal,
    current_amount: Decimal,
    today: NaiveDate,
    target_date: Option<NaiveDate>,
) -> SavingsGoalStatus {
    let remaining = round_money((target_amount - current_amount).max(Decimal::ZERO));
    let progress_pct = if target_amount > Decimal::ZERO {
        round_dp((current_amount / target_amount) * Decimal::from(100), 2)
    } else {
        Decimal::ZERO
    };

    let suggested_monthly_contribution = if remaining == Decimal::ZERO {
        Some(Decimal::ZERO)
    } else {
        target_date.map(|td| {
            let days = (td - today).num_days().max(1);
            let months = (Decimal::from(days) / Decimal::from(30)).max(Decimal::ONE);
            round_money(remaining / months)
        })
    };

    SavingsGoalStatus {
        name: name.to_string(),
        target_amount: round_money(target_amount),
        current_amount: round_money(current_amount),
        remaining,
        progress_pct,
        target_date,
        suggested_monthly_contribution,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_rollover_and_envelope_work() {
        let b = evaluate_limit_budget(
            1,
            "Groceries",
            "400".parse().unwrap(),
            true,
            "50".parse().unwrap(),
            "380".parse().unwrap(),
        );
        assert_eq!(b.effective_limit, "450".parse::<Decimal>().unwrap());
        assert_eq!(b.rollover_out, "70".parse::<Decimal>().unwrap());
        assert!(!b.over_budget);

        let env = evaluate_envelope(
            1,
            "2026-04",
            "20".parse().unwrap(),
            "300".parse().unwrap(),
            "250".parse().unwrap(),
        );
        assert_eq!(env.available, "70".parse::<Decimal>().unwrap());
    }

    #[test]
    fn savings_goal_suggests_monthly_amount() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let target = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
        let st = evaluate_savings_goal(
            "Vacation",
            "1200".parse().unwrap(),
            "600".parse().unwrap(),
            today,
            Some(target),
        );
        assert_eq!(st.progress_pct, "50".parse::<Decimal>().unwrap());
        assert!(st.suggested_monthly_contribution.unwrap() > Decimal::ZERO);
    }
}
