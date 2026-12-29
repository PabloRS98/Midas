use chrono::{Duration, NaiveDate};
use regex::Regex;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::parse_strict_decimal;

/// Structured intent parsed from ES/EN voice dictation or `Ctrl+K` quick command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickCommand {
    Expense {
        amount: Decimal,
        currency: String,
        description: String,
        date: NaiveDate,
    },
    Income {
        amount: Decimal,
        currency: String,
        description: String,
        date: NaiveDate,
    },
    Trade {
        action: String, // "compra" | "venta"
        quantity: Decimal,
        symbol: String,
        unit_price: Decimal,
        date: NaiveDate,
    },
    Transfer {
        amount: Decimal,
        from_account: String,
        to_account: String,
        date: NaiveDate,
    },
}

/// Deterministically parse ES/EN quick commands and voice transcripts.
///
/// Examples:
/// - `"+ 18,50 Mercadona"` -> Expense 18.50 EUR Mercadona
/// - `"gasté 20 euros en comida ayer"` -> Expense 20 EUR comida (today - 1 day)
/// - `"cobré 1500 de nómina"` -> Income 1500 EUR nómina
/// - `"compra 2 VWCE a 132"` -> Trade compra 2 VWCE @ 132
/// - `"transferir 500 de Banco a Broker"` -> Transfer 500 Banco -> Broker
pub fn parse_quick_command(raw: &str, today: NaiveDate) -> Option<QuickCommand> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }

    let (date, cleaned) = extract_relative_date(text, today);
    let lower = cleaned.to_ascii_lowercase();

    // 1. Transfer: "transferir 500 de Banco a Broker" / "transfer 500 from Bank to Broker"
    let re_transfer = Regex::new(
        r"(?i)^(?:transferir|traspasar|transfer)\s+([\d.,]+)\s*(?:€|eur|euros|\$|usd)?\s+(?:de|desde|from)\s+(.+?)\s+(?:a|to)\s+(.+)$",
    )
    .ok()?;
    if let Some(cap) = re_transfer.captures(&cleaned)
        && let Ok(amount) = parse_strict_decimal(&cap[1])
    {
        return Some(QuickCommand::Transfer {
            amount,
            from_account: cap[2].trim().to_string(),
            to_account: cap[3].trim().to_string(),
            date,
        });
    }

    // 2. Trade: "compra 2 VWCE a 132" / "buy 2 AAPL at 180" / "venta 1 BTC a 60000"
    let re_trade = Regex::new(
        r"(?i)^(?:(compra|comprar|buy|venta|vender|sell))\s+([\d.,]+)\s+([A-Za-z0-9._-]+)\s+(?:a|at|@)\s+([\d.,]+)",
    )
    .ok()?;
    if let Some(cap) = re_trade.captures(&cleaned)
        && let (Ok(qty), Ok(price)) = (parse_strict_decimal(&cap[2]), parse_strict_decimal(&cap[4]))
    {
        let verb = cap[1].to_ascii_lowercase();
        let action = if verb.starts_with('v') || verb == "sell" {
            "venta".to_string()
        } else {
            "compra".to_string()
        };
        return Some(QuickCommand::Trade {
            action,
            quantity: qty,
            symbol: cap[3].to_ascii_uppercase(),
            unit_price: price,
            date,
        });
    }

    // 3. Shorthand "+ 18,50 Mercadona" (quick expense)
    if let Some(rest) = cleaned.strip_prefix('+') {
        let re_short = Regex::new(r"^\s*([\d.,]+)\s*(?:€|eur|euros|\$|usd)?\s+(.+)$").ok()?;
        if let Some(cap) = re_short.captures(rest)
            && let Ok(amount) = parse_strict_decimal(&cap[1])
        {
            return Some(QuickCommand::Expense {
                amount,
                currency: detect_currency(&lower),
                description: cap[2].trim().to_string(),
                date,
            });
        }
    }

    // 4. Natural ES/EN expense: "gasté 20 euros en comida" / "spent 20 on coffee"
    let re_exp = Regex::new(
        r"(?i)(?:gast[eé]|pagu[eé]|spent|paid)\s+([\d.,]+)\s*(?:€|eur|euros|\$|usd|£)?\s*(?:en|on|for)?\s*(.+)",
    )
    .ok()?;
    if let Some(cap) = re_exp.captures(&cleaned)
        && let Ok(amount) = parse_strict_decimal(&cap[1])
    {
        return Some(QuickCommand::Expense {
            amount,
            currency: detect_currency(&lower),
            description: cap[2].trim().to_string(),
            date,
        });
    }

    // 5. Natural ES/EN income: "cobré 1500 de nómina" / "received 500 salary"
    let re_inc = Regex::new(
        r"(?i)(?:cobr[eé]|ingres[eé]|recib[ií]|received|earned)\s+([\d.,]+)\s*(?:€|eur|euros|\$|usd|£)?\s*(?:de|from|en|por)?\s*(.+)",
    )
    .ok()?;
    if let Some(cap) = re_inc.captures(&cleaned)
        && let Ok(amount) = parse_strict_decimal(&cap[1])
    {
        return Some(QuickCommand::Income {
            amount,
            currency: detect_currency(&lower),
            description: cap[2].trim().to_string(),
            date,
        });
    }

    None
}

fn extract_relative_date(text: &str, today: NaiveDate) -> (NaiveDate, String) {
    let lower = text.to_ascii_lowercase();
    if let Some(pos) = lower.find("anteayer") {
        let mut s = text.to_string();
        s.replace_range(pos..pos + "anteayer".len(), "");
        return (today - Duration::days(2), s.trim().to_string());
    }
    if let Some(pos) = lower.find("ayer") {
        let mut s = text.to_string();
        s.replace_range(pos..pos + "ayer".len(), "");
        return (today - Duration::days(1), s.trim().to_string());
    }
    if let Some(pos) = lower.find("yesterday") {
        let mut s = text.to_string();
        s.replace_range(pos..pos + "yesterday".len(), "");
        return (today - Duration::days(1), s.trim().to_string());
    }
    if let Some(pos) = lower.find("hoy") {
        let mut s = text.to_string();
        s.replace_range(pos..pos + "hoy".len(), "");
        return (today, s.trim().to_string());
    }
    if let Some(pos) = lower.find("today") {
        let mut s = text.to_string();
        s.replace_range(pos..pos + "today".len(), "");
        return (today, s.trim().to_string());
    }
    (today, text.to_string())
}

fn detect_currency(lower: &str) -> String {
    if lower.contains('$')
        || lower.contains("usd")
        || lower.contains("dolar")
        || lower.contains("dólar")
    {
        "USD".to_string()
    } else if lower.contains('£') || lower.contains("gbp") {
        "GBP".to_string()
    } else {
        "EUR".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_quick_command_variants() {
        let today = NaiveDate::from_ymd_opt(2026, 4, 10).unwrap();

        let e1 = parse_quick_command("+ 18,50 Mercadona", today).unwrap();
        assert!(
            matches!(e1, QuickCommand::Expense { description, .. } if description == "Mercadona")
        );

        let e2 = parse_quick_command("gasté 20 euros en comida ayer", today).unwrap();
        assert!(
            matches!(e2, QuickCommand::Expense { date, .. } if date == NaiveDate::from_ymd_opt(2026, 4, 9).unwrap())
        );

        let t = parse_quick_command("compra 2 VWCE a 132", today).unwrap();
        assert!(
            matches!(t, QuickCommand::Trade { action, symbol, .. } if action == "compra" && symbol == "VWCE")
        );

        let tr = parse_quick_command("transferir 500 de Banco a Broker", today).unwrap();
        assert!(
            matches!(tr, QuickCommand::Transfer { from_account, to_account, .. } if from_account == "Banco" && to_account == "Broker")
        );
    }
}
