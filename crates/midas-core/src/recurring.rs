use chrono::{Datelike, Duration, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::decimal_ext::round_dp;
use crate::models::{RecurringPeriod, RecurringTransaction};

/// Advance a date by one `RecurringPeriod`.
pub fn next_occurrence(date: NaiveDate, period: RecurringPeriod, day_of_month: i32) -> NaiveDate {
    match period {
        RecurringPeriod::Weekly => date + Duration::days(7),
        RecurringPeriod::Biweekly => date + Duration::days(14),
        RecurringPeriod::Monthly => add_months(date, 1, day_of_month),
        RecurringPeriod::Bimonthly => add_months(date, 2, day_of_month),
        RecurringPeriod::Quarterly => add_months(date, 3, day_of_month),
        RecurringPeriod::Semiannual => add_months(date, 6, day_of_month),
        RecurringPeriod::Annual => add_months(date, 12, day_of_month),
    }
}

fn add_months(date: NaiveDate, months: i32, preferred_day: i32) -> NaiveDate {
    let total_months = (date.year() * 12 + (date.month() as i32 - 1)) + months;
    let year = total_months.div_euclid(12);
    let month = (total_months.rem_euclid(12) + 1) as u32;
    let last_day = last_day_of_month(year, month);
    let day = (preferred_day.max(1) as u32).min(last_day);
    NaiveDate::from_ymd_opt(year, month, day).unwrap_or(date)
}

fn last_day_of_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_first = NaiveDate::from_ymd_opt(ny, nm, 1).unwrap();
    (next_first - Duration::days(1)).day()
}

/// Generate all occurrences of a recurring transaction within `[range_start, range_end]`.
pub fn occurrences_in_range(
    rule: &RecurringTransaction,
    range_start: NaiveDate,
    range_end: NaiveDate,
) -> Vec<NaiveDate> {
    if !rule.active || range_end < range_start {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = rule.start_date;
    let mut guard = 0usize;
    while cur <= range_end && guard < 1000 {
        if cur >= range_start {
            out.push(cur);
        }
        cur = next_occurrence(cur, rule.recurring_period, rule.day_of_month);
        guard += 1;
    }
    out
}

/// A single cell in a 7-column calendar grid (Mon–Sun).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarCell {
    pub date: NaiveDate,
    pub in_month: bool,
    pub events: Vec<CalendarEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub recurring_id: i64,
    pub name: String,
    pub amount: Decimal,
    pub currency: String,
}

/// Generate a 7-column (Monday-start) calendar matrix for `(year, month)`.
pub fn generate_calendar_grid(
    year: i32,
    month: u32,
    rules: &[RecurringTransaction],
) -> Vec<Vec<CalendarCell>> {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let last_day = last_day_of_month(year, month);
    let last = NaiveDate::from_ymd_opt(year, month, last_day).unwrap();

    let pad_start = first.weekday().num_days_from_monday() as i64;
    let grid_start = first - Duration::days(pad_start);
    let pad_end = 6 - last.weekday().num_days_from_monday() as i64;
    let grid_end = last + Duration::days(pad_end);

    let mut events_map: std::collections::BTreeMap<NaiveDate, Vec<CalendarEvent>> =
        std::collections::BTreeMap::new();
    for r in rules {
        for d in occurrences_in_range(r, grid_start, grid_end) {
            events_map.entry(d).or_default().push(CalendarEvent {
                recurring_id: r.id,
                name: r.name.clone(),
                amount: r.amount,
                currency: r.currency.clone(),
            });
        }
    }

    let mut weeks = Vec::new();
    let mut cur = grid_start;
    while cur <= grid_end {
        let mut week = Vec::with_capacity(7);
        for _ in 0..7 {
            week.push(CalendarCell {
                date: cur,
                in_month: cur.month() == month && cur.year() == year,
                events: events_map.remove(&cur).unwrap_or_default(),
            });
            cur += Duration::days(1);
        }
        weeks.push(week);
    }
    weeks
}

/// Export recurring transactions within `[range_start, range_end]` as RFC 5545 `.ics`.
pub fn export_ics(
    rules: &[RecurringTransaction],
    range_start: NaiveDate,
    range_end: NaiveDate,
) -> String {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//Midas v2.0//Recurring Calendar//ES".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
    ];

    for r in rules {
        for d in occurrences_in_range(r, range_start, range_end) {
            let dt = d.format("%Y%m%d");
            let uid = format!("midas-rec-{}-{}@local", r.id, dt);
            lines.push("BEGIN:VEVENT".to_string());
            lines.push(format!("UID:{uid}"));
            lines.push(format!("DTSTART;VALUE=DATE:{dt}"));
            lines.push(format!(
                "SUMMARY:{} ({} {})",
                escape_ics(&r.name),
                r.amount,
                r.currency
            ));
            lines.push("END:VEVENT".to_string());
        }
    }

    lines.push("END:VCALENDAR".to_string());
    lines.join("\r\n") + "\r\n"
}

fn escape_ics(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace('\n', "\\n")
}

/// Detect whether an actual charge represents a price hike over the expected recurring amount.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceHikeAlert {
    pub recurring_id: i64,
    pub name: String,
    pub expected_amount: Decimal,
    pub actual_amount: Decimal,
    pub delta: Decimal,
    pub pct_change: Decimal,
}

pub fn detect_price_hike(
    rule: &RecurringTransaction,
    actual_amount: Decimal,
    min_delta_pct: Decimal,
) -> Option<PriceHikeAlert> {
    if !rule.price_change_alert {
        return None;
    }
    let expected = rule.last_expected_amount.unwrap_or(rule.amount);
    if expected <= Decimal::ZERO {
        return None;
    }
    let delta = actual_amount - expected;
    if delta <= Decimal::ZERO {
        return None;
    }
    let pct = round_dp((delta / expected) * Decimal::from(100), 2);
    if pct >= min_delta_pct {
        Some(PriceHikeAlert {
            recurring_id: rule.id,
            name: rule.name.clone(),
            expected_amount: expected,
            actual_amount,
            delta,
            pct_change: pct,
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TransactionType;

    #[test]
    fn calendar_ics_and_price_hike_detector() {
        let r = RecurringTransaction {
            id: 1,
            usuario_id: 1,
            name: "StreamSvc".to_string(),
            tx_type: TransactionType::Expense,
            amount: "10".parse().unwrap(),
            currency: "EUR".to_string(),
            category_id: None,
            interval_months: 1,
            recurring_period: RecurringPeriod::Monthly,
            day_of_month: 15,
            start_date: NaiveDate::from_ymd_opt(2026, 1, 15).unwrap(),
            active: true,
            last_generated: None,
            last_expected_amount: Some("10".parse().unwrap()),
            price_change_alert: true,
            created_at: String::new(),
        };

        let cal = generate_calendar_grid(2026, 3, std::slice::from_ref(&r));
        assert!(!cal.is_empty());
        assert_eq!(cal[0].len(), 7);

        let ics = export_ics(
            std::slice::from_ref(&r),
            NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            NaiveDate::from_ymd_opt(2026, 3, 31).unwrap(),
        );
        assert!(ics.contains("BEGIN:VCALENDAR"));
        assert!(ics.contains("DTSTART;VALUE=DATE:20260315"));

        let hike = detect_price_hike(&r, "12".parse().unwrap(), "5".parse().unwrap()).unwrap();
        assert_eq!(hike.pct_change, "20".parse::<Decimal>().unwrap());
    }
}
