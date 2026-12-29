use chrono::NaiveDate;
use rusqlite::{Connection, params};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::{decimal_to_sqlite_text, get_decimal, get_opt_decimal, round_money};
use crate::models::TransactionType;
use crate::{MidasError, Result};

/// Compute the balance of an account.
/// In `auto` mode: `initial_balance + income - expense - outgoing_transfers + incoming_transfers`.
/// In `manual` mode: returns `initial_balance`.
pub fn compute_account_balance(conn: &Connection, account_id: i64) -> Result<Decimal> {
    let (balance_mode, initial_balance): (String, Decimal) = conn.query_row(
        "SELECT balance_mode, initial_balance FROM accounts WHERE id = ?1",
        [account_id],
        |r| Ok((r.get(0)?, get_decimal(r, 1).unwrap_or(Decimal::ZERO))),
    )?;

    if balance_mode != "auto" {
        return Ok(round_money(initial_balance));
    }

    let mut stmt = conn.prepare(
        "SELECT type, amount FROM transactions WHERE account_id = ?1 AND deleted_at IS NULL AND status != 'cancelled'",
    )?;
    let mut bal = initial_balance;
    let rows = stmt.query_map([account_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            get_decimal(r, 1).unwrap_or(Decimal::ZERO),
        ))
    })?;
    for row in rows {
        let (tx_type, amt) = row?;
        match tx_type.as_str() {
            "income" => bal += amt,
            "expense" => bal -= amt,
            "transfer" => bal += amt, // signed: negative on source account, positive on target
            _ => {}
        }
    }
    Ok(round_money(bal))
}

/// Create a reconciliation adjustment transaction so an auto-balance account matches `real_balance`.
pub fn reconcile_account(
    conn: &Connection,
    usuario_id: i64,
    account_id: i64,
    real_balance: Decimal,
    date: NaiveDate,
) -> Result<Option<i64>> {
    let current = compute_account_balance(conn, account_id)?;
    let diff = round_money(real_balance - current);
    if diff == Decimal::ZERO {
        return Ok(None);
    }

    let (tx_type, abs_amt) = if diff > Decimal::ZERO {
        (TransactionType::Income, diff)
    } else {
        (TransactionType::Expense, diff.abs())
    };

    conn.execute(
        "INSERT INTO transactions (usuario_id, date, type, amount, description, status, source, account_id, notes)
         VALUES (?1, ?2, ?3, ?4, 'Ajuste de conciliación', 'confirmed', 'reconcile', ?5, 'Auto-reconciliation')",
        params![
            usuario_id,
            date.to_string(),
            tx_type.as_str(),
            decimal_to_sqlite_text(abs_amt),
            account_id
        ],
    )?;
    Ok(Some(conn.last_insert_rowid()))
}

/// Parameters for creating a paired inter-account transfer.
#[derive(Debug, Clone)]
pub struct TransferInput<'a> {
    pub usuario_id: i64,
    pub from_account_id: i64,
    pub to_account_id: i64,
    pub date: NaiveDate,
    pub amount_out: Decimal,
    pub amount_in: Decimal,
    pub original_currency: Option<&'a str>,
    pub fx_rate: Option<Decimal>,
    pub description: &'a str,
}

/// Create a paired transfer between two accounts (excluded from income/expense totals).
/// Returns `(out_tx_id, in_tx_id)`.
pub fn create_transfer(conn: &Connection, input: &TransferInput<'_>) -> Result<(i64, i64)> {
    if input.from_account_id == input.to_account_id {
        return Err(MidasError::Validation(
            "source and target accounts must differ".to_string(),
        ));
    }
    if input.amount_out <= Decimal::ZERO || input.amount_in <= Decimal::ZERO {
        return Err(MidasError::Validation(
            "transfer amounts must be positive".to_string(),
        ));
    }

    let out_signed = -round_money(input.amount_out);
    let in_signed = round_money(input.amount_in);
    let fx_text = input.fx_rate.map(decimal_to_sqlite_text);

    conn.execute(
        "INSERT INTO transactions (usuario_id, date, type, amount, description, status, source, account_id, original_amount, original_currency, fx_rate)
         VALUES (?1, ?2, 'transfer', ?3, ?4, 'confirmed', 'manual', ?5, ?6, ?7, ?8)",
        params![
            input.usuario_id,
            input.date.to_string(),
            decimal_to_sqlite_text(out_signed),
            input.description,
            input.from_account_id,
            decimal_to_sqlite_text(input.amount_out),
            input.original_currency,
            fx_text
        ],
    )?;
    let out_id = conn.last_insert_rowid();

    conn.execute(
        "INSERT INTO transactions (usuario_id, date, type, amount, description, status, source, account_id, transfer_pair_id, original_amount, original_currency, fx_rate)
         VALUES (?1, ?2, 'transfer', ?3, ?4, 'confirmed', 'manual', ?5, ?6, ?7, ?8, ?9)",
        params![
            input.usuario_id,
            input.date.to_string(),
            decimal_to_sqlite_text(in_signed),
            input.description,
            input.to_account_id,
            out_id,
            decimal_to_sqlite_text(input.amount_out),
            input.original_currency,
            fx_text
        ],
    )?;
    let in_id = conn.last_insert_rowid();

    conn.execute(
        "UPDATE transactions SET transfer_pair_id = ?1 WHERE id = ?2",
        params![in_id, out_id],
    )?;
    Ok((out_id, in_id))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashflowTotals {
    pub income: Decimal,
    pub expenses: Decimal,
    pub net: Decimal,
}

/// Compute income & expense totals for a date range, strictly excluding `transfer` and soft-deleted rows.
pub fn compute_cashflow_totals(
    conn: &Connection,
    usuario_id: i64,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<CashflowTotals> {
    let mut stmt = conn.prepare(
        "SELECT type, amount FROM transactions
         WHERE usuario_id = ?1 AND date >= ?2 AND date <= ?3
           AND deleted_at IS NULL AND status != 'cancelled'
           AND type IN ('income', 'expense')",
    )?;
    let mut income = Decimal::ZERO;
    let mut expenses = Decimal::ZERO;
    let rows = stmt.query_map(params![usuario_id, from.to_string(), to.to_string()], |r| {
        Ok((
            r.get::<_, String>(0)?,
            get_decimal(r, 1).unwrap_or(Decimal::ZERO),
        ))
    })?;
    for row in rows {
        let (t, amt) = row?;
        if t == "income" {
            income += amt;
        } else {
            expenses += amt;
        }
    }
    Ok(CashflowTotals {
        income: round_money(income),
        expenses: round_money(expenses),
        net: round_money(income - expenses),
    })
}

/// Split input line for a ticket split.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitLineInput {
    pub category_id: Option<i64>,
    pub amount: Decimal,
    pub note: Option<String>,
}

/// Replace ticket splits on a transaction, verifying the sum equals the transaction amount.
pub fn set_transaction_splits(
    conn: &Connection,
    transaction_id: i64,
    splits: &[SplitLineInput],
) -> Result<()> {
    let tx_amt: Decimal = conn.query_row(
        "SELECT amount FROM transactions WHERE id = ?1",
        [transaction_id],
        |r| Ok(get_decimal(r, 0).unwrap_or(Decimal::ZERO)),
    )?;
    let sum: Decimal = splits.iter().map(|s| s.amount).sum();
    if round_money(sum) != round_money(tx_amt.abs()) {
        return Err(MidasError::Validation(format!(
            "split sum {sum} does not match transaction amount {}",
            tx_amt.abs()
        )));
    }

    conn.execute(
        "DELETE FROM transaction_splits WHERE transaction_id = ?1",
        [transaction_id],
    )?;
    for s in splits {
        conn.execute(
            "INSERT INTO transaction_splits (transaction_id, category_id, amount, note)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                transaction_id,
                s.category_id,
                decimal_to_sqlite_text(round_money(s.amount)),
                s.note
            ],
        )?;
    }
    Ok(())
}

/// Ensure a `#tag` exists for `usuario_id` and attach it to `transaction_id`.
pub fn attach_tag(
    conn: &Connection,
    usuario_id: i64,
    transaction_id: i64,
    raw_tag: &str,
) -> Result<i64> {
    let tag_name = raw_tag.trim().trim_start_matches('#').to_ascii_lowercase();
    if tag_name.is_empty() {
        return Err(MidasError::Validation(
            "tag name cannot be empty".to_string(),
        ));
    }
    conn.execute(
        "INSERT OR IGNORE INTO tags (usuario_id, name) VALUES (?1, ?2)",
        params![usuario_id, tag_name],
    )?;
    let tag_id: i64 = conn.query_row(
        "SELECT id FROM tags WHERE usuario_id = ?1 AND name = ?2",
        params![usuario_id, tag_name],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO transaction_tags (transaction_id, tag_id) VALUES (?1, ?2)",
        params![transaction_id, tag_id],
    )?;
    Ok(tag_id)
}

/// Extract `#hashtags` from a transaction description or note.
pub fn extract_hashtags(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        if let Some(tag) = word.strip_prefix('#') {
            let cleaned: String = tag
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .collect::<String>()
                .to_ascii_lowercase();
            if !cleaned.is_empty() && !out.contains(&cleaned) {
                out.push(cleaned);
            }
        }
    }
    out
}

/// Read optional split lines for a transaction.
pub fn get_transaction_splits(
    conn: &Connection,
    transaction_id: i64,
) -> Result<Vec<SplitLineInput>> {
    let mut stmt = conn.prepare(
        "SELECT category_id, amount, note FROM transaction_splits WHERE transaction_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map([transaction_id], |r| {
        Ok(SplitLineInput {
            category_id: r.get(0)?,
            amount: get_opt_decimal(r, 1)
                .unwrap_or(None)
                .unwrap_or(Decimal::ZERO),
            note: r.get(2)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;
    use crate::migrations::migrate;

    #[test]
    fn transfers_excluded_from_totals_and_reconcile_works() {
        let mut conn = open_in_memory().unwrap();
        migrate(&mut conn, None).unwrap();
        conn.execute("INSERT INTO usuarios (id, nombre) VALUES (1, 'u')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO accounts (id, usuario_id, name, kind, balance_mode, initial_balance) VALUES (1, 1, 'Bank', 'banco', 'auto', '1000')",
            [],
        ).unwrap();
        conn.execute(
            "INSERT INTO accounts (id, usuario_id, name, kind, balance_mode, initial_balance) VALUES (2, 1, 'Broker', 'broker', 'auto', '0')",
            [],
        ).unwrap();

        let d = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        create_transfer(
            &conn,
            &TransferInput {
                usuario_id: 1,
                from_account_id: 1,
                to_account_id: 2,
                date: d,
                amount_out: "250".parse().unwrap(),
                amount_in: "250".parse().unwrap(),
                original_currency: Some("EUR"),
                fx_rate: None,
                description: "Fondeo",
            },
        )
        .unwrap();

        assert_eq!(
            compute_account_balance(&conn, 1).unwrap(),
            "750".parse::<Decimal>().unwrap()
        );
        assert_eq!(
            compute_account_balance(&conn, 2).unwrap(),
            "250".parse::<Decimal>().unwrap()
        );

        let totals = compute_cashflow_totals(&conn, 1, d, d).unwrap();
        assert_eq!(totals.income, Decimal::ZERO);
        assert_eq!(totals.expenses, Decimal::ZERO);

        reconcile_account(&conn, 1, 1, "740".parse().unwrap(), d).unwrap();
        assert_eq!(
            compute_account_balance(&conn, 1).unwrap(),
            "740".parse::<Decimal>().unwrap()
        );
    }
}
