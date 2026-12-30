//! Relative date operators `$last` and `$before` (REQ-AF-SEARCH-003).
//!
//! `{"$last":"<n><unit>"}` matches dates within the period before now,
//! `{"$before":"<n><unit>"}` dates older than it. Both are turned into an
//! ordinary comparison against the cutoff `now - period` when the query is
//! parsed, so the evaluator only ever sees `$gte` / `$lt` on ISO text.

use chrono::{DateTime, Duration, Months, Utc};

use super::eval::iso;

/// A period: an amount of a unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Period {
    Millis(i64),
    Seconds(i64),
    Minutes(i64),
    Days(i64),
    Weeks(i64),
    Months(u32),
    Years(u32),
}

/// Parse `<n><unit>` with the units the original accepts: `ms`, `s`,
/// `minutes`, `d`, `w`, `mo`, `y`.
fn period_of(text: &str) -> Option<Period> {
    let text = text.trim();
    let split = text.find(|c: char| !c.is_ascii_digit())?;
    let (n, unit) = text.split_at(split);
    let n: i64 = n.parse().ok()?;
    let small = || u32::try_from(n).ok();
    Some(match unit {
        "ms" => Period::Millis(n),
        "s" => Period::Seconds(n),
        "minutes" => Period::Minutes(n),
        "d" => Period::Days(n),
        "w" => Period::Weeks(n),
        "mo" => Period::Months(small()?),
        "y" => Period::Years(small()?.checked_mul(12)?),
        _ => return None,
    })
}

/// `now` minus the period; `None` when it does not fit the calendar.
fn cutoff(now: DateTime<Utc>, p: Period) -> Option<DateTime<Utc>> {
    let back = |d: Option<Duration>| d.and_then(|d| now.checked_sub_signed(d));
    match p {
        Period::Millis(n) => back(Duration::try_milliseconds(n)),
        Period::Seconds(n) => back(Duration::try_seconds(n)),
        Period::Minutes(n) => back(Duration::try_minutes(n)),
        Period::Days(n) => back(Duration::try_days(n)),
        Period::Weeks(n) => back(Duration::try_weeks(n)),
        Period::Months(n) | Period::Years(n) => now.checked_sub_months(Months::new(n)),
    }
}

/// The ISO cutoff of a `$last` / `$before` operand relative to `now`, or a
/// parse error naming the operand.
pub fn cutoff_iso(now: DateTime<Utc>, operand: &str) -> Result<String, String> {
    period_of(operand)
        .and_then(|p| cutoff(now, p))
        .map(iso)
        .ok_or_else(|| format!("Failed to parse query: invalid relative date '{operand}'"))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 31, 12, 0, 0).unwrap()
    }

    #[test]
    fn every_unit_moves_the_cutoff_back() {
        let at = |s: &str| cutoff_iso(now(), s).unwrap();
        assert_eq!(at("1d"), "2026-03-30T12:00:00.000Z");
        assert_eq!(at("2w"), "2026-03-17T12:00:00.000Z");
        assert_eq!(at("30minutes"), "2026-03-31T11:30:00.000Z");
        assert_eq!(at("1mo"), "2026-02-28T12:00:00.000Z");
        assert_eq!(at("1y"), "2025-03-31T12:00:00.000Z");
        assert_eq!(at("90s"), "2026-03-31T11:58:30.000Z");
        assert_eq!(at("500ms"), "2026-03-31T11:59:59.500Z");
        assert_eq!(at(" 0d "), "2026-03-31T12:00:00.000Z");
    }

    #[test]
    fn bad_operands_are_parse_errors() {
        for bad in ["", "d", "1", "1h", "1 d", "-1d", "1.5d", "99999999999y"] {
            let err = cutoff_iso(now(), bad).unwrap_err();
            assert!(err.starts_with("Failed to parse query"), "{bad}: {err}");
        }
    }
}
