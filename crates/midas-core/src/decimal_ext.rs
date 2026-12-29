use std::str::FromStr;

use rusqlite::types::ValueRef;
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use rust_decimal::{Decimal, RoundingStrategy};

use crate::{MidasError, Result};

/// Round a decimal to `dp` decimal places using standard half-up rounding
/// (appropriate for financial reporting).
pub fn round_dp(value: Decimal, dp: u32) -> Decimal {
    value.round_dp_with_strategy(dp, RoundingStrategy::MidpointAwayFromZero)
}

/// Round to 2 decimal places (monetary amounts).
pub fn round_money(value: Decimal) -> Decimal {
    round_dp(value, 2)
}

/// Strict `Decimal` parser rejecting NaN, Inf, scientific notation ambiguity,
/// empty strings, and mixed/ambiguous thousand/decimal separators.
///
/// Supported unambiguous formats:
/// - `"1234.56"` / `"-1234.56"` / `"+1234.56"`
/// - `"1234,56"` (single comma, no dot, 1-2 or >3 fractional digits)
/// - `"1.234,56"` (European: dot thousands, comma decimal)
/// - `"1,234.56"` (US/UK: comma thousands, dot decimal)
/// - `"1.234.567,89"` (European multiple dot thousands)
/// - `"1,234,567.89"` (US multiple comma thousands)
/// - `"1 234,56"` / `"1\u{00a0}234,56"` (space/NBSP thousands)
///
/// Rejected as ambiguous:
/// - `"1,234"` (single comma followed by exactly 3 digits — could be 1.234 or 1234)
/// - `"1.234"` when ambiguous? Wait: standard machine format `1.234` (3 dp qty) IS valid
///   in JSON/DB/ISO, so single dot is always decimal UNLESS repeated (`1.234.567`).
/// - `"NaN"`, `"inf"`, `"-inf"`, `"Infinity"`, `""`.
pub fn parse_strict_decimal(raw: &str) -> Result<Decimal> {
    let trimmed = raw
        .trim()
        .replace(['\u{00a0}', '\u{202f}', ' ', '_'], "")
        .replace('−', "-");
    if trimmed.is_empty() {
        return Err(MidasError::DecimalParse("empty value".to_string()));
    }

    // Strip common trailing/leading currency symbols safely.
    let stripped = trimmed
        .trim_matches(|c: char| matches!(c, '€' | '$' | '£' | '¥' | '₿'))
        .trim();
    if stripped.is_empty() {
        return Err(MidasError::DecimalParse(format!(
            "no digits in value '{raw}'"
        )));
    }

    let lower = stripped.to_ascii_lowercase();
    if lower.contains("nan") || lower.contains("inf") || lower.contains('e') {
        return Err(MidasError::DecimalParse(format!(
            "non-finite or scientific notation rejected: '{raw}'"
        )));
    }

    let (sign, unsigned) = if let Some(rest) = stripped.strip_prefix('-') {
        ("-", rest)
    } else if let Some(rest) = stripped.strip_prefix('+') {
        ("", rest)
    } else {
        ("", stripped)
    };

    if unsigned.is_empty()
        || !unsigned
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
    {
        return Err(MidasError::DecimalParse(format!(
            "invalid characters in decimal '{raw}'"
        )));
    }

    let dots = unsigned.matches('.').count();
    let commas = unsigned.matches(',').count();

    let normalized = match (dots, commas) {
        (0, 0) => unsigned.to_string(),
        (1, 0) => unsigned.to_string(),
        (0, 1) => {
            let parts: Vec<&str> = unsigned.split(',').collect();
            if parts[1].is_empty() {
                return Err(MidasError::DecimalParse(format!(
                    "trailing comma in '{raw}'"
                )));
            }
            if parts[1].len() == 3 && parts[0].len() <= 3 && !parts[0].starts_with('0') {
                return Err(MidasError::DecimalParse(format!(
                    "ambiguous separator in '{raw}'"
                )));
            }
            format!("{}.{}", parts[0], parts[1])
        }
        (d, c) if d > 0 && c > 0 => {
            let last_dot = unsigned.rfind('.').unwrap();
            let last_comma = unsigned.rfind(',').unwrap();
            if last_comma > last_dot {
                // European: 1.234.567,89
                let (int_part, frac_part) = unsigned.split_at(last_comma);
                let frac = &frac_part[1..];
                if int_part.contains(',')
                    || !valid_thousands_groups(int_part, '.')
                    || frac.is_empty()
                {
                    return Err(MidasError::DecimalParse(format!(
                        "invalid European grouped format '{raw}'"
                    )));
                }
                format!("{}.{}", int_part.replace('.', ""), frac)
            } else {
                // US: 1,234,567.89
                let (int_part, frac_part) = unsigned.split_at(last_dot);
                let frac = &frac_part[1..];
                if int_part.contains('.')
                    || !valid_thousands_groups(int_part, ',')
                    || frac.is_empty()
                {
                    return Err(MidasError::DecimalParse(format!(
                        "invalid US grouped format '{raw}'"
                    )));
                }
                format!("{}.{}", int_part.replace(',', ""), frac)
            }
        }
        (d, 0) if d > 1 => {
            if !valid_thousands_groups(unsigned, '.') {
                return Err(MidasError::DecimalParse(format!(
                    "invalid dot-grouped integer '{raw}'"
                )));
            }
            unsigned.replace('.', "")
        }
        (0, c) if c > 1 => {
            if !valid_thousands_groups(unsigned, ',') {
                return Err(MidasError::DecimalParse(format!(
                    "invalid comma-grouped integer '{raw}'"
                )));
            }
            unsigned.replace(',', "")
        }
        _ => {
            return Err(MidasError::DecimalParse(format!(
                "unparseable decimal '{raw}'"
            )));
        }
    };

    let full = format!("{sign}{normalized}");
    Decimal::from_str(&full)
        .map_err(|e| MidasError::DecimalParse(format!("failed parsing '{raw}': {e}")))
}

fn valid_thousands_groups(s: &str, sep: char) -> bool {
    let mut parts = s.split(sep);
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || first.len() > 3 || !first.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    for p in parts {
        if p.len() != 3 || !p.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    true
}

/// Convert a SQLite column value (INTEGER, REAL, or TEXT) into a `Decimal`.
pub fn sqlite_value_to_decimal(val: ValueRef<'_>) -> Result<Decimal> {
    match val {
        ValueRef::Integer(i) => Ok(Decimal::from(i)),
        ValueRef::Real(f) => {
            if !f.is_finite() {
                return Err(MidasError::DecimalParse(format!(
                    "non-finite sqlite float: {f}"
                )));
            }
            // Format via shortest round-trip representation to avoid binary float artifacts.
            let s = format!("{f}");
            Decimal::from_str(&s).or_else(|_| {
                Decimal::from_f64(f).ok_or_else(|| {
                    MidasError::DecimalParse(format!("cannot convert float {f} to Decimal"))
                })
            })
        }
        ValueRef::Text(bytes) => {
            let s = std::str::from_utf8(bytes)
                .map_err(|e| MidasError::DecimalParse(format!("invalid utf8 in decimal: {e}")))?;
            parse_strict_decimal(s)
        }
        ValueRef::Null => Err(MidasError::DecimalParse(
            "unexpected NULL decimal".to_string(),
        )),
        ValueRef::Blob(_) => Err(MidasError::DecimalParse(
            "unexpected BLOB decimal".to_string(),
        )),
    }
}

/// Read an optional `Decimal` from a SQLite row column index.
pub fn get_opt_decimal(row: &rusqlite::Row<'_>, idx: usize) -> Result<Option<Decimal>> {
    match row.get_ref(idx)? {
        ValueRef::Null => Ok(None),
        other => sqlite_value_to_decimal(other).map(Some),
    }
}

/// Read a required `Decimal` from a SQLite row column index.
pub fn get_decimal(row: &rusqlite::Row<'_>, idx: usize) -> Result<Decimal> {
    sqlite_value_to_decimal(row.get_ref(idx)?)
}

/// Convert a `Decimal` to canonical SQLite text representation.
pub fn decimal_to_sqlite_text(value: Decimal) -> String {
    value.normalize().to_string()
}

/// Convert a `Decimal` to `f64` strictly for charting/legacy columns.
pub fn decimal_to_f64(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_formats() {
        assert_eq!(
            parse_strict_decimal("1234.56").unwrap(),
            Decimal::from_str("1234.56").unwrap()
        );
        assert_eq!(
            parse_strict_decimal("1234,56").unwrap(),
            Decimal::from_str("1234.56").unwrap()
        );
        assert_eq!(
            parse_strict_decimal("1.234,56").unwrap(),
            Decimal::from_str("1234.56").unwrap()
        );
        assert_eq!(
            parse_strict_decimal("1,234.56").unwrap(),
            Decimal::from_str("1234.56").unwrap()
        );
        assert_eq!(
            parse_strict_decimal("-1 234,50 €").unwrap(),
            Decimal::from_str("-1234.50").unwrap()
        );
        assert_eq!(
            parse_strict_decimal("0.0045").unwrap(),
            Decimal::from_str("0.0045").unwrap()
        );
    }

    #[test]
    fn rejects_invalid_and_ambiguous_formats() {
        assert!(parse_strict_decimal("").is_err());
        assert!(parse_strict_decimal("NaN").is_err());
        assert!(parse_strict_decimal("Infinity").is_err());
        assert!(parse_strict_decimal("-inf").is_err());
        assert!(parse_strict_decimal("1e5").is_err());
        assert!(parse_strict_decimal("1,234").is_err());
        assert!(parse_strict_decimal("abc").is_err());
    }
}
