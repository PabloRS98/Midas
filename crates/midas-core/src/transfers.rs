//! Immutable multi-leg transfer planning and atomic SQLite execution,
//! supporting same-currency transfers, cross-currency FX conversion with
//! explicit rounding difference tracking, and separate fee legs.

use chrono::NaiveDate;
use rusqlite::{Connection, params};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};

use crate::decimal_ext::decimal_to_sqlite_text;
use crate::{MidasError, Result};

/// Role of an individual ledger leg within a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferRole {
    Source,
    Target,
    Fee,
}

impl TransferRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransferRole::Source => "source",
            TransferRole::Target => "target",
            TransferRole::Fee => "fee",
        }
    }
}

/// Immutable ledger leg produced by [`plan_transfer`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferLeg {
    pub account_id: i64,
    pub currency: String,
    pub amount: Decimal,
    pub date: String,
    pub role: TransferRole,
}

/// Input specification for planning a transfer between two accounts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferRequest {
    pub source_account_id: i64,
    pub target_account_id: i64,
    pub source_currency: String,
    pub target_currency: String,
    pub amount: Decimal,
    pub exchange_rate: Option<Decimal>,
    pub fee_amount: Option<Decimal>,
    pub fee_currency: Option<String>,
    pub date: String,
}

/// Planned immutable legs plus FX metadata and rounding residual.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferPlan {
    pub legs: Vec<TransferLeg>,
    pub exchange_rate: Option<Decimal>,
    pub rounding_difference: Decimal,
}

fn currency_scale(currency: &str) -> u32 {
    if currency == "JPY" { 0 } else { 2 }
}

/// Validate a [`TransferRequest`] and compute its immutable [`TransferPlan`].
pub fn plan_transfer(req: &TransferRequest) -> Result<TransferPlan> {
    if req.source_account_id == req.target_account_id {
        return Err(MidasError::Validation(
            "source and target accounts must differ".to_string(),
        ));
    }
    if req.amount <= Decimal::ZERO {
        return Err(MidasError::Validation(
            "transfer amount must be positive".to_string(),
        ));
    }
    NaiveDate::parse_from_str(req.date.trim(), "%Y-%m-%d").map_err(|_| {
        MidasError::Validation(format!(
            "invalid transfer date '{}': expected YYYY-MM-DD",
            req.date
        ))
    })?;

    let src_ccy = req.source_currency.trim().to_ascii_uppercase();
    let tgt_ccy = req.target_currency.trim().to_ascii_uppercase();
    if src_ccy.is_empty() || tgt_ccy.is_empty() {
        return Err(MidasError::Validation(
            "source and target currencies are required".to_string(),
        ));
    }

    if let Some(fee) = req.fee_amount {
        if fee < Decimal::ZERO {
            return Err(MidasError::Validation(
                "fee amount cannot be negative".to_string(),
            ));
        }
    }

    let (target_amount, applied_rate, rounding_difference) = if src_ccy == tgt_ccy {
        if let Some(r) = req.exchange_rate {
            if r <= Decimal::ZERO {
                return Err(MidasError::Validation(
                    "exchange rate must be positive".to_string(),
                ));
            }
            if r != Decimal::ONE {
                return Err(MidasError::Validation(
                    "same-currency transfer cannot use an exchange rate other than 1".to_string(),
                ));
            }
        }
        (req.amount, req.exchange_rate, Decimal::ZERO)
    } else {
        let rate = req.exchange_rate.ok_or_else(|| {
            MidasError::Validation(
                "cross-currency transfer requires an explicit exchange_rate".to_string(),
            )
        })?;
        if rate <= Decimal::ZERO {
            return Err(MidasError::Validation(
                "exchange rate must be positive".to_string(),
            ));
        }
        let exact_target = req.amount * rate;
        let scale = currency_scale(&tgt_ccy);
        let rounded_target =
            exact_target.round_dp_with_strategy(scale, RoundingStrategy::MidpointNearestEven);
        let diff = rounded_target - exact_target;
        (rounded_target, Some(rate), diff)
    };

    let date_str = req.date.trim().to_string();
    let mut legs = vec![
        TransferLeg {
            account_id: req.source_account_id,
            currency: src_ccy.clone(),
            amount: -req.amount,
            date: date_str.clone(),
            role: TransferRole::Source,
        },
        TransferLeg {
            account_id: req.target_account_id,
            currency: tgt_ccy,
            amount: target_amount,
            date: date_str.clone(),
            role: TransferRole::Target,
        },
    ];

    if let Some(fee) = req.fee_amount {
        if fee > Decimal::ZERO {
            let fee_ccy = req
                .fee_currency
                .as_deref()
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .unwrap_or(src_ccy);
            legs.push(TransferLeg {
                account_id: req.source_account_id,
                currency: fee_ccy,
                amount: -fee,
                date: date_str,
                role: TransferRole::Fee,
            });
        }
    }

    Ok(TransferPlan {
        legs,
        exchange_rate: applied_rate,
        rounding_difference,
    })
}

/// Atomically persist all legs of a [`TransferPlan`] into `transactions`,
/// returning the inserted row IDs in leg order.
///
/// Always passes explicit `CURRENT_TIMESTAMP` for `created_at` so v1-migrated
/// SQLite tables without a default clause succeed.
pub fn execute_transfer(
    conn: &Connection,
    user_id: i64,
    plan: &TransferPlan,
    description: &str,
) -> Result<Vec<i64>> {
    if plan.legs.is_empty() {
        return Err(MidasError::Validation(
            "transfer plan has no legs".to_string(),
        ));
    }

    let tx = conn.unchecked_transaction()?;
    let mut ids = Vec::with_capacity(plan.legs.len());
    let mut source_id: Option<i64> = None;
    let mut target_id: Option<i64> = None;

    for leg in &plan.legs {
        let tx_type = match leg.role {
            TransferRole::Source | TransferRole::Target => "transfer",
            TransferRole::Fee => "expense",
        };
        let notes = match plan.exchange_rate {
            Some(rate) => format!(
                "role={};currency={};fx_rate={};rounding_diff={}",
                leg.role.as_str(),
                leg.currency,
                rate,
                plan.rounding_difference
            ),
            None => format!("role={};currency={}", leg.role.as_str(), leg.currency),
        };

        tx.execute(
            "INSERT INTO transactions (
                usuario_id, account_id, date, type, amount, description, notes, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, CURRENT_TIMESTAMP)",
            params![
                user_id,
                leg.account_id,
                leg.date,
                tx_type,
                decimal_to_sqlite_text(leg.amount),
                description,
                notes,
            ],
        )?;
        let row_id = tx.last_insert_rowid();
        match leg.role {
            TransferRole::Source => source_id = Some(row_id),
            TransferRole::Target => target_id = Some(row_id),
            TransferRole::Fee => {}
        }
        ids.push(row_id);
    }

    if let (Some(src), Some(tgt)) = (source_id, target_id) {
        tx.execute(
            "UPDATE transactions SET transfer_pair_id = ?1 WHERE id = ?2",
            params![tgt, src],
        )?;
        tx.execute(
            "UPDATE transactions SET transfer_pair_id = ?1 WHERE id = ?2",
            params![src, tgt],
        )?;
    }

    tx.commit()?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;
    use crate::migrations::migrate;

    fn dec(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn same_currency_plan() {
        let plan = plan_transfer(&TransferRequest {
            source_account_id: 1,
            target_account_id: 2,
            source_currency: "EUR".to_string(),
            target_currency: "eur".to_string(),
            amount: dec("250.50"),
            exchange_rate: None,
            fee_amount: None,
            fee_currency: None,
            date: "2026-04-01".to_string(),
        })
        .unwrap();
        assert_eq!(plan.legs.len(), 2);
        assert_eq!(plan.legs[0].role, TransferRole::Source);
        assert_eq!(plan.legs[0].amount, dec("-250.50"));
        assert_eq!(plan.legs[1].role, TransferRole::Target);
        assert_eq!(plan.legs[1].amount, dec("250.50"));
        assert_eq!(plan.rounding_difference, Decimal::ZERO);
    }

    #[test]
    fn cross_currency_plan_with_rounding_difference() {
        // 100.00 EUR * 1.08555 = 108.555 USD -> half-even rounds to 108.56, diff = +0.005
        let plan = plan_transfer(&TransferRequest {
            source_account_id: 1,
            target_account_id: 2,
            source_currency: "EUR".to_string(),
            target_currency: "USD".to_string(),
            amount: dec("100.00"),
            exchange_rate: Some(dec("1.08555")),
            fee_amount: None,
            fee_currency: None,
            date: "2026-04-02".to_string(),
        })
        .unwrap();
        assert_eq!(plan.legs[1].amount, dec("108.56"));
        assert_eq!(plan.rounding_difference, dec("0.005"));

        // JPY uses quantum scale 0
        let jpy_plan = plan_transfer(&TransferRequest {
            source_account_id: 1,
            target_account_id: 2,
            source_currency: "EUR".to_string(),
            target_currency: "JPY".to_string(),
            amount: dec("10.00"),
            exchange_rate: Some(dec("162.45")),
            fee_amount: None,
            fee_currency: None,
            date: "2026-04-02".to_string(),
        })
        .unwrap();
        assert_eq!(jpy_plan.legs[1].amount, dec("1624"));
        assert_eq!(jpy_plan.rounding_difference, dec("-0.50"));
    }

    #[test]
    fn explicit_fee_leg() {
        let plan = plan_transfer(&TransferRequest {
            source_account_id: 1,
            target_account_id: 2,
            source_currency: "EUR".to_string(),
            target_currency: "USD".to_string(),
            amount: dec("500.00"),
            exchange_rate: Some(dec("1.10")),
            fee_amount: Some(dec("3.50")),
            fee_currency: Some("EUR".to_string()),
            date: "2026-04-03".to_string(),
        })
        .unwrap();
        assert_eq!(plan.legs.len(), 3);
        assert_eq!(plan.legs[2].role, TransferRole::Fee);
        assert_eq!(plan.legs[2].account_id, 1);
        assert_eq!(plan.legs[2].currency, "EUR");
        assert_eq!(plan.legs[2].amount, dec("-3.50"));
    }

    #[test]
    fn validation_errors() {
        let base = TransferRequest {
            source_account_id: 1,
            target_account_id: 2,
            source_currency: "EUR".to_string(),
            target_currency: "EUR".to_string(),
            amount: dec("100"),
            exchange_rate: None,
            fee_amount: None,
            fee_currency: None,
            date: "2026-04-01".to_string(),
        };
        assert!(
            plan_transfer(&TransferRequest {
                target_account_id: 1,
                ..base.clone()
            })
            .is_err()
        );
        assert!(
            plan_transfer(&TransferRequest {
                amount: Decimal::ZERO,
                ..base.clone()
            })
            .is_err()
        );
        assert!(
            plan_transfer(&TransferRequest {
                exchange_rate: Some(dec("1.2")),
                ..base.clone()
            })
            .is_err()
        );
        assert!(
            plan_transfer(&TransferRequest {
                fee_amount: Some(dec("-1")),
                ..base.clone()
            })
            .is_err()
        );
        assert!(
            plan_transfer(&TransferRequest {
                target_currency: "USD".to_string(),
                exchange_rate: None,
                ..base.clone()
            })
            .is_err()
        );
        assert!(
            plan_transfer(&TransferRequest {
                target_currency: "USD".to_string(),
                exchange_rate: Some(dec("-1.1")),
                ..base
            })
            .is_err()
        );
    }

    #[test]
    fn sqlite_persistence() {
        let mut conn = open_in_memory().unwrap();
        migrate(&mut conn, None).unwrap();
        conn.execute("INSERT INTO usuarios (id, nombre) VALUES (1, 'u')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO accounts (id, usuario_id, name, kind, balance_mode, initial_balance) VALUES (1, 1, 'Bank', 'banco', 'auto', '1000')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (id, usuario_id, name, kind, balance_mode, initial_balance) VALUES (2, 1, 'Broker', 'broker', 'auto', '0')",
            [],
        )
        .unwrap();

        let plan = plan_transfer(&TransferRequest {
            source_account_id: 1,
            target_account_id: 2,
            source_currency: "EUR".to_string(),
            target_currency: "USD".to_string(),
            amount: dec("200.00"),
            exchange_rate: Some(dec("1.10")),
            fee_amount: Some(dec("2.00")),
            fee_currency: Some("EUR".to_string()),
            date: "2026-04-05".to_string(),
        })
        .unwrap();

        let ids = execute_transfer(&conn, 1, &plan, "FX transfer").unwrap();
        assert_eq!(ids.len(), 3);

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM transactions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 3);

        let pair_of_src: Option<i64> = conn
            .query_row(
                "SELECT transfer_pair_id FROM transactions WHERE id = ?1",
                [ids[0]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pair_of_src, Some(ids[1]));

        let created_at: String = conn
            .query_row(
                "SELECT created_at FROM transactions WHERE id = ?1",
                [ids[0]],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!created_at.is_empty());
    }
}
