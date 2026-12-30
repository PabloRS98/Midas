use lopdf::Document;
use regex::Regex;

use crate::decimal_ext::parse_strict_decimal;
use crate::importers::brokers::{BrokerFormat, ImportedBrokerOp};
use crate::importers::{DateFormat, compute_import_hash, parse_date_strict};
use crate::models::OperationType;
use crate::{MidasError, Result};

/// Extract text from a PDF using pure-Rust `lopdf` and parse Revolut investment statement lines.
pub fn parse_revolut_pdf_bytes(bytes: &[u8]) -> Result<Vec<ImportedBrokerOp>> {
    let doc = Document::load_mem(bytes)
        .map_err(|e| MidasError::Import(format!("failed to parse PDF with lopdf: {e}")))?;

    let mut full_text = String::new();
    let pages = doc.get_pages();
    for page_num in pages.keys() {
        if let Ok(text) = doc.extract_text(&[*page_num]) {
            full_text.push_str(&text);
            full_text.push('\n');
        }
    }

    Ok(parse_revolut_statement_text(&full_text))
}

/// Parse extracted text lines from a Revolut PDF investment statement.
pub fn parse_revolut_statement_text(text: &str) -> Vec<ImportedBrokerOp> {
    let re = Regex::new(
        r"(?i)(\d{4}-\d{2}-\d{2})\s+([A-Z0-9._-]{1,12})\s+(BUY|SELL|DIVIDEND)\s+([\d.,]+)\s+([\d.,]+)\s+([A-Z]{3})",
    )
    .expect("valid revolut pdf regex");

    let mut out = Vec::new();
    for cap in re.captures_iter(text) {
        let Ok(date) = parse_date_strict(&cap[1], DateFormat::Iso) else {
            continue;
        };
        let symbol = cap[2].to_string();
        let op_type = match cap[3].to_ascii_uppercase().as_str() {
            "SELL" => OperationType::Venta,
            "DIVIDEND" => OperationType::Dividendo,
            _ => OperationType::Compra,
        };
        let Ok(quantity) = parse_strict_decimal(&cap[4]) else {
            continue;
        };
        let Ok(unit_price) = parse_strict_decimal(&cap[5]) else {
            continue;
        };
        let currency = cap[6].to_ascii_uppercase();
        let hash = compute_import_hash(&[
            "revolut_pdf",
            &date.to_string(),
            &symbol,
            op_type.as_str(),
            &quantity.to_string(),
            &unit_price.to_string(),
            &currency,
        ]);
        out.push(ImportedBrokerOp {
            broker: BrokerFormat::RevolutPdf,
            date,
            name: symbol.clone(),
            isin: None,
            ticker: Some(symbol.clone()),
            symbol,
            op_type,
            quantity,
            unit_price,
            fee: rust_decimal::Decimal::ZERO,
            currency,
            import_hash: hash,
        });
    }
    out
}
