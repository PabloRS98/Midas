use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use midas_core::market_data::parse_frankfurter_rates;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::state::{AppState, FxCacheEntry};

const FX_CACHE_TTL: Duration = Duration::from_secs(4 * 3600);
const FX_SETTINGS_KEY: &str = "fx_rates_eur_json";
const FRANKFURTER_URL: &str = "https://api.frankfurter.dev/v1/latest?base=EUR";

/// Ensure EUR-base FX rates are available, using:
/// 1. In-memory `state.fx_cache` (4h TTL),
/// 2. Live Frankfurter API (`5s` timeout), persisting JSON to SQLite `app_settings`,
/// 3. SQLite `app_settings` fallback (`fx_rates_eur_json`) on network/parse error.
///
/// Always includes `"EUR" => 1.0`.
pub async fn ensure_fx_rates(state: &AppState) -> BTreeMap<String, f64> {
    // 1. Check fresh in-memory cache.
    if let Ok(guard) = state.fx_cache.lock()
        && let Some(entry) = guard.as_ref()
        && entry.fetched_at.elapsed() < FX_CACHE_TTL
    {
        let mut rates = BTreeMap::new();
        for (ccy, dec) in &entry.rates {
            if let Some(v) = dec.to_f64()
                && v.is_finite()
                && v > 0.0
            {
                rates.insert(ccy.to_ascii_uppercase(), v);
            }
        }
        rates.insert("EUR".to_string(), 1.0);
        return rates;
    }

    // 2. Fetch live rates from Frankfurter.
    if let Some(fetched) = fetch_frankfurter_eur_rates().await {
        let mut dec_rates: HashMap<String, Decimal> = HashMap::with_capacity(fetched.len() + 1);
        let mut f64_rates: BTreeMap<String, f64> = BTreeMap::new();
        for (ccy, dec) in fetched {
            let key = ccy.trim().to_ascii_uppercase();
            if let Some(v) = dec.to_f64()
                && v.is_finite()
                && v > 0.0
            {
                dec_rates.insert(key.clone(), dec);
                f64_rates.insert(key, v);
            }
        }
        dec_rates.insert("EUR".to_string(), Decimal::ONE);
        f64_rates.insert("EUR".to_string(), 1.0);

        if let Ok(mut guard) = state.fx_cache.lock() {
            *guard = Some(FxCacheEntry {
                fetched_at: Instant::now(),
                rates: dec_rates,
            });
        }

        if let Ok(json_str) = serde_json::to_string(&f64_rates) {
            let _ = state.set_setting(FX_SETTINGS_KEY, &json_str);
        }

        return f64_rates;
    }

    // 3. Fallback to persisted SQLite cache.
    let mut rates = load_fallback_rates(state);
    rates.insert("EUR".to_string(), 1.0);
    rates
}

/// Convert `amount` denominated in `currency` to EUR using EUR-base `rates`
/// (where `rates["USD"]` is units of USD per 1 EUR).
pub fn to_eur(amount: f64, currency: &str, rates: &BTreeMap<String, f64>) -> f64 {
    let ccy = currency.trim().to_ascii_uppercase();
    if ccy.is_empty() || ccy == "EUR" {
        return amount;
    }
    if let Some(&r) = rates.get(&ccy)
        && r.is_finite()
        && r > 0.0
    {
        amount / r
    } else {
        amount
    }
}

async fn fetch_frankfurter_eur_rates() -> Option<BTreeMap<String, Decimal>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent("Midas/2.0")
        .build()
        .ok()?;
    let resp = client.get(FRANKFURTER_URL).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.text().await.ok()?;
    let (_base, _date, rates) = parse_frankfurter_rates(&body).ok()?;
    Some(rates)
}

fn load_fallback_rates(state: &AppState) -> BTreeMap<String, f64> {
    let Some(raw) = state.get_setting(FX_SETTINGS_KEY) else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<BTreeMap<String, f64>>(&raw) else {
        return BTreeMap::new();
    };
    parsed
        .into_iter()
        .filter(|(_, v)| v.is_finite() && *v > 0.0)
        .map(|(k, v)| (k.trim().to_ascii_uppercase(), v))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rates() -> BTreeMap<String, f64> {
        let mut m = BTreeMap::new();
        m.insert("EUR".to_string(), 1.0);
        m.insert("USD".to_string(), 1.10);
        m.insert("GBP".to_string(), 0.85);
        m.insert("HKD".to_string(), 8.50);
        m
    }

    #[test]
    fn to_eur_converts_known_currencies() {
        let rates = sample_rates();
        assert!((to_eur(100.0, "EUR", &rates) - 100.0).abs() < 1e-9);
        assert!((to_eur(100.0, " eur ", &rates) - 100.0).abs() < 1e-9);
        assert!((to_eur(110.0, "USD", &rates) - 100.0).abs() < 1e-9);
        assert!((to_eur(85.0, "gbp", &rates) - 100.0).abs() < 1e-9);
        assert!((to_eur(850.0, "HKD", &rates) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn to_eur_handles_empty_and_unknown_currencies() {
        let rates = sample_rates();
        assert!((to_eur(123.45, "", &rates) - 123.45).abs() < 1e-9);
        assert!((to_eur(123.45, "   ", &rates) - 123.45).abs() < 1e-9);
        assert!((to_eur(123.45, "XYZ", &rates) - 123.45).abs() < 1e-9);
    }
}
