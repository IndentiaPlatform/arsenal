//! Task schedules (`frequency` of `/v1/tasks`, REQ-NEXUS-SYSTEM-006, 038).
//!
//! Nexus takes `{schedule, startDate (epoch ms), recurringDays,
//! cronExpression}`, keeps the start to the minute and reports a `cron`
//! schedule back as `advanced` with offset `Z`. All times are UTC (the
//! server's zone). `next_run` is Quartz's next fire time after `now`, never
//! before the start.

use std::str::FromStr;

use chrono::{DateTime, Datelike, Duration, NaiveDate, SecondsFormat, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::compat::nexus::error::NexusError;

/// The schedule types `frequency.schedule` accepts, as Nexus lists them.
const VALID: &str = "MANUAL,CRON,ONCE,HOURLY,DAILY,WEEKLY,MONTHLY";
/// `recurringDays` value meaning the last day of the month.
pub const LAST_DAY: i64 = 999;

/// `frequency` as sent by a client.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrequencyIn {
    pub schedule: Option<String>,
    pub start_date: Option<i64>,
    #[allow(dead_code)]
    pub time_zone_offset: Option<String>,
    pub recurring_days: Option<Vec<i64>>,
    pub cron_expression: Option<String>,
}

/// A validated schedule; this is what `nexus_tasks.frequency` stores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "schedule", rename_all = "camelCase")]
pub enum Schedule {
    Manual,
    #[serde(rename_all = "camelCase")]
    Once {
        start_date: i64,
    },
    #[serde(rename_all = "camelCase")]
    Hourly {
        start_date: i64,
    },
    #[serde(rename_all = "camelCase")]
    Daily {
        start_date: i64,
    },
    #[serde(rename_all = "camelCase")]
    Weekly {
        start_date: i64,
        recurring_days: Vec<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Monthly {
        start_date: i64,
        recurring_days: Vec<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Cron {
        cron_expression: String,
    },
}

fn star(msg: impl Into<String>) -> NexusError {
    NexusError::validation([("*", msg.into())])
}

/// Epoch milliseconds truncated to the minute.
fn to_minute(ms: i64) -> i64 {
    ms.div_euclid(60_000) * 60_000
}

impl Schedule {
    /// Validates a client `frequency` (the rules after bean validation).
    pub fn parse(f: &FrequencyIn) -> Result<Self, NexusError> {
        let name = f.schedule.as_deref();
        let start = || {
            f.start_date
                .map(to_minute)
                .ok_or_else(|| star("startDate is null"))
        };
        let days = |max: i64, last: bool| -> Result<Vec<i64>, NexusError> {
            let days = f
                .recurring_days
                .clone()
                .filter(|d| !d.is_empty())
                .ok_or_else(|| star("recurringDays is null"))?;
            for d in &days {
                if !((1..=max).contains(d) || (last && *d == LAST_DAY)) {
                    return Err(star(format!("Invalid recurring day '{d}'")));
                }
            }
            Ok(days)
        };
        Ok(match name {
            Some("manual") => Schedule::Manual,
            Some("once") => Schedule::Once {
                start_date: start()?,
            },
            Some("hourly") => Schedule::Hourly {
                start_date: start()?,
            },
            Some("daily") => Schedule::Daily {
                start_date: start()?,
            },
            Some("weekly") => Schedule::Weekly {
                start_date: start()?,
                recurring_days: days(7, false)?,
            },
            Some("monthly") => Schedule::Monthly {
                start_date: start()?,
                recurring_days: days(31, true)?,
            },
            Some("cron") => {
                let expr = f.cron_expression.clone().ok_or_else(|| {
                    NexusError::server_text(
                        "java.lang.IllegalArgumentException: cronExpression cannot be null",
                    )
                })?;
                if parse_cron(&expr).is_none() {
                    return Err(star("Invalid cron expression"));
                }
                Schedule::Cron {
                    cron_expression: expr,
                }
            }
            other => {
                return Err(star(format!(
                    "Invalid schedule type '{}'. Valid schedule types are : {VALID}",
                    other.unwrap_or("null")
                )))
            }
        })
    }

    pub fn from_value(v: &Value) -> Self {
        serde_json::from_value(v.clone()).unwrap_or(Schedule::Manual)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn start(&self) -> Option<DateTime<Utc>> {
        match self {
            Schedule::Once { start_date }
            | Schedule::Hourly { start_date }
            | Schedule::Daily { start_date }
            | Schedule::Weekly { start_date, .. }
            | Schedule::Monthly { start_date, .. } => {
                Utc.timestamp_millis_opt(*start_date).single()
            }
            Schedule::Manual | Schedule::Cron { .. } => None,
        }
    }

    /// The next fire time strictly after `now`, not before the start.
    pub fn next_run(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let start = self.start();
        let fits = |c: DateTime<Utc>| start.is_none_or(|s| c >= s) && c > now;
        match self {
            Schedule::Manual => None,
            Schedule::Once { .. } => start.filter(|s| *s > now),
            Schedule::Hourly { .. } => stepped(start?, now, Duration::hours(1)),
            Schedule::Daily { .. } => stepped(start?, now, Duration::days(1)),
            Schedule::Weekly { recurring_days, .. } => by_day(start?, now, fits, |d| {
                recurring_days.contains(&(i64::from(d.weekday().num_days_from_sunday()) + 1))
            }),
            Schedule::Monthly { recurring_days, .. } => by_day(start?, now, fits, |d| {
                recurring_days.contains(&i64::from(d.day()))
                    || (recurring_days.contains(&LAST_DAY) && is_last_day(d))
            }),
            Schedule::Cron { cron_expression } => parse_cron(cron_expression)?.after(&now).next(),
        }
    }

    /// `(schedule, startDate, recurringDays, cronExpression, timeZoneOffset)`
    /// as a task reads back; `created` is the start reported for `cron`.
    pub fn read_back(&self, created: DateTime<Utc>) -> ReadBack {
        let start = self.start().map(iso);
        let mut rb = ReadBack {
            schedule: self.name(),
            start_date: start,
            recurring_days: None,
            cron_expression: None,
            time_zone_offset: None,
        };
        match self {
            Schedule::Weekly { recurring_days, .. } | Schedule::Monthly { recurring_days, .. } => {
                rb.recurring_days = Some(recurring_days.clone());
            }
            Schedule::Cron { cron_expression } => {
                rb.start_date = Some(iso(created));
                rb.cron_expression = Some(cron_expression.clone());
                rb.time_zone_offset = Some("Z".into());
            }
            _ => {}
        }
        rb
    }

    pub fn name(&self) -> &'static str {
        match self {
            Schedule::Manual => "manual",
            Schedule::Once { .. } => "once",
            Schedule::Hourly { .. } => "hourly",
            Schedule::Daily { .. } => "daily",
            Schedule::Weekly { .. } => "weekly",
            Schedule::Monthly { .. } => "monthly",
            Schedule::Cron { .. } => "advanced",
        }
    }
}

/// The schedule fields of a `TaskXO`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadBack {
    pub schedule: &'static str,
    pub start_date: Option<String>,
    pub recurring_days: Option<Vec<i64>>,
    pub cron_expression: Option<String>,
    pub time_zone_offset: Option<String>,
}

/// Nexus's timestamp form: `2027-01-15T08:00:00.000+00:00`.
pub fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, false)
}

/// A Quartz expression (`sec min hour dom month dow [year]`, `?` allowed).
fn parse_cron(expr: &str) -> Option<cron::Schedule> {
    let fields = expr.split_whitespace().count();
    if !(6..=7).contains(&fields) {
        return None;
    }
    cron::Schedule::from_str(expr).ok()
}

/// `start + k * step` for the smallest `k` that lands after `now`.
fn stepped(start: DateTime<Utc>, now: DateTime<Utc>, step: Duration) -> Option<DateTime<Utc>> {
    if start > now {
        return Some(start);
    }
    let k = (now - start).num_seconds() / step.num_seconds() + 1;
    Some(start + step * i32::try_from(k).ok()?)
}

/// The first day (at the start's time of day) that `matches` and `fits`.
fn by_day(
    start: DateTime<Utc>,
    now: DateTime<Utc>,
    fits: impl Fn(DateTime<Utc>) -> bool,
    matches: impl Fn(NaiveDate) -> bool,
) -> Option<DateTime<Utc>> {
    let from = start.max(now).date_naive();
    let time = start.time().with_nanosecond(0)?;
    (0..400)
        .map(|i| from + Duration::days(i))
        .filter(|d| matches(*d))
        .map(|d| Utc.from_utc_datetime(&d.and_time(time)))
        .find(|c| fits(*c))
}

fn is_last_day(d: NaiveDate) -> bool {
    (d + Duration::days(1)).month() != d.month()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const START: i64 = 1_800_000_000_000; // 2027-01-15T08:00 (Friday)

    fn f(v: Value) -> FrequencyIn {
        serde_json::from_value(v).unwrap()
    }

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn next(v: Value, now: &str) -> Option<String> {
        Schedule::parse(&f(v)).unwrap().next_run(at(now)).map(iso)
    }

    #[test]
    fn next_runs_from_a_future_start() {
        let now = "2026-11-25T21:30:00Z";
        let cases = [
            (
                serde_json::json!({"schedule":"once","startDate":START}),
                Some("2027-01-15T08:00:00.000+00:00"),
            ),
            (
                serde_json::json!({"schedule":"hourly","startDate":START}),
                Some("2027-01-15T08:00:00.000+00:00"),
            ),
            (
                serde_json::json!({"schedule":"daily","startDate":START}),
                Some("2027-01-15T08:00:00.000+00:00"),
            ),
            (
                serde_json::json!({"schedule":"weekly","startDate":START,"recurringDays":[2,4]}),
                Some("2027-01-18T08:00:00.000+00:00"),
            ),
            (
                serde_json::json!({"schedule":"monthly","startDate":START,"recurringDays":[1,15]}),
                Some("2027-01-15T08:00:00.000+00:00"),
            ),
            (
                serde_json::json!({"schedule":"monthly","startDate":START,"recurringDays":[999]}),
                Some("2027-01-31T08:00:00.000+00:00"),
            ),
            (
                serde_json::json!({"schedule":"once","startDate":1_000_000_000_000_i64}),
                None,
            ),
            (
                serde_json::json!({"schedule":"manual","startDate":START}),
                None,
            ),
        ];
        for (v, want) in cases {
            assert_eq!(next(v.clone(), now).as_deref(), want, "{v}");
        }
    }

    #[test]
    fn next_runs_from_a_past_start_follow_the_oracle() {
        // start 2001-09-09T01:46:40 → kept as 01:46; now Wed 2026-11-25 21:30
        let s = 1_000_000_000_000_i64;
        let now = "2026-11-25T21:30:00.500Z";
        assert_eq!(
            next(serde_json::json!({"schedule":"hourly","startDate":s}), now).unwrap(),
            "2026-11-25T21:46:00.000+00:00"
        );
        assert_eq!(
            next(serde_json::json!({"schedule":"daily","startDate":s}), now).unwrap(),
            "2026-11-26T01:46:00.000+00:00"
        );
        assert_eq!(
            next(
                serde_json::json!({"schedule":"weekly","startDate":s,"recurringDays":[2]}),
                now
            )
            .unwrap(),
            "2026-11-30T01:46:00.000+00:00"
        );
        assert_eq!(
            next(
                serde_json::json!({"schedule":"monthly","startDate":s,"recurringDays":[999]}),
                now
            )
            .unwrap(),
            "2026-11-30T01:46:00.000+00:00"
        );
    }

    #[test]
    fn quartz_cron_and_read_back() {
        let v = serde_json::json!({"schedule":"cron","cronExpression":"0 0 3 * * ?"});
        assert_eq!(
            next(v.clone(), "2026-11-25T21:30:00Z").unwrap(),
            "2026-11-26T03:00:00.000+00:00"
        );
        let s = Schedule::parse(&f(v)).unwrap();
        let rb = s.read_back(at("2026-11-25T21:30:00.512Z"));
        assert_eq!(rb.schedule, "advanced");
        assert_eq!(rb.time_zone_offset.as_deref(), Some("Z"));
        assert_eq!(
            rb.start_date.as_deref(),
            Some("2026-11-25T21:30:00.512+00:00")
        );
        assert_eq!(Schedule::from_value(&s.to_value()), s);
    }

    #[test]
    fn start_is_kept_to_the_minute() {
        let s = Schedule::parse(&f(
            serde_json::json!({"schedule":"once","startDate":1_000_000_000_000_i64}),
        ))
        .unwrap();
        assert_eq!(
            s.read_back(Utc::now()).start_date.unwrap(),
            "2001-09-09T01:46:00.000+00:00"
        );
    }

    fn err(v: Value) -> String {
        format!("{:?}", Schedule::parse(&f(v)).unwrap_err())
    }

    #[test]
    fn invalid_schedules() {
        for s in ["advanced", "BOGUS", "MANUAL"] {
            assert!(err(serde_json::json!({"schedule": s})).contains(&format!(
                "Invalid schedule type '{s}'. Valid schedule types are : {VALID}"
            )));
        }
        assert!(err(serde_json::json!({})).contains("Invalid schedule type 'null'"));
        assert!(
            err(serde_json::json!({"schedule":"cron","cronExpression":"bogus"}))
                .contains("Invalid cron expression")
        );
        assert!(
            err(serde_json::json!({"schedule":"cron","cronExpression":"0 0 3 * *"}))
                .contains("Invalid cron expression")
        );
        assert!(
            err(serde_json::json!({"schedule":"cron"})).contains("cronExpression cannot be null")
        );
        assert!(err(serde_json::json!({"schedule":"daily"})).contains("startDate is null"));
        assert!(
            err(serde_json::json!({"schedule":"weekly","startDate":START}))
                .contains("recurringDays is null")
        );
        assert!(err(
            serde_json::json!({"schedule":"weekly","startDate":START,"recurringDays":[9]})
        )
        .contains("Invalid recurring day '9'"));
        assert!(err(
            serde_json::json!({"schedule":"monthly","startDate":START,"recurringDays":[0]})
        )
        .contains("Invalid recurring day '0'"));
        assert!(Schedule::parse(&f(
            serde_json::json!({"schedule":"monthly","startDate":START,"recurringDays":[31, 999]})
        ))
        .is_ok());
    }
}
