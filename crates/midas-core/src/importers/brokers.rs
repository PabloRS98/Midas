use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::parse_strict_decimal;
use crate::importers::{DateFormat, compute_import_hash, decode_text_auto, parse_date_strict};
use crate::models::OperationType;
use crate::{MidasError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerFormat {
    TradeRepublic,
    RevolutCsv,
    RevolutPdf,
    Okx,
    Generic,
    Ibkr,
    Degiro,
    MyInvestor,
    Indexa,
    Binance,
    Kraken,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedBrokerOp {
    pub broker: BrokerFormat,
    pub date: NaiveDate,
    pub symbol: String,
    pub op_type: OperationType,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub fee: Decimal,
    pub currency: String,
    pub import_hash: String,
}

/// Parse a broker CSV export for the supported broker formats.
/// Uses idempotent v4 SHA-256 `import_hash` keys.
pub fn parse_broker_csv(bytes: &[u8], broker: BrokerFormat) -> Result<Vec<ImportedBrokerOp>> {
    let text = decode_text_auto(bytes);
    let delimiter = if matches!(
        broker,
        BrokerFormat::Degiro | BrokerFormat::MyInvestor | BrokerFormat::Indexa
    ) && text.lines().next().is_some_and(|h| h.contains(';'))
    {
        b';'
    } else {
        b','
    };

    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers: Vec<String> = rdr
        .headers()?
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();

    let find_any = |candidates: &[&str]| -> Option<usize> {
        candidates
            .iter()
            .find_map(|c| headers.iter().position(|h| h == c))
    };

    let date_idx = find_any(&[
        "date",
        "fecha",
        "time",
        "datetime",
        "date (utc)",
        "timestamp",
    ])
    .ok_or_else(|| MidasError::Import("missing date column in broker CSV".to_string()))?;
    let sym_idx = find_any(&[
        "ticker",
        "symbol",
        "isin",
        "product",
        "instrument",
        "asset",
        "pair",
    ])
    .ok_or_else(|| MidasError::Import("missing symbol/ticker column in broker CSV".to_string()))?;
    let type_idx = find_any(&["type", "action", "side", "tipo", "operation"]);
    let qty_idx = find_any(&["quantity", "qty", "shares", "cantidad", "amount", "vol"]);
    let price_idx = find_any(&[
        "price",
        "unit_price",
        "price per share",
        "precio",
        "avg_price",
    ]);
    let fee_idx = find_any(&["fee", "commission", "comision", "comisión", "fees"]);
    let ccy_idx = find_any(&["currency", "divisa", "ccy"]);

    let mut out = Vec::new();
    for res in rdr.records() {
        let rec = res?;
        let raw_date = rec.get(date_idx).unwrap_or("").trim();
        let symbol = rec.get(sym_idx).unwrap_or("").trim().to_string();
        if raw_date.is_empty() || symbol.is_empty() {
            continue;
        }
        let date = parse_date_strict(raw_date, DateFormat::Iso)
            .or_else(|_| parse_date_strict(raw_date, DateFormat::Dmy))?;

        let raw_type = type_idx.and_then(|i| rec.get(i)).unwrap_or("buy");
        let op_type = map_broker_action(raw_type);

        let quantity = qty_idx
            .and_then(|i| rec.get(i))
            .and_then(|s| parse_strict_decimal(s).ok())
            .unwrap_or(Decimal::ZERO)
            .abs();
        let unit_price = price_idx
            .and_then(|i| rec.get(i))
            .and_then(|s| parse_strict_decimal(s).ok())
            .unwrap_or(Decimal::ZERO)
            .abs();
        let fee = fee_idx
            .and_then(|i| rec.get(i))
            .and_then(|s| parse_strict_decimal(s).ok())
            .unwrap_or(Decimal::ZERO)
            .abs();
        let currency = ccy_idx
            .and_then(|i| rec.get(i))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("EUR")
            .to_ascii_uppercase();

        let hash = compute_import_hash(&[
            &format!("{broker:?}"),
            &date.to_string(),
            &symbol,
            op_type.as_str(),
            &quantity.to_string(),
            &unit_price.to_string(),
            &fee.to_string(),
            &currency,
        ]);

        out.push(ImportedBrokerOp {
            broker,
            date,
            symbol,
            op_type,
            quantity,
            unit_price,
            fee,
            currency,
            import_hash: hash,
        });
    }
    Ok(out)
}

fn map_broker_action(raw: &str) -> OperationType {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains("sell") || lower.contains("venta") {
        OperationType::Venta
    } else if lower.contains("div") {
        OperationType::Dividendo
    } else if lower.contains("inter") {
        OperationType::Interes
    } else if lower.contains("stak") || lower.contains("earn") {
        OperationType::Staking
    } else if lower.contains("split") {
        OperationType::Split
    } else if lower.contains("trasp") || lower.contains("transfer") {
        OperationType::Traspaso
    } else {
        OperationType::Compra
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_generic_broker_csv_with_idempotent_hash() {
        let data = b"date,ticker,type,quantity,price,fee,currency\n2026-03-01,DEMO.ETF,buy,2,100.50,1.00,EUR\n";
        let a = parse_broker_csv(data, BrokerFormat::Generic).unwrap();
        let b = parse_broker_csv(data, BrokerFormat::Generic).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].import_hash, b[0].import_hash);
        assert_eq!(a[0].op_type, OperationType::Compra);
    }
}
