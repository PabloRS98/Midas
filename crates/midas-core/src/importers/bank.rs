use chrono::NaiveDate;
use quick_xml::Reader;
use quick_xml::events::Event;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::parse_strict_decimal;
use crate::importers::{
    DateFormat, compute_import_hash, decode_text_auto, infer_date_format, parse_date_strict,
};
use crate::{MidasError, Result};

/// Normalized bank transaction produced by any bank importer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedBankTx {
    pub date: NaiveDate,
    pub amount: Decimal,
    pub currency: String,
    pub description: String,
    pub import_hash: String,
}

/// Saveable CSV bank import profile (including built-in bank presets).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BankImportProfile {
    pub name: String,
    pub delimiter: u8,
    pub date_format: DateFormat,
    pub date_col: String,
    pub amount_col: String,
    pub desc_col: String,
    pub currency_col: Option<String>,
    pub skip_rows: usize,
}

/// Built-in presets for popular European/Spanish banks and neobanks.
pub fn preset_profiles() -> Vec<BankImportProfile> {
    vec![
        BankImportProfile {
            name: "ING".to_string(),
            delimiter: b';',
            date_format: DateFormat::Dmy,
            date_col: "F. VALOR".to_string(),
            amount_col: "IMPORTE".to_string(),
            desc_col: "DESCRIPCIÓN".to_string(),
            currency_col: None,
            skip_rows: 0,
        },
        BankImportProfile {
            name: "BBVA".to_string(),
            delimiter: b';',
            date_format: DateFormat::Dmy,
            date_col: "Fecha".to_string(),
            amount_col: "Importe".to_string(),
            desc_col: "Concepto".to_string(),
            currency_col: Some("Divisa".to_string()),
            skip_rows: 0,
        },
        BankImportProfile {
            name: "Santander".to_string(),
            delimiter: b';',
            date_format: DateFormat::Dmy,
            date_col: "FECHA OPERACIÓN".to_string(),
            amount_col: "IMPORTE EUR".to_string(),
            desc_col: "CONCEPTO".to_string(),
            currency_col: None,
            skip_rows: 0,
        },
        BankImportProfile {
            name: "CaixaBank".to_string(),
            delimiter: b';',
            date_format: DateFormat::Dmy,
            date_col: "Fecha".to_string(),
            amount_col: "Importe".to_string(),
            desc_col: "Concepto".to_string(),
            currency_col: None,
            skip_rows: 0,
        },
        BankImportProfile {
            name: "Sabadell".to_string(),
            delimiter: b';',
            date_format: DateFormat::Dmy,
            date_col: "F. Operativa".to_string(),
            amount_col: "Importe".to_string(),
            desc_col: "Concepto".to_string(),
            currency_col: None,
            skip_rows: 0,
        },
        BankImportProfile {
            name: "Revolut".to_string(),
            delimiter: b',',
            date_format: DateFormat::Iso,
            date_col: "Started Date".to_string(),
            amount_col: "Amount".to_string(),
            desc_col: "Description".to_string(),
            currency_col: Some("Currency".to_string()),
            skip_rows: 0,
        },
        BankImportProfile {
            name: "N26".to_string(),
            delimiter: b',',
            date_format: DateFormat::Iso,
            date_col: "Date".to_string(),
            amount_col: "Amount (EUR)".to_string(),
            desc_col: "Payee".to_string(),
            currency_col: None,
            skip_rows: 0,
        },
        BankImportProfile {
            name: "Wise".to_string(),
            delimiter: b',',
            date_format: DateFormat::Dmy,
            date_col: "Date".to_string(),
            amount_col: "Amount".to_string(),
            desc_col: "Description".to_string(),
            currency_col: Some("Currency".to_string()),
            skip_rows: 0,
        },
    ]
}

/// Preview/parse a bank CSV using a `BankImportProfile`.
pub fn parse_bank_csv(
    bytes: &[u8],
    profile: &BankImportProfile,
    default_currency: &str,
) -> Result<Vec<ImportedBankTx>> {
    let text = decode_text_auto(bytes);
    let body: String = text
        .lines()
        .skip(profile.skip_rows)
        .collect::<Vec<_>>()
        .join("\n");

    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(profile.delimiter)
        .flexible(true)
        .from_reader(body.as_bytes());

    let headers = rdr.headers()?.clone();
    let find_idx = |name: &str| -> Option<usize> {
        headers
            .iter()
            .position(|h| h.trim().eq_ignore_ascii_case(name.trim()))
    };

    let date_idx = find_idx(&profile.date_col)
        .ok_or_else(|| MidasError::Import(format!("missing date column '{}'", profile.date_col)))?;
    let amt_idx = find_idx(&profile.amount_col).ok_or_else(|| {
        MidasError::Import(format!("missing amount column '{}'", profile.amount_col))
    })?;
    let desc_idx = find_idx(&profile.desc_col).ok_or_else(|| {
        MidasError::Import(format!("missing description column '{}'", profile.desc_col))
    })?;
    let ccy_idx = profile.currency_col.as_deref().and_then(find_idx);

    let mut records = Vec::new();
    for res in rdr.records() {
        records.push(res?);
    }

    let resolved_fmt = if profile.date_format == DateFormat::Auto {
        let samples: Vec<&str> = records.iter().filter_map(|r| r.get(date_idx)).collect();
        infer_date_format(&samples)?
    } else {
        profile.date_format
    };

    let mut out = Vec::new();
    for (row_num, rec) in records.iter().enumerate() {
        let raw_date = rec.get(date_idx).unwrap_or("").trim();
        let raw_amt = rec.get(amt_idx).unwrap_or("").trim();
        if raw_date.is_empty() && raw_amt.is_empty() {
            continue;
        }
        let date = parse_date_strict(raw_date, resolved_fmt)?;
        let amount = parse_strict_decimal(raw_amt)?;
        let desc = rec.get(desc_idx).unwrap_or("").trim().to_string();
        let ccy = ccy_idx
            .and_then(|i| rec.get(i))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_currency)
            .to_ascii_uppercase();
        let hash = compute_import_hash(&[
            &profile.name,
            &date.to_string(),
            &amount.to_string(),
            &ccy,
            &desc,
            &row_num.to_string(),
        ]);
        out.push(ImportedBankTx {
            date,
            amount,
            currency: ccy,
            description: desc,
            import_hash: hash,
        });
    }
    Ok(out)
}

/// Parse QIF (Quicken Interchange Format) transactions.
pub fn parse_qif(content: &str, default_currency: &str) -> Result<Vec<ImportedBankTx>> {
    let mut out = Vec::new();
    let mut cur_date: Option<NaiveDate> = None;
    let mut cur_amount: Option<Decimal> = None;
    let mut cur_desc = String::new();

    for line in content.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with("!Type") {
            continue;
        }
        if l == "^" {
            if let (Some(date), Some(amount)) = (cur_date.take(), cur_amount.take()) {
                let desc = std::mem::take(&mut cur_desc);
                let hash =
                    compute_import_hash(&["qif", &date.to_string(), &amount.to_string(), &desc]);
                out.push(ImportedBankTx {
                    date,
                    amount,
                    currency: default_currency.to_string(),
                    description: desc,
                    import_hash: hash,
                });
            } else {
                cur_desc.clear();
            }
            continue;
        }
        let (code, val) = l.split_at(1);
        match code {
            "D" => {
                cur_date = parse_date_strict(val, DateFormat::Dmy)
                    .ok()
                    .or_else(|| parse_date_strict(val, DateFormat::Mdy).ok())
                    .or_else(|| parse_date_strict(val, DateFormat::Iso).ok())
            }
            "T" => cur_amount = parse_strict_decimal(val).ok(),
            "P" | "M" => {
                if !cur_desc.is_empty() {
                    cur_desc.push(' ');
                }
                cur_desc.push_str(val.trim());
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Parse OFX / QFX (SGML/XML tag subset: `<STMTTRN>` blocks).
pub fn parse_ofx(content: &str, default_currency: &str) -> Result<Vec<ImportedBankTx>> {
    let mut out = Vec::new();
    for block in content.split("<STMTTRN>").skip(1) {
        let end = block.find("</STMTTRN>").unwrap_or(block.len());
        let body = &block[..end];
        let date_raw = extract_ofx_tag(body, "DTPOSTED").unwrap_or_default();
        let amt_raw = extract_ofx_tag(body, "TRNAMT").unwrap_or_default();
        if date_raw.len() < 8 || amt_raw.is_empty() {
            continue;
        }
        let ymd = &date_raw[..8];
        let date = NaiveDate::parse_from_str(ymd, "%Y%m%d")
            .map_err(|e| MidasError::Import(format!("invalid OFX date '{date_raw}': {e}")))?;
        let amount = parse_strict_decimal(&amt_raw)?;
        let name = extract_ofx_tag(body, "NAME").unwrap_or_default();
        let memo = extract_ofx_tag(body, "MEMO").unwrap_or_default();
        let desc = if memo.is_empty() {
            name
        } else if name.is_empty() {
            memo
        } else {
            format!("{name} - {memo}")
        };
        let fitid = extract_ofx_tag(body, "FITID").unwrap_or_default();
        let hash =
            compute_import_hash(&["ofx", &fitid, &date.to_string(), &amount.to_string(), &desc]);
        out.push(ImportedBankTx {
            date,
            amount,
            currency: default_currency.to_string(),
            description: desc,
            import_hash: hash,
        });
    }
    Ok(out)
}

fn extract_ofx_tag(block: &str, tag: &str) -> Option<String> {
    let needle = format!("<{tag}>");
    let start = block.find(&needle)? + needle.len();
    let rest = &block[start..];
    let end = rest.find(['<', '\r', '\n']).unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
}

/// Parse Spanish **Norma 43 (AEB)** fixed-width bank statement files (record types `22` and `23`).
pub fn parse_norma43(content: &str, default_currency: &str) -> Result<Vec<ImportedBankTx>> {
    let mut out: Vec<ImportedBankTx> = Vec::new();
    for line in content.lines() {
        if line.len() < 42 {
            continue;
        }
        match &line[..2] {
            "22" => {
                // Record 22: positions 11..16 = operation date YYMMDD, 28..29 = D/H, 29..42 = amount (cents)
                let yy_mm_dd = &line[10..16];
                let date =
                    NaiveDate::parse_from_str(&format!("20{yy_mm_dd}"), "%Y%m%d").map_err(|e| {
                        MidasError::Import(format!("invalid Norma43 date '{yy_mm_dd}': {e}"))
                    })?;
                let sign = if &line[27..28] == "1" {
                    Decimal::from(-1)
                } else {
                    Decimal::ONE
                };
                let cents_str = line[28..42].trim();
                let cents: i64 = cents_str.parse().map_err(|e| {
                    MidasError::Import(format!("invalid Norma43 amount '{cents_str}': {e}"))
                })?;
                let amount = (Decimal::from(cents) / Decimal::from(100)) * sign;
                let desc = line.get(52..).unwrap_or("").trim().to_string();
                let hash =
                    compute_import_hash(&["n43", &date.to_string(), &amount.to_string(), &desc]);
                out.push(ImportedBankTx {
                    date,
                    amount,
                    currency: default_currency.to_string(),
                    description: desc,
                    import_hash: hash,
                });
            }
            "23" => {
                // Record 23: supplementary concept lines attached to last record 22.
                if let Some(last) = out.last_mut() {
                    let extra = line.get(4..).unwrap_or("").trim();
                    if !extra.is_empty() {
                        if !last.description.is_empty() {
                            last.description.push(' ');
                        }
                        last.description.push_str(extra);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Parse ISO 20022 **CAMT.053 XML** bank statement (`<Ntry>` entries).
pub fn parse_camt053(xml: &str, default_currency: &str) -> Result<Vec<ImportedBankTx>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut out = Vec::new();

    let mut in_ntry = false;
    let mut cur_tag = String::new();
    let mut amount_str = String::new();
    let mut ccy = default_currency.to_string();
    let mut cdt_dbt = String::new();
    let mut date_str = String::new();
    let mut desc = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if name == "Ntry" {
                    in_ntry = true;
                    amount_str.clear();
                    ccy = default_currency.to_string();
                    cdt_dbt.clear();
                    date_str.clear();
                    desc.clear();
                } else if in_ntry {
                    if name == "Amt" {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"Ccy" {
                                ccy = String::from_utf8_lossy(&attr.value).to_string();
                            }
                        }
                    }
                    cur_tag = name;
                }
            }
            Ok(Event::Text(e)) if in_ntry => {
                let txt = e.unescape().unwrap_or_default().to_string();
                match cur_tag.as_str() {
                    "Amt" => amount_str = txt,
                    "CdtDbtInd" => cdt_dbt = txt,
                    "Dt" if date_str.is_empty() => date_str = txt,
                    "Ustrd" | "AddtlNtryInf" => {
                        if !desc.is_empty() {
                            desc.push(' ');
                        }
                        desc.push_str(&txt);
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if name == "Ntry" && in_ntry {
                    in_ntry = false;
                    if !amount_str.is_empty() && !date_str.is_empty() {
                        let mut amt = parse_strict_decimal(&amount_str)?;
                        if cdt_dbt.eq_ignore_ascii_case("DBIT") {
                            amt = -amt.abs();
                        }
                        let date = parse_date_strict(&date_str, DateFormat::Iso)?;
                        let hash = compute_import_hash(&[
                            "camt053",
                            &date.to_string(),
                            &amt.to_string(),
                            &ccy,
                            &desc,
                        ]);
                        out.push(ImportedBankTx {
                            date,
                            amount: amt,
                            currency: ccy.clone(),
                            description: desc.clone(),
                            import_hash: hash,
                        });
                    }
                }
                cur_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(MidasError::Import(format!("CAMT.053 XML error: {e}"))),
            _ => {}
        }
        buf.clear();
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_count_and_csv_parsing() {
        let presets = preset_profiles();
        assert_eq!(presets.len(), 8);
        let revolut = presets.into_iter().find(|p| p.name == "Revolut").unwrap();
        let data = b"Started Date,Amount,Description,Currency\n2026-04-01,-18.50,Grocery,EUR\n";
        let txs = parse_bank_csv(data, &revolut, "EUR").unwrap();
        assert_eq!(txs.len(), 1);
        assert_eq!(txs[0].amount, "-18.50".parse::<Decimal>().unwrap());
    }

    #[test]
    fn ofx_qif_and_camt053_parse() {
        let qif = "!Type:Bank\nD01/04/2026\nT-25.00\nPCoffee\n^\n";
        assert_eq!(parse_qif(qif, "EUR").unwrap().len(), 1);

        let ofx = "<STMTTRN><DTPOSTED>20260401<TRNAMT>-10.50<NAME>Shop<FITID>123</STMTTRN>";
        assert_eq!(parse_ofx(ofx, "EUR").unwrap().len(), 1);

        let camt = r#"<Document><BkToCstmrStmt><Stmt><Ntry><Amt Ccy="EUR">42.00</Amt><CdtDbtInd>DBIT</CdtDbtInd><BookgDt><Dt>2026-04-01</Dt></BookgDt><AddtlNtryInf>Test</AddtlNtryInf></Ntry></Stmt></BkToCstmrStmt></Document>"#;
        let c = parse_camt053(camt, "EUR").unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].amount, "-42.00".parse::<Decimal>().unwrap());
    }
}
