use std::collections::BTreeMap;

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
    pub name: String,
    pub isin: Option<String>,
    pub ticker: Option<String>,
    pub op_type: OperationType,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub fee: Decimal,
    pub currency: String,
    pub import_hash: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BrokerParseReport {
    pub ops: Vec<ImportedBrokerOp>,
    pub skipped: BTreeMap<String, usize>,
    pub errors: Vec<String>,
}

const BUY_WORDS: &[&str] = &[
    "buy",
    "compra",
    "kauf",
    "savings plan",
    "plan de inversion",
    "sparplan",
    "ejecucion",
];

const SELL_WORDS: &[&str] = &["sell", "venta", "verkauf"];

const SKIP_DIVIDEND_INTEREST: &[&str] = &["dividend", "dividendo", "interest", "interes", "zinsen"];

const SKIP_CASH_MOVEMENT: &[&str] = &[
    "deposit",
    "deposito",
    "withdrawal",
    "retirada",
    "transfer",
    "transferencia",
    "einzahlung",
    "auszahlung",
    "card",
    "tarjeta",
    "reward",
    "recompensa",
    "tax",
    "impuesto",
];

/// Strip common Spanish and German accents/diacritics for flexible header/value matching.
pub fn strip_accents(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'á' | 'à' | 'ä' | 'â' | 'Á' | 'À' | 'Ä' | 'Â' => out.push('a'),
            'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => out.push('e'),
            'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => out.push('i'),
            'ó' | 'ò' | 'ö' | 'ô' | 'Ó' | 'Ò' | 'Ö' | 'Ô' => out.push('o'),
            'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => out.push('u'),
            'ñ' | 'Ñ' => out.push('n'),
            'ç' | 'Ç' => out.push('c'),
            'ß' => out.push_str("ss"),
            other => out.push(other),
        }
    }
    out
}

/// Normalize a header or keyword cell: trim, strip accents, lowercase.
fn normalize_key(s: &str) -> String {
    strip_accents(s.trim()).to_lowercase()
}

/// Returns true if `s` looks like an ISIN (12 alphanumeric chars, first 2 ASCII letters).
pub fn looks_like_isin(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.len() != 12 {
        return false;
    }
    let bytes = trimmed.as_bytes();
    bytes[0].is_ascii_alphabetic()
        && bytes[1].is_ascii_alphabetic()
        && bytes[2..].iter().all(|b| b.is_ascii_alphanumeric())
}

/// Detect CSV delimiter by counting `;`, `,`, and `\t` in the first non-empty line.
pub fn detect_delimiter(text: &str) -> u8 {
    let Some(first) = text.lines().find(|l| !l.trim().is_empty()) else {
        return b',';
    };
    let semis = first.matches(';').count();
    let commas = first.matches(',').count();
    let tabs = first.matches('\t').count();
    if semis >= commas && semis >= tabs && semis > 0 {
        b';'
    } else if tabs > commas && tabs > semis {
        b'\t'
    } else {
        b','
    }
}

/// Auto-detect broker CSV format by inspecting the lowercased, accent-stripped header line.
pub fn detect_broker_format(bytes: &[u8]) -> BrokerFormat {
    let text = decode_text_auto(bytes);
    let Some(first) = text.lines().find(|l| !l.trim().is_empty()) else {
        return BrokerFormat::Generic;
    };
    let h = normalize_key(first);
    if h.contains("product") && h.contains("isin") && h.contains("order id") {
        return BrokerFormat::Degiro;
    }
    if h.contains("isin")
        && (h.contains("shares")
            || h.contains("anzahl")
            || h.contains("sparplan")
            || h.contains("tipo")
            || h.contains("titulos"))
    {
        return BrokerFormat::TradeRepublic;
    }
    if h.contains("symbol") && h.contains("quantity") && h.contains("t. price") {
        return BrokerFormat::Ibkr;
    }
    if h.contains("revolut") || (h.contains("ticker") && h.contains("price per share")) {
        return BrokerFormat::RevolutCsv;
    }
    if h.contains("myinvestor")
        || (h.contains("participaciones") && h.contains("valor liquidativo"))
    {
        return BrokerFormat::MyInvestor;
    }
    if h.contains("indexa") {
        return BrokerFormat::Indexa;
    }
    BrokerFormat::Generic
}

/// Parse a Trade Republic CSV export (ES / EN / DE headers, `;`/`,`/`\t` delimiter,
/// UTF-8 / UTF-8 BOM / Windows-1252).
pub fn parse_trade_republic_csv(bytes: &[u8]) -> Result<BrokerParseReport> {
    let text = decode_text_auto(bytes);
    let delimiter = detect_delimiter(&text);

    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers: Vec<String> = rdr.headers()?.iter().map(normalize_key).collect();

    let find_any = |candidates: &[&str]| -> Option<usize> {
        candidates
            .iter()
            .find_map(|c| headers.iter().position(|h| h == c))
    };

    let type_idx = find_any(&[
        "type",
        "tipo",
        "typ",
        "transaction type",
        "tipo de transaccion",
    ]);
    let date_idx = find_any(&[
        "date",
        "fecha",
        "datum",
        "time",
        "hora",
        "fecha operacion",
        "fecha valor",
    ])
    .ok_or_else(|| MidasError::Import("missing date column in Trade Republic CSV".to_string()))?;
    let ident_idx = find_any(&["isin", "symbol", "simbolo", "wkn", "identifier", "ticker"]);
    let name_idx = find_any(&[
        "name",
        "nombre",
        "note",
        "nota",
        "description",
        "descripcion",
        "instrument",
        "instrumento",
        "asset",
        "activo",
    ]);
    let qty_idx = find_any(&[
        "shares", "anzahl", "cantidad", "titulos", "quantity", "units", "qty",
    ]);
    let price_idx = find_any(&[
        "price",
        "precio",
        "preis",
        "kurs",
        "price per share",
        "precio por accion",
        "unit_price",
    ]);
    let fee_idx = find_any(&[
        "fee",
        "fees",
        "comision",
        "comisiones",
        "gebuhr",
        "gebuhren",
        "commission",
    ]);
    let value_idx = find_any(&["value", "valor", "wert", "amount", "importe", "total"]);
    let ccy_idx = find_any(&["currency", "divisa", "ccy"]);

    let mut report = BrokerParseReport::default();

    for (row_idx, res) in rdr.records().enumerate() {
        let row_num = row_idx + 2; // 1-based header is row 1
        let rec = match res {
            Ok(r) => r,
            Err(e) => {
                report.errors.push(format!("Fila {row_num}: {e}"));
                continue;
            }
        };

        let raw_date = rec.get(date_idx).unwrap_or("").trim();
        let raw_type = type_idx.and_then(|i| rec.get(i)).unwrap_or("").trim();
        let raw_ident = ident_idx.and_then(|i| rec.get(i)).unwrap_or("").trim();
        let raw_name = name_idx.and_then(|i| rec.get(i)).unwrap_or("").trim();

        if raw_date.is_empty() && raw_type.is_empty() && raw_ident.is_empty() {
            continue;
        }

        let norm_type = normalize_key(raw_type);
        let norm_name = normalize_key(raw_name);

        let op_type = if let Some(t) = classify_trade_republic_type(&norm_type) {
            t
        } else if let Some(skip_reason) = skip_reason_for(&norm_type).or_else(|| {
            if norm_type.is_empty() {
                skip_reason_for(&norm_name)
            } else {
                None
            }
        }) {
            *report.skipped.entry(skip_reason.to_string()).or_insert(0) += 1;
            continue;
        } else if !norm_type.is_empty() {
            *report
                .skipped
                .entry("tipo no soportado".to_string())
                .or_insert(0) += 1;
            continue;
        } else if let Some(t) = classify_trade_republic_type(&norm_name) {
            t
        } else {
            *report
                .skipped
                .entry("tipo no soportado".to_string())
                .or_insert(0) += 1;
            continue;
        };

        let date = match parse_date_strict(raw_date, DateFormat::Iso)
            .or_else(|_| parse_date_strict(raw_date, DateFormat::Dmy))
            .or_else(|_| parse_date_strict(raw_date, DateFormat::Mdy))
        {
            Ok(d) => d,
            Err(e) => {
                report
                    .errors
                    .push(format!("Fila {row_num}: fecha inválida '{raw_date}' ({e})"));
                continue;
            }
        };

        let raw_qty = qty_idx.and_then(|i| rec.get(i)).unwrap_or("").trim();
        let quantity = match parse_optional_decimal(raw_qty) {
            Ok(Some(q)) => q.abs(),
            Ok(None) => Decimal::ZERO,
            Err(e) => {
                report.errors.push(format!(
                    "Fila {row_num}: cantidad inválida '{raw_qty}' ({e})"
                ));
                continue;
            }
        };
        if quantity <= Decimal::ZERO {
            report
                .errors
                .push(format!("Fila {row_num}: cantidad vacía o cero"));
            continue;
        }

        let raw_price = price_idx.and_then(|i| rec.get(i)).unwrap_or("").trim();
        let raw_value = value_idx.and_then(|i| rec.get(i)).unwrap_or("").trim();
        let unit_price = match parse_optional_decimal(raw_price) {
            Ok(Some(p)) if p.abs() > Decimal::ZERO => p.abs(),
            Ok(_) => match parse_optional_decimal(raw_value) {
                Ok(Some(v)) => (v.abs() / quantity).round_dp(6),
                Ok(None) => Decimal::ZERO,
                Err(e) => {
                    report.errors.push(format!(
                        "Fila {row_num}: valor inválido '{raw_value}' ({e})"
                    ));
                    continue;
                }
            },
            Err(e) => {
                report.errors.push(format!(
                    "Fila {row_num}: precio inválido '{raw_price}' ({e})"
                ));
                continue;
            }
        };

        let raw_fee = fee_idx.and_then(|i| rec.get(i)).unwrap_or("").trim();
        let fee = match parse_optional_decimal(raw_fee) {
            Ok(Some(f)) => f.abs(),
            Ok(None) => Decimal::ZERO,
            Err(e) => {
                report.errors.push(format!(
                    "Fila {row_num}: comisión inválida '{raw_fee}' ({e})"
                ));
                continue;
            }
        };

        let currency = ccy_idx
            .and_then(|i| rec.get(i))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("EUR")
            .to_ascii_uppercase();

        let (isin, ticker) = split_identifier(raw_ident);
        let symbol = if !raw_ident.is_empty() {
            raw_ident.to_string()
        } else if !raw_name.is_empty() {
            raw_name.to_string()
        } else {
            report
                .errors
                .push(format!("Fila {row_num}: falta ISIN/ticker/nombre"));
            continue;
        };
        let name = if !raw_name.is_empty() {
            raw_name.to_string()
        } else {
            symbol.clone()
        };

        let hash = compute_import_hash(&[
            &format!("{:?}", BrokerFormat::TradeRepublic),
            &date.to_string(),
            &symbol,
            op_type.as_str(),
            &quantity.to_string(),
            &unit_price.to_string(),
            &fee.to_string(),
            &currency,
        ]);

        report.ops.push(ImportedBrokerOp {
            broker: BrokerFormat::TradeRepublic,
            date,
            symbol,
            name,
            isin,
            ticker,
            op_type,
            quantity,
            unit_price,
            fee,
            currency,
            import_hash: hash,
        });
    }

    Ok(report)
}

fn classify_trade_republic_type(norm: &str) -> Option<OperationType> {
    if BUY_WORDS.iter().any(|w| norm.contains(w)) {
        Some(OperationType::Compra)
    } else if SELL_WORDS.iter().any(|w| norm.contains(w)) {
        Some(OperationType::Venta)
    } else {
        None
    }
}

fn skip_reason_for(norm: &str) -> Option<&'static str> {
    if SKIP_DIVIDEND_INTEREST.iter().any(|w| norm.contains(w)) {
        Some("dividendo/interés")
    } else if SKIP_CASH_MOVEMENT.iter().any(|w| norm.contains(w)) {
        Some("movimiento de efectivo")
    } else {
        None
    }
}

fn split_identifier(raw: &str) -> (Option<String>, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        (None, None)
    } else if looks_like_isin(trimmed) {
        (Some(trimmed.to_ascii_uppercase()), None)
    } else {
        (None, Some(trimmed.to_string()))
    }
}

fn parse_optional_decimal(raw: &str) -> Result<Option<Decimal>> {
    let cleaned = raw.trim().replace(['€', '$', '£'], "").trim().to_string();
    if cleaned.is_empty() {
        return Ok(None);
    }
    parse_strict_decimal(&cleaned).map(Some)
}

/// Parse a broker CSV export for the supported broker formats.
/// Uses idempotent v4 SHA-256 `import_hash` keys.
pub fn parse_broker_csv(bytes: &[u8], broker: BrokerFormat) -> Result<Vec<ImportedBrokerOp>> {
    if broker == BrokerFormat::TradeRepublic {
        return Ok(parse_trade_republic_csv(bytes)?.ops);
    }

    let text = decode_text_auto(bytes);
    let delimiter = detect_delimiter(&text);

    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers: Vec<String> = rdr.headers()?.iter().map(normalize_key).collect();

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
    let name_idx = find_any(&["name", "nombre", "product", "instrument", "description"]);
    let type_idx = find_any(&["type", "action", "side", "tipo", "operation"]);
    let qty_idx = find_any(&["quantity", "qty", "shares", "cantidad", "amount", "vol"]);
    let price_idx = find_any(&[
        "price",
        "unit_price",
        "price per share",
        "precio",
        "avg_price",
    ]);
    let fee_idx = find_any(&["fee", "commission", "comision", "fees"]);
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
            .or_else(|_| parse_date_strict(raw_date, DateFormat::Dmy))
            .or_else(|_| parse_date_strict(raw_date, DateFormat::Mdy))?;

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

        let (isin, ticker) = split_identifier(&symbol);
        let name = name_idx
            .and_then(|i| rec.get(i))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| symbol.clone());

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
            name,
            isin,
            ticker,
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
    let lower = normalize_key(raw);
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
    use std::str::FromStr;

    #[test]
    fn parses_generic_broker_csv_with_idempotent_hash() {
        let data = b"date,ticker,type,quantity,price,fee,currency\n2026-03-01,DEMO.ETF,buy,2,100.50,1.00,EUR\n";
        let a = parse_broker_csv(data, BrokerFormat::Generic).unwrap();
        let b = parse_broker_csv(data, BrokerFormat::Generic).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].import_hash, b[0].import_hash);
        assert_eq!(a[0].op_type, OperationType::Compra);
        assert_eq!(a[0].ticker.as_deref(), Some("DEMO.ETF"));
        assert_eq!(a[0].isin, None);
    }

    #[test]
    fn strip_accents_and_isin_and_delimiter() {
        assert_eq!(
            strip_accents("Comisión Español Straße"),
            "Comision Espanol Strasse"
        );
        assert!(looks_like_isin("IE00BK5BQT80"));
        assert!(!looks_like_isin("DEMO.ETF"));
        assert!(!looks_like_isin("1200BK5BQT80"));
        assert_eq!(detect_delimiter("a;b;c\n1;2;3"), b';');
        assert_eq!(detect_delimiter("a\tb\tc\n1\t2\t3"), b'\t');
        assert_eq!(detect_delimiter("a,b,c\n1,2,3"), b',');
    }

    #[test]
    fn parses_trade_republic_es_semicolon_csv() {
        let csv = "\
Fecha;Tipo;ISIN;Descripción;Títulos;Precio;Valor;Comisión;Divisa
2026-01-15;Plan de inversión;IE00BK5BQT80;Vanguard FTSE All-World;2,5;;250,00;0,00;EUR
2026-02-01;Venta;US0378331005;Apple Inc.;-1;180,00;-180,00;1,00;EUR
2026-02-10;Dividendo;IE00BK5BQT80;Vanguard Dividend;0;;12,34;0,00;EUR
2026-02-12;Depósito;;Transferencia bancaria;;;500,00;;EUR
";
        assert_eq!(
            detect_broker_format(csv.as_bytes()),
            BrokerFormat::TradeRepublic
        );

        let report_a = parse_trade_republic_csv(csv.as_bytes()).unwrap();
        let report_b = parse_trade_republic_csv(csv.as_bytes()).unwrap();

        assert_eq!(report_a.ops.len(), 2);
        assert!(
            report_a.errors.is_empty(),
            "unexpected errors: {:?}",
            report_a.errors
        );
        assert_eq!(report_a.skipped.get("dividendo/interés"), Some(&1));
        assert_eq!(report_a.skipped.get("movimiento de efectivo"), Some(&1));

        // Savings plan buy with derived unit_price = 250 / 2.5 = 100
        let buy = &report_a.ops[0];
        assert_eq!(buy.op_type, OperationType::Compra);
        assert_eq!(buy.isin.as_deref(), Some("IE00BK5BQT80"));
        assert_eq!(buy.ticker, None);
        assert_eq!(buy.name, "Vanguard FTSE All-World");
        assert_eq!(buy.quantity, Decimal::from_str("2.5").unwrap());
        assert_eq!(buy.unit_price, Decimal::from(100));
        assert_eq!(buy.currency, "EUR");
        assert_eq!(buy.import_hash, report_b.ops[0].import_hash);

        // Sell with negative quantity converted via abs()
        let sell = &report_a.ops[1];
        assert_eq!(sell.op_type, OperationType::Venta);
        assert_eq!(sell.quantity, Decimal::from(1));
        assert_eq!(sell.unit_price, Decimal::from(180));
        assert_eq!(sell.fee, Decimal::from(1));
        assert_eq!(sell.import_hash, report_b.ops[1].import_hash);

        // parse_broker_csv delegates TradeRepublic
        let delegated = parse_broker_csv(csv.as_bytes(), BrokerFormat::TradeRepublic).unwrap();
        assert_eq!(delegated.len(), 2);
        assert_eq!(delegated[0].import_hash, buy.import_hash);
    }

    #[test]
    fn parses_trade_republic_de_and_en_headers() {
        let de_csv = "\
Datum;Typ;ISIN;Instrument;Anzahl;Kurs;Gebühren;Wert;Currency
15.03.2026;Sparplan;IE00B4L5Y983;iShares Core MSCI World;3;90,00;1,00;270,00;EUR
16.03.2026;Zinsen;;Tagesgeld;;;5,20;;EUR
";
        assert_eq!(
            detect_broker_format(de_csv.as_bytes()),
            BrokerFormat::TradeRepublic
        );
        let report = parse_trade_republic_csv(de_csv.as_bytes()).unwrap();
        assert_eq!(report.ops.len(), 1);
        assert_eq!(
            report.ops[0].date,
            NaiveDate::from_ymd_opt(2026, 3, 15).unwrap()
        );
        assert_eq!(report.ops[0].op_type, OperationType::Compra);
        assert_eq!(report.ops[0].fee, Decimal::from(1));
        assert_eq!(report.skipped.get("dividendo/interés"), Some(&1));

        let en_csv = "\
Date,Type,ISIN,Name,Shares,Price,Fee,Currency
2026-04-01,Buy,IE00BK5BQT80,Vanguard All-World,1.5,110.00,0,EUR
2026-04-02,Deposit,,,0,0,0,EUR
";
        assert_eq!(
            detect_broker_format(en_csv.as_bytes()),
            BrokerFormat::TradeRepublic
        );
        let report_en = parse_trade_republic_csv(en_csv.as_bytes()).unwrap();
        assert_eq!(report_en.ops.len(), 1);
        assert_eq!(report_en.skipped.get("movimiento de efectivo"), Some(&1));
    }
}
