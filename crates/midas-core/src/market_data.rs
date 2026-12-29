use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::decimal_ext::parse_strict_decimal;
use crate::{MidasError, Result};

/// Supported market data providers including free fallbacks and optional BYOK APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketProvider {
    Frankfurter,
    YahooFinance,
    CoinGecko,
    Binance,
    Kraken,
    Stooq,
    AlphaVantageByok,
    FinnhubByok,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Quote {
    pub symbol: String,
    pub price: Decimal,
    pub currency: String,
    pub previous_close: Option<Decimal>,
    pub provider: MarketProvider,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoricalPoint {
    pub date: NaiveDate,
    pub price: Decimal,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ByokConfig {
    pub alpha_vantage_key: Option<String>,
    pub finnhub_key: Option<String>,
    pub coingecko_key: Option<String>,
}

/// Parse Frankfurter FX JSON response (`{"base":"EUR","date":"2026-04-01","rates":{"USD":1.08}}`).
pub fn parse_frankfurter_rates(
    json: &str,
) -> Result<(String, NaiveDate, BTreeMap<String, Decimal>)> {
    #[derive(Deserialize)]
    struct Resp {
        base: String,
        date: NaiveDate,
        rates: BTreeMap<String, f64>,
    }
    let resp: Resp = serde_json::from_str(json)?;
    let mut rates = BTreeMap::new();
    for (ccy, val) in resp.rates {
        if val.is_finite() && val > 0.0 {
            rates.insert(ccy, parse_strict_decimal(&format!("{val}"))?);
        }
    }
    Ok((resp.base, resp.date, rates))
}

/// Parse Yahoo Finance chart API JSON (`chart.result[0].meta`).
pub fn parse_yahoo_quote(json: &str) -> Result<Quote> {
    let v: serde_json::Value = serde_json::from_str(json)?;
    let meta = v
        .pointer("/chart/result/0/meta")
        .ok_or_else(|| MidasError::Http("missing yahoo chart meta".to_string()))?;
    let symbol = meta
        .get("symbol")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let currency = meta
        .get("currency")
        .and_then(|x| x.as_str())
        .unwrap_or("USD")
        .to_string();
    let price_f = meta
        .get("regularMarketPrice")
        .and_then(|x| x.as_f64())
        .ok_or_else(|| MidasError::Http("missing regularMarketPrice".to_string()))?;
    let prev_close = meta
        .get("chartPreviousClose")
        .or_else(|| meta.get("previousClose"))
        .and_then(|x| x.as_f64())
        .and_then(|f| parse_strict_decimal(&format!("{f}")).ok());

    Ok(Quote {
        symbol,
        price: parse_strict_decimal(&format!("{price_f}"))?,
        currency,
        previous_close: prev_close,
        provider: MarketProvider::YahooFinance,
    })
}

/// Parse CoinGecko `/simple/price` JSON response.
pub fn parse_coingecko_simple_price(json: &str, coin_id: &str, vs_currency: &str) -> Result<Quote> {
    let v: serde_json::Value = serde_json::from_str(json)?;
    let val = v
        .get(coin_id)
        .and_then(|o| o.get(vs_currency.to_ascii_lowercase()))
        .and_then(|x| x.as_f64())
        .ok_or_else(|| {
            MidasError::Http(format!(
                "missing coingecko price for {coin_id}/{vs_currency}"
            ))
        })?;
    Ok(Quote {
        symbol: coin_id.to_string(),
        price: parse_strict_decimal(&format!("{val}"))?,
        currency: vs_currency.to_ascii_uppercase(),
        previous_close: None,
        provider: MarketProvider::CoinGecko,
    })
}

/// Parse Binance `/api/v3/klines` (>365d crypto fallback) into `HistoricalPoint`s.
pub fn parse_binance_klines(json: &str) -> Result<Vec<HistoricalPoint>> {
    let rows: Vec<Vec<serde_json::Value>> = serde_json::from_str(json)?;
    let mut out = Vec::new();
    for row in rows {
        if row.len() < 5 {
            continue;
        }
        let Some(open_ms) = row[0].as_i64() else {
            continue;
        };
        let Some(close_str) = row[4].as_str() else {
            continue;
        };
        let Some(dt) = chrono::DateTime::from_timestamp_millis(open_ms) else {
            continue;
        };
        let price = parse_strict_decimal(close_str)?;
        out.push(HistoricalPoint {
            date: dt.date_naive(),
            price,
        });
    }
    Ok(out)
}

/// Parse Stooq CSV historical response (`Date,Open,High,Low,Close,Volume`).
pub fn parse_stooq_csv(csv_text: &str) -> Result<Vec<HistoricalPoint>> {
    let mut rdr = csv::ReaderBuilder::new().from_reader(csv_text.as_bytes());
    let mut out = Vec::new();
    for res in rdr.records() {
        let rec = res?;
        let Some(d) = rec.get(0) else { continue };
        let Some(c) = rec.get(4) else { continue };
        if let (Ok(date), Ok(price)) = (
            NaiveDate::parse_from_str(d, "%Y-%m-%d"),
            parse_strict_decimal(c),
        ) {
            out.push(HistoricalPoint { date, price });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frankfurter_and_stooq() {
        let fx = r#"{"base":"EUR","date":"2026-04-01","rates":{"USD":1.08}}"#;
        let (base, _, rates) = parse_frankfurter_rates(fx).unwrap();
        assert_eq!(base, "EUR");
        assert_eq!(rates["USD"], "1.08".parse::<Decimal>().unwrap());

        let stooq = "Date,Open,High,Low,Close,Volume\n2026-04-01,100,105,99,104.5,1000\n";
        let pts = parse_stooq_csv(stooq).unwrap();
        assert_eq!(pts.len(), 1);
        assert_eq!(pts[0].price, "104.5".parse::<Decimal>().unwrap());
    }
}
