use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::round_money;
use crate::{MidasError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitMode {
    Equal(Vec<i64>),
    Exact(Vec<(i64, Decimal)>),
    Percent(Vec<(i64, Decimal)>),
    Shares(Vec<(i64, Decimal)>),
}

/// Compute per-member shares summing exactly to `total` (last cent adjusted to first member).
pub fn calculate_shares(total: Decimal, mode: &SplitMode) -> Result<Vec<(i64, Decimal)>> {
    if total <= Decimal::ZERO {
        return Err(MidasError::Validation(
            "expense total must be positive".to_string(),
        ));
    }
    let total_r = round_money(total);

    let mut shares: Vec<(i64, Decimal)> = match mode {
        SplitMode::Equal(members) => {
            if members.is_empty() {
                return Err(MidasError::Validation(
                    "no members for equal split".to_string(),
                ));
            }
            let n = Decimal::from(members.len() as i64);
            let each = round_money(total_r / n);
            members.iter().map(|m| (*m, each)).collect()
        }
        SplitMode::Exact(items) => {
            if items.is_empty() {
                return Err(MidasError::Validation(
                    "no items for exact split".to_string(),
                ));
            }
            let sum: Decimal = items.iter().map(|(_, a)| *a).sum();
            if round_money(sum) != total_r {
                return Err(MidasError::Validation(format!(
                    "exact split sum {sum} does not equal total {total_r}"
                )));
            }
            return Ok(items.iter().map(|(m, a)| (*m, round_money(*a))).collect());
        }
        SplitMode::Percent(items) => {
            if items.is_empty() {
                return Err(MidasError::Validation(
                    "no items for percent split".to_string(),
                ));
            }
            let pct_sum: Decimal = items.iter().map(|(_, p)| *p).sum();
            if round_money(pct_sum) != Decimal::from(100) {
                return Err(MidasError::Validation(format!(
                    "percent split sum {pct_sum} must equal 100"
                )));
            }
            items
                .iter()
                .map(|(m, p)| (*m, round_money(total_r * (*p / Decimal::from(100)))))
                .collect()
        }
        SplitMode::Shares(items) => {
            if items.is_empty() {
                return Err(MidasError::Validation(
                    "no items for shares split".to_string(),
                ));
            }
            let weight_sum: Decimal = items.iter().map(|(_, w)| *w).sum();
            if weight_sum <= Decimal::ZERO {
                return Err(MidasError::Validation(
                    "total shares weight must be positive".to_string(),
                ));
            }
            items
                .iter()
                .map(|(m, w)| (*m, round_money(total_r * (*w / weight_sum))))
                .collect()
        }
    };

    // Reconcile rounding remainder onto the first member so shares sum exactly to `total_r`.
    let current_sum: Decimal = shares.iter().map(|(_, a)| *a).sum();
    let diff = total_r - current_sum;
    if diff != Decimal::ZERO
        && let Some(first) = shares.first_mut()
    {
        first.1 += diff;
    }

    Ok(shares)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebtTransfer {
    pub from_member_id: i64,
    pub to_member_id: i64,
    pub amount: Decimal,
}

/// Minimal debt simplification (greedy matching of largest debtor to largest creditor).
/// Input `net_balances`: `member_id -> (paid - owed)` where positive = owed money, negative = owes money.
pub fn simplify_debts(net_balances: &BTreeMap<i64, Decimal>) -> Vec<DebtTransfer> {
    let mut creditors: Vec<(i64, Decimal)> = Vec::new();
    let mut debtors: Vec<(i64, Decimal)> = Vec::new();

    for (&member_id, &bal) in net_balances {
        let r = round_money(bal);
        if r > Decimal::ZERO {
            creditors.push((member_id, r));
        } else if r < Decimal::ZERO {
            debtors.push((member_id, r.abs()));
        }
    }

    creditors.sort_by_key(|a| std::cmp::Reverse(a.1));
    debtors.sort_by_key(|a| std::cmp::Reverse(a.1));

    let mut transfers = Vec::new();
    let (mut ci, mut di) = (0usize, 0usize);

    while ci < creditors.len() && di < debtors.len() {
        let (cred_id, cred_amt) = creditors[ci];
        let (debt_id, debt_amt) = debtors[di];
        let settled = cred_amt.min(debt_amt);
        if settled > Decimal::ZERO {
            transfers.push(DebtTransfer {
                from_member_id: debt_id,
                to_member_id: cred_id,
                amount: round_money(settled),
            });
        }
        creditors[ci].1 -= settled;
        debtors[di].1 -= settled;
        if creditors[ci].1 == Decimal::ZERO {
            ci += 1;
        }
        if debtors[di].1 == Decimal::ZERO {
            di += 1;
        }
    }

    transfers
}

/// Compute net personal share imputed to `owner_member_id` for reporting personal cashflow.
pub fn owner_personal_share(shares: &[(i64, Decimal)], owner_member_id: i64) -> Decimal {
    shares
        .iter()
        .filter(|(m, _)| *m == owner_member_id)
        .map(|(_, a)| *a)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_percent_shares_and_simplification() {
        let eq =
            calculate_shares("100".parse().unwrap(), &SplitMode::Equal(vec![1, 2, 3])).unwrap();
        let sum: Decimal = eq.iter().map(|(_, a)| *a).sum();
        assert_eq!(sum, "100".parse::<Decimal>().unwrap());

        let pct = calculate_shares(
            "200".parse().unwrap(),
            &SplitMode::Percent(vec![(1, "60".parse().unwrap()), (2, "40".parse().unwrap())]),
        )
        .unwrap();
        assert_eq!(pct[0].1, "120".parse::<Decimal>().unwrap());
        assert_eq!(
            owner_personal_share(&pct, 2),
            "80".parse::<Decimal>().unwrap()
        );

        let mut balances = BTreeMap::new();
        balances.insert(1, "50".parse().unwrap());
        balances.insert(2, "-30".parse().unwrap());
        balances.insert(3, "-20".parse().unwrap());
        let transfers = simplify_debts(&balances);
        assert_eq!(transfers.len(), 2);
        assert_eq!(transfers[0].from_member_id, 2);
        assert_eq!(transfers[0].to_member_id, 1);
    }
}
