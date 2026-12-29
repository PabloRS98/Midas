pub mod bank;
pub mod brokers;
pub mod evidence;
pub mod revolut_pdf;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{MidasError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateFormat {
    Auto,
    Dmy,
    Mdy,
    Iso,
}

/// Decode raw bytes as UTF-8 (stripping UTF-8 BOM if present), falling back to Windows-1252.
pub fn decode_text_auto(bytes: &[u8]) -> String {
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(stripped) {
        return s.to_string();
    }
    // Lightweight CP1252 decoding for Spanish/European bank exports.
    let mut out = String::with_capacity(stripped.len());
    for &b in stripped {
        let ch = match b {
            0x00..=0x7F => b as char,
            0x80 => '€',
            0x82 => '‚',
            0x84 => '„',
            0x85 => '…',
            0x91 => '‘',
            0x92 => '’',
            0x93 => '“',
            0x94 => '”',
            0x95 => '•',
            0x96 => '–',
            0x97 => '—',
            0xA0..=0xFF => b as char,
            _ => '\u{FFFD}',
        };
        out.push(ch);
    }
    out
}

/// Two-pass date parser supporting `DMY`, `MDY`, `ISO`, and `Auto`.
/// In `Auto` mode, rejects ambiguous dates like `"03/04/2026"` where neither part exceeds 12
/// unless resolved via column-level inference (`infer_date_format`).
pub fn infer_date_format(samples: &[&str]) -> Result<DateFormat> {
    let mut has_iso = false;
    let mut must_be_dmy = false;
    let mut must_be_mdy = false;

    for raw in samples {
        let s = raw.trim().split(['T', ' ']).next().unwrap_or("");
        if s.is_empty() {
            continue;
        }
        if s.len() >= 10 && s.as_bytes().get(4) == Some(&b'-') && s.as_bytes().get(7) == Some(&b'-')
        {
            has_iso = true;
            continue;
        }
        let sep = if s.contains('/') {
            '/'
        } else if s.contains('-') {
            '-'
        } else if s.contains('.') {
            '.'
        } else {
            continue;
        };
        let parts: Vec<&str> = s.split(sep).collect();
        if parts.len() == 3 {
            let p0: u32 = parts[0].parse().unwrap_or(0);
            let p1: u32 = parts[1].parse().unwrap_or(0);
            if parts[0].len() == 4 {
                has_iso = true;
            } else if p0 > 12 && p1 <= 12 {
                must_be_dmy = true;
            } else if p1 > 12 && p0 <= 12 {
                must_be_mdy = true;
            }
        }
    }

    if must_be_dmy && must_be_mdy {
        return Err(MidasError::Import(
            "conflicting DMY and MDY dates in file".to_string(),
        ));
    }
    if has_iso && !must_be_dmy && !must_be_mdy {
        return Ok(DateFormat::Iso);
    }
    if must_be_dmy {
        return Ok(DateFormat::Dmy);
    }
    if must_be_mdy {
        return Ok(DateFormat::Mdy);
    }
    Err(MidasError::Import(
        "ambiguous date format in auto mode; specify DMY, MDY, or ISO".to_string(),
    ))
}

/// Parse a single date string under the specified `DateFormat`.
pub fn parse_date_strict(raw: &str, fmt: DateFormat) -> Result<NaiveDate> {
    let s = raw.trim().split(['T', ' ']).next().unwrap_or("");
    if s.is_empty() {
        return Err(MidasError::Import("empty date".to_string()));
    }

    let resolved = match fmt {
        DateFormat::Auto => {
            // Only unambiguous single-value dates allowed in Auto mode.
            if s.len() >= 10 && s.as_bytes().get(4) == Some(&b'-') {
                DateFormat::Iso
            } else {
                infer_date_format(&[s])?
            }
        }
        other => other,
    };

    let normalized = s.replace(['.', '-'], "/");
    match resolved {
        DateFormat::Iso => NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .or_else(|_| NaiveDate::parse_from_str(&normalized, "%Y/%m/%d"))
            .map_err(|e| MidasError::Import(format!("invalid ISO date '{raw}': {e}"))),
        DateFormat::Dmy => NaiveDate::parse_from_str(&normalized, "%d/%m/%Y")
            .map_err(|e| MidasError::Import(format!("invalid DMY date '{raw}': {e}"))),
        DateFormat::Mdy => NaiveDate::parse_from_str(&normalized, "%m/%d/%Y")
            .map_err(|e| MidasError::Import(format!("invalid MDY date '{raw}': {e}"))),
        DateFormat::Auto => unreachable!(),
    }
}

/// Compute an idempotent SHA-256 import hash (v4 normalized key).
pub fn compute_import_hash(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"midas-v4|");
    for part in parts {
        hasher.update(part.trim().to_ascii_lowercase().as_bytes());
        hasher.update(b"|");
    }
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_pass_date_parser_and_auto_ambiguity() {
        assert!(infer_date_format(&["03/04/2026"]).is_err());
        assert_eq!(
            infer_date_format(&["03/04/2026", "25/04/2026"]).unwrap(),
            DateFormat::Dmy
        );
        assert_eq!(
            infer_date_format(&["03/04/2026", "04/25/2026"]).unwrap(),
            DateFormat::Mdy
        );
        assert_eq!(infer_date_format(&["2026-04-03"]).unwrap(), DateFormat::Iso);
        assert_eq!(
            parse_date_strict("25/04/2026", DateFormat::Dmy).unwrap(),
            NaiveDate::from_ymd_opt(2026, 4, 25).unwrap()
        );
    }

    #[test]
    fn decodes_utf8_bom_and_cp1252() {
        let bom = b"\xEF\xBB\xBFHola \xE2\x82\xAC";
        assert_eq!(decode_text_auto(bom), "Hola €");
        let cp1252 = b"Cafe \x80";
        assert_eq!(decode_text_auto(cp1252), "Cafe €");
    }
}
