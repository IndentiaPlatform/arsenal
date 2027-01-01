//! `GET /v1/monthly-metrics` and `GET /v1/usage-history` (REQ-NEXUS-SYSTEM-031).
//!
//! Nexus samples request counts, component counts, egress and storage into
//! its own metric store. The fork has the raw facts instead, so both
//! endpoints are computed at request time:
//! - requests / egress: `download_statistics` (one row per download, the
//!   egress being the downloaded artifact's size);
//! - components / storage: live `artifacts` rows by creation time, storage
//!   being the running total of their sizes.
//!
//! The window is the last 12 months: months run from the first one with
//! data (at least the current month) to the current month, days are the
//! last 7 ending today (UTC).

use std::collections::BTreeMap;

use arsenal_store::StorePool;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::Response,
    routing::get,
    Router,
};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json;

pub const MONTHLY_METRICS: &str = "/service/rest/v1/monthly-metrics";
pub const USAGE_HISTORY: &str = "/service/rest/v1/usage-history";

const MONTHS: u32 = 12;
const DAYS: i64 = 7;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(MONTHLY_METRICS, get(monthly_metrics))
        .route(USAGE_HISTORY, get(usage_history))
}

/// What happened on one day.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Day {
    requests: i64,
    egress: i64,
    components: i64,
    stored: i64,
}

/// Daily facts of the window plus the storage held before it.
#[derive(Debug, Default)]
struct Facts {
    days: BTreeMap<NaiveDate, Day>,
    stored_before: i64,
}

fn month_start(d: NaiveDate) -> NaiveDate {
    d.with_day(1).expect("day 1 exists")
}

/// The first day of the month `n` months before `d`'s month.
fn months_back(d: NaiveDate, n: u32) -> NaiveDate {
    let idx = d.year() * 12 + d.month0() as i32 - n as i32;
    NaiveDate::from_ymd_opt(idx.div_euclid(12), idx.rem_euclid(12) as u32 + 1, 1)
        .expect("valid month")
}

/// First day of the window.
fn window_start(today: NaiveDate) -> NaiveDate {
    months_back(today, MONTHS - 1)
}

async fn load(db: &StorePool, today: NaiveDate) -> Result<Facts, arsenal_store::Error> {
    let since: DateTime<Utc> = window_start(today)
        .and_hms_opt(0, 0, 0)
        .expect("midnight")
        .and_utc();
    let downloads: Vec<(NaiveDate, i64, i64)> = arsenal_store::query_as(
        "SELECT (ds.downloaded_at AT TIME ZONE 'UTC')::date, COUNT(*)::bigint,
                COALESCE(SUM(a.size_bytes), 0)::bigint
           FROM download_statistics ds JOIN artifacts a ON a.id = ds.artifact_id
          WHERE ds.downloaded_at >= $1 GROUP BY 1",
    )
    .bind(since)
    .fetch_all(db)
    .await?;
    let created: Vec<(NaiveDate, i64, i64)> = arsenal_store::query_as(
        "SELECT (created_at AT TIME ZONE 'UTC')::date, COUNT(*)::bigint,
                COALESCE(SUM(size_bytes), 0)::bigint
           FROM artifacts WHERE NOT is_deleted AND created_at >= $1 GROUP BY 1",
    )
    .bind(since)
    .fetch_all(db)
    .await?;
    let (stored_before,): (i64,) = arsenal_store::query_as(
        "SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM artifacts
          WHERE NOT is_deleted AND created_at < $1",
    )
    .bind(since)
    .fetch_one(db)
    .await?;
    let mut facts = Facts {
        stored_before,
        ..Facts::default()
    };
    for (d, n, bytes) in downloads {
        let day = facts.days.entry(d).or_default();
        day.requests += n;
        day.egress += bytes;
    }
    for (d, n, bytes) in created {
        let day = facts.days.entry(d).or_default();
        day.components += n;
        day.stored += bytes;
    }
    Ok(facts)
}

/// One month of the window.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Month {
    start: NaiveDate,
    requests: i64,
    components: i64,
    egress: i64,
    /// Storage at the month's end (the running total only grows here).
    storage: i64,
}

/// The months from the first one with data (or the current one) to the
/// current one, ascending.
fn months(facts: &Facts, today: NaiveDate) -> Vec<Month> {
    let first = facts
        .days
        .keys()
        .next()
        .map(|d| month_start(*d))
        .unwrap_or_else(|| month_start(today))
        .max(window_start(today))
        .min(month_start(today));
    let mut out: Vec<Month> = Vec::new();
    let mut start = first;
    while start <= today {
        out.push(Month {
            start,
            ..Month::default()
        });
        start = start + chrono::Months::new(1);
    }
    let mut stored = facts.stored_before;
    let mut days = facts.days.iter().peekable();
    for m in out.iter_mut() {
        let next = m.start + chrono::Months::new(1);
        while let Some((d, day)) = days.next_if(|(d, _)| **d < next) {
            stored += day.stored;
            if *d >= m.start {
                m.requests += day.requests;
                m.components += day.components;
                m.egress += day.egress;
            }
        }
        m.storage = stored;
    }
    out
}

/// `percentageChange*`: `"N/A"` without a previous non-zero value.
fn change(prev: Option<i64>, cur: i64) -> Value {
    match prev {
        Some(p) if p != 0 => {
            let pct = (cur - p) as f64 * 100.0 / p as f64;
            json!((pct * 100.0).round() / 100.0)
        }
        _ => json!("N/A"),
    }
}

fn monthly_body(months: &[Month]) -> Value {
    let mut prev: Option<&Month> = None;
    let rows: Vec<Value> = months
        .iter()
        .map(|m| {
            let row = json!({
                "requestCount": m.requests,
                "componentCount": m.components,
                "peakStorage": m.storage,
                "responseSize": m.egress,
                "metricDate": format!("{}T00:00:00Z", m.start.format("%Y-%m-%d")),
                "percentageChangeRequest": change(prev.map(|p| p.requests), m.requests),
                "percentageChangeComponent": change(prev.map(|p| p.components), m.components),
                "percentageChangeEgress": change(prev.map(|p| p.egress), m.egress),
                "percentageChangeStorage": change(prev.map(|p| p.storage), m.storage),
            });
            prev = Some(m);
            row
        })
        .collect();
    Value::Array(rows)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Metric {
    Requests,
    Components,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Period {
    Daily,
    Monthly,
}

#[derive(Debug, Default, Deserialize)]
struct HistoryQuery {
    metric: Option<String>,
    period: Option<String>,
}

fn bad(msg: &str) -> NexusError {
    NexusError::error_obj(StatusCode::BAD_REQUEST, msg)
}

fn parse_query(q: &HistoryQuery) -> NexusResult<(Metric, Period)> {
    let metric = q
        .metric
        .as_deref()
        .filter(|m| !m.is_empty())
        .ok_or_else(|| bad("metric parameter is required (requests or components)"))?;
    let period = q
        .period
        .as_deref()
        .filter(|p| !p.is_empty())
        .ok_or_else(|| bad("period parameter is required (daily or monthly)"))?;
    let metric = match metric.to_ascii_lowercase().as_str() {
        "requests" => Metric::Requests,
        "components" => Metric::Components,
        _ => return Err(bad("Invalid metric. Use 'requests' or 'components'")),
    };
    let period = match period.to_ascii_lowercase().as_str() {
        "daily" => Period::Daily,
        "monthly" => Period::Monthly,
        _ => return Err(bad("Invalid period. Use 'daily' or 'monthly'")),
    };
    Ok((metric, period))
}

fn history_body(facts: &Facts, today: NaiveDate, metric: Metric, period: Period) -> Value {
    let pick = |requests: i64, components: i64| match metric {
        Metric::Requests => requests,
        Metric::Components => components,
    };
    let data: Vec<Value> = match period {
        Period::Daily => (0..DAYS)
            .rev()
            .map(|back| today - Duration::days(back))
            .filter_map(|d| {
                let day = facts.days.get(&d).copied().unwrap_or_default();
                let value = pick(day.requests, day.components);
                // Requests always report the 7 days; components only the
                // days that have a value.
                (metric == Metric::Requests || value != 0)
                    .then(|| json!({"date": d.format("%Y-%m-%d").to_string(), "value": value}))
            })
            .collect(),
        Period::Monthly => months(facts, today)
            .iter()
            .map(|m| {
                json!({
                    "date": m.start.format("%Y-%m").to_string(),
                    "value": pick(m.requests, m.components),
                })
            })
            .collect(),
    };
    json!({
        "metric": match metric { Metric::Requests => "requests", Metric::Components => "components" },
        "period": match period { Period::Daily => "daily", Period::Monthly => "monthly" },
        "data": data,
    })
}

fn db_error(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

async fn monthly_metrics(State(state): State<SharedState>) -> NexusResult<Response> {
    let today = Utc::now().date_naive();
    let facts = load(&state.db, today).await.map_err(db_error)?;
    Ok(json::pretty(&monthly_body(&months(&facts, today))))
}

async fn usage_history(
    State(state): State<SharedState>,
    Query(q): Query<HistoryQuery>,
) -> NexusResult<Response> {
    let (metric, period) = parse_query(&q)?;
    let today = Utc::now().date_naive();
    let facts = load(&state.db, today).await.map_err(db_error)?;
    Ok(json::pretty(&history_body(&facts, today, metric, period)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn facts(rows: &[(NaiveDate, Day)], before: i64) -> Facts {
        Facts {
            days: rows.iter().copied().collect(),
            stored_before: before,
        }
    }

    fn q(metric: Option<&str>, period: Option<&str>) -> HistoryQuery {
        HistoryQuery {
            metric: metric.map(str::to_string),
            period: period.map(str::to_string),
        }
    }

    fn err_text(q: &HistoryQuery) -> String {
        let e = parse_query(q).unwrap_err();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        format!("{e:?}")
    }

    #[test]
    fn query_errors_in_nexus_order() {
        assert!(err_text(&q(None, None)).contains("metric parameter is required"));
        assert!(err_text(&q(Some("requests"), None)).contains("period parameter is required"));
        assert!(err_text(&q(Some("bogus"), Some("daily"))).contains("Invalid metric."));
        assert!(err_text(&q(Some("requests"), Some("bogus"))).contains("Invalid period."));
        assert_eq!(
            parse_query(&q(Some("components"), Some("monthly"))).unwrap(),
            (Metric::Components, Period::Monthly)
        );
    }

    #[test]
    fn months_back_wraps_years() {
        assert_eq!(months_back(d(2026, 3, 15), 11), d(2025, 4, 1));
        assert_eq!(months_back(d(2026, 1, 31), 1), d(2025, 12, 1));
        assert_eq!(window_start(d(2026, 11, 26)), d(2025, 12, 1));
    }

    #[test]
    fn empty_store_is_one_current_month() {
        let today = d(2026, 11, 26);
        let body = monthly_body(&months(&Facts::default(), today));
        assert_eq!(body.as_array().unwrap().len(), 1);
        assert_eq!(body[0]["metricDate"], "2026-11-01T00:00:00Z");
        assert_eq!(body[0]["requestCount"], 0);
        assert_eq!(body[0]["percentageChangeStorage"], "N/A");
    }

    #[test]
    fn months_accumulate_storage_and_compare() {
        let today = d(2026, 11, 26);
        let f = facts(
            &[
                (
                    d(2026, 9, 3),
                    Day {
                        requests: 2,
                        egress: 10,
                        components: 1,
                        stored: 100,
                    },
                ),
                (
                    d(2026, 11, 1),
                    Day {
                        requests: 3,
                        egress: 5,
                        components: 2,
                        stored: 50,
                    },
                ),
            ],
            1000,
        );
        let ms = months(&f, today);
        assert_eq!(ms.len(), 3);
        assert_eq!(ms[0].storage, 1100);
        assert_eq!(ms[1].storage, 1100);
        assert_eq!(ms[1].requests, 0);
        assert_eq!(ms[2].storage, 1150);
        assert_eq!(ms[2].requests, 3);
        let body = monthly_body(&ms);
        assert_eq!(body[0]["percentageChangeRequest"], "N/A");
        // previous month had 0 requests
        assert_eq!(body[2]["percentageChangeRequest"], "N/A");
        assert_eq!(body[1]["percentageChangeStorage"], 0.0);
        assert_eq!(body[2]["percentageChangeComponent"], "N/A");
        let s = body[2]["percentageChangeStorage"].as_f64().unwrap();
        assert!((s - 4.55).abs() < 1e-9, "{s}");
    }

    #[test]
    fn months_are_capped_at_twelve() {
        let today = d(2026, 11, 26);
        // a day before the window would not be loaded, but even so the
        // months never start before the window
        let f = facts(&[(d(2024, 1, 1), Day::default())], 0);
        assert_eq!(months(&f, today).len(), 12);
    }

    #[test]
    fn daily_requests_have_seven_days_components_only_values() {
        let today = d(2026, 11, 26);
        let f = facts(
            &[(
                d(2026, 11, 24),
                Day {
                    requests: 4,
                    components: 2,
                    ..Day::default()
                },
            )],
            0,
        );
        let r = history_body(&f, today, Metric::Requests, Period::Daily);
        let data = r["data"].as_array().unwrap();
        assert_eq!(data.len(), 7);
        assert_eq!(data[0]["date"], "2026-11-20");
        assert_eq!(data[6]["date"], "2026-11-26");
        assert_eq!(data[4]["value"], 4);
        let c = history_body(&f, today, Metric::Components, Period::Daily);
        assert_eq!(c["data"], json!([{"date": "2026-11-24", "value": 2}]));
        assert_eq!(c["metric"], "components");
        let m = history_body(&f, today, Metric::Requests, Period::Monthly);
        assert_eq!(m["data"], json!([{"date": "2026-11", "value": 4}]));
        assert_eq!(m["period"], "monthly");
    }

    #[test]
    fn authz_rows() {
        use crate::compat::nexus::authz::ENDPOINTS;
        for (pattern, perm) in [
            (MONTHLY_METRICS, "nexus:*"),
            (USAGE_HISTORY, "nexus:metrics:read"),
        ] {
            let row = ENDPOINTS
                .iter()
                .find(|e| e.method == "GET" && e.pattern == pattern)
                .expect("authz row");
            assert_eq!(row.permission, Some(perm));
        }
    }
}
