//! A short in-process history of the headline metrics, for the built-in
//! dashboard (`GET /api/v1/admin/metrics/summary`).
//!
//! `/metrics` only reports the values of this moment; a trend needs earlier
//! readings. Once a minute [`spawn_sampler`] renders the Prometheus recorder,
//! reads the few series the dashboard shows out of the exposition text, and
//! keeps the reading in a ring buffer of [`HISTORY_LEN`] samples (24 hours).
//! Counters are stored as their running totals; the per-minute values are the
//! differences between neighbouring samples, so a counter reset (a restart of
//! the recorder) is read as a fresh start rather than a negative value.
//!
//! The history lives in memory and is per replica: it starts empty after a
//! restart, and each replica reports only its own traffic. Long-term and
//! fleet-wide views belong in Prometheus; see `docs/operations/metrics.md`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use metrics_exporter_prometheus::PrometheusHandle;
use serde::Serialize;
use utoipa::ToSchema;

/// How often the sampler takes a reading.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(60);

/// Readings kept: 24 hours at one per minute.
pub const HISTORY_LEN: usize = 24 * 60;

/// The window the current rates (requests per minute, error rate, p95) are
/// computed over.
const RATE_WINDOW_SECS: i64 = 5 * 60;

/// The window the current event counts (downloads, uploads, ...) cover.
const COUNT_WINDOW_SECS: i64 = 60 * 60;

static HISTORY: Mutex<VecDeque<Sample>> = Mutex::new(VecDeque::new());

/// One reading of the dashboard series. Counters hold running totals, gauges
/// the value at `at` (`None` when the gauge has not been set yet).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sample {
    /// Unix time of the reading, in seconds.
    pub at: i64,
    pub requests: f64,
    pub errors_5xx: f64,
    pub errors_4xx: f64,
    /// Cumulative `ak_http_request_duration_seconds` buckets summed over all
    /// series: `(le, count)`, sorted by `le`, `+Inf` last.
    pub latency_buckets: Vec<(f64, f64)>,
    pub downloads: f64,
    pub uploads: f64,
    pub auth_failures: f64,
    pub scans: f64,
    pub scan_failures: f64,
    pub storage_used_bytes: Option<f64>,
    pub storage_quota_bytes: Option<f64>,
    pub artifacts: Option<f64>,
    pub repositories: Option<f64>,
    pub users: Option<f64>,
    pub db_connections_active: Option<f64>,
    pub db_connections_max: Option<f64>,
    pub http_connections_open: Option<f64>,
    pub scan_queue_pending: Option<f64>,
    pub scan_workers_busy: Option<f64>,
    pub scan_workers_capacity: Option<f64>,
}

/// Parse a Prometheus sample value, including `+Inf`, `-Inf` and `NaN`.
fn parse_value(raw: &str) -> Option<f64> {
    match raw {
        "+Inf" | "Inf" => Some(f64::INFINITY),
        "-Inf" => Some(f64::NEG_INFINITY),
        _ => raw.parse().ok(),
    }
}

/// The labels of one sample line, `key="value",...`, with `\"`, `\\` and
/// `\n` escapes resolved.
fn parse_labels(raw: &str) -> Labels {
    let mut out = Vec::new();
    let mut chars = raw.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| *c == ',' || c.is_whitespace()) {
            chars.next();
        }
        let key: String = chars.by_ref().take_while(|c| *c != '=').collect();
        if key.is_empty() {
            break;
        }
        if chars.next() != Some('"') {
            break;
        }
        let mut value = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('n') => value.push('\n'),
                    Some(other) => value.push(other),
                    None => break,
                },
                '"' => break,
                other => value.push(other),
            }
        }
        out.push((key.trim().to_string(), value));
    }
    out
}

/// The labels of one sample, in exposition order.
type Labels = Vec<(String, String)>;

/// Split one exposition line into metric name, labels and value. Comments,
/// blank lines and lines that do not parse give `None`.
fn parse_line(line: &str) -> Option<(&str, Labels, f64)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (series, value) = line.rsplit_once(' ')?;
    let value = parse_value(value.trim())?;
    match series.split_once('{') {
        Some((name, rest)) => {
            let labels = rest.strip_suffix('}')?;
            Some((name.trim(), parse_labels(labels), value))
        }
        None => Some((series.trim(), Vec::new(), value)),
    }
}

fn label<'a>(labels: &'a [(String, String)], key: &str) -> Option<&'a str> {
    labels
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn add(slot: &mut Option<f64>, value: f64) {
    *slot = Some(slot.unwrap_or(0.0) + value);
}

/// Read the dashboard series out of a Prometheus text exposition.
pub fn parse_exposition(text: &str, at: i64) -> Sample {
    let mut s = Sample {
        at,
        ..Sample::default()
    };
    let mut buckets: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for (name, labels, value) in text.lines().filter_map(parse_line) {
        match name {
            "ak_http_responses_total" => {
                s.requests += value;
                match label(&labels, "status").and_then(|st| st.chars().next()) {
                    Some('5') => s.errors_5xx += value,
                    Some('4') => s.errors_4xx += value,
                    _ => {}
                }
            }
            "ak_http_request_duration_seconds_bucket" => {
                if let Some(le) = label(&labels, "le") {
                    if let Some(bound) = parse_value(le) {
                        buckets.entry(le.to_string()).or_insert((bound, 0.0)).1 += value;
                    }
                }
            }
            "ak_artifact_downloads_total" => s.downloads += value,
            "ak_artifact_uploads_total" => s.uploads += value,
            "ak_auth_failures_total" => s.auth_failures += value,
            "ak_security_scans_total" => {
                s.scans += value;
                if label(&labels, "status") == Some("failure") {
                    s.scan_failures += value;
                }
            }
            "ak_storage_used_bytes" => add(&mut s.storage_used_bytes, value),
            "ak_storage_quota_bytes" => add(&mut s.storage_quota_bytes, value),
            "ak_artifacts" => add(&mut s.artifacts, value),
            "ak_repositories" => add(&mut s.repositories, value),
            "ak_users" => add(&mut s.users, value),
            "ak_db_pool_connections_active" => add(&mut s.db_connections_active, value),
            "ak_db_pool_connections_max" => add(&mut s.db_connections_max, value),
            "ak_http_connections_open" => add(&mut s.http_connections_open, value),
            "ak_scan_queue_depth" if label(&labels, "state") == Some("pending") => {
                add(&mut s.scan_queue_pending, value)
            }
            "ak_scan_worker_slots_in_flight" => add(&mut s.scan_workers_busy, value),
            "ak_scan_worker_slots_capacity" => add(&mut s.scan_workers_capacity, value),
            _ => {}
        }
    }
    let mut latency: Vec<(f64, f64)> = buckets.into_values().collect();
    latency.sort_by(|a, b| a.0.total_cmp(&b.0));
    s.latency_buckets = latency;
    s
}

/// The growth of a counter from `before` to `after`; a counter that went
/// down was reset, so everything it holds now is new.
fn growth(before: f64, after: f64) -> f64 {
    if after >= before {
        after - before
    } else {
        after
    }
}

/// The 95th percentile latency of the requests between two readings, by
/// linear interpolation inside the bucket that holds it (what PromQL's
/// `histogram_quantile` does). `None` when no request finished in between.
pub fn p95_between(before: &Sample, after: &Sample) -> Option<f64> {
    let previous: BTreeMap<u64, f64> = before
        .latency_buckets
        .iter()
        .map(|(le, n)| (le.to_bits(), *n))
        .collect();
    let deltas: Vec<(f64, f64)> = after
        .latency_buckets
        .iter()
        .map(|(le, n)| {
            (
                *le,
                growth(previous.get(&le.to_bits()).copied().unwrap_or(0.0), *n),
            )
        })
        .collect();
    let total = deltas.last().map(|(_, n)| *n).filter(|n| *n > 0.0)?;
    let target = 0.95 * total;
    let mut lower = (0.0, 0.0);
    for (le, n) in &deltas {
        if *n >= target {
            if le.is_infinite() {
                return Some(lower.0);
            }
            let in_bucket = n - lower.1;
            let share = if in_bucket > 0.0 {
                (target - lower.1) / in_bucket
            } else {
                1.0
            };
            return Some(lower.0 + (le - lower.0) * share);
        }
        lower = (*le, *n);
    }
    Some(lower.0)
}

/// The figures of this moment, as the dashboard's tiles show them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, ToSchema)]
pub struct CurrentMetrics {
    /// Seconds the rates below are computed over (up to five minutes; less
    /// right after a restart). `0` when there is no earlier reading yet.
    pub rate_window_seconds: i64,
    pub requests_per_minute: Option<f64>,
    /// Share of responses with a 5xx status, 0 to 1.
    pub error_rate: Option<f64>,
    pub p95_latency_seconds: Option<f64>,
    /// Seconds the counts below cover (up to an hour).
    pub count_window_seconds: i64,
    pub downloads: f64,
    pub uploads: f64,
    pub auth_failures: f64,
    pub scans: f64,
    pub scan_failures: f64,
    pub storage_used_bytes: Option<f64>,
    /// `None` (or 0) when no storage quota is set.
    pub storage_quota_bytes: Option<f64>,
    pub artifacts: Option<f64>,
    pub repositories: Option<f64>,
    pub users: Option<f64>,
    pub db_connections_active: Option<f64>,
    pub db_connections_max: Option<f64>,
    pub http_connections_open: Option<f64>,
    pub scan_queue_pending: Option<f64>,
    pub scan_workers_busy: Option<f64>,
    pub scan_workers_capacity: Option<f64>,
}

/// One minute of the history.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct SeriesPoint {
    /// Unix time of the end of the interval, in seconds.
    pub at: i64,
    /// Seconds since the previous point.
    pub seconds: i64,
    pub requests: f64,
    pub errors_5xx: f64,
    pub errors_4xx: f64,
    pub p95_latency_seconds: Option<f64>,
    pub downloads: f64,
    pub uploads: f64,
    pub auth_failures: f64,
    pub storage_used_bytes: Option<f64>,
}

/// `GET /api/v1/admin/metrics/summary`.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct MetricsSummary {
    /// `false` when no metrics recorder is installed; everything else is then empty.
    pub enabled: bool,
    /// Unix time of this summary, in seconds.
    pub generated_at: i64,
    pub interval_seconds: u64,
    pub current: CurrentMetrics,
    /// Oldest first, one point per sampler interval, the last one ending now.
    pub series: Vec<SeriesPoint>,
}

impl MetricsSummary {
    pub fn disabled(now: i64) -> Self {
        Self {
            enabled: false,
            generated_at: now,
            interval_seconds: SAMPLE_INTERVAL.as_secs(),
            current: CurrentMetrics::default(),
            series: Vec::new(),
        }
    }
}

/// The newest reading at least `secs` before `now`, or else the oldest one
/// there is.
fn baseline<'a>(history: &'a [Sample], now: &Sample, secs: i64) -> Option<&'a Sample> {
    let earlier: Vec<&Sample> = history.iter().filter(|s| s.at < now.at).collect();
    earlier
        .iter()
        .rev()
        .find(|s| now.at - s.at >= secs)
        .or_else(|| earlier.first())
        .copied()
}

/// Build the summary from the stored readings and a reading taken now.
pub fn summarize(history: &[Sample], now: &Sample) -> MetricsSummary {
    let mut current = CurrentMetrics {
        storage_used_bytes: now.storage_used_bytes,
        storage_quota_bytes: now.storage_quota_bytes,
        artifacts: now.artifacts,
        repositories: now.repositories,
        users: now.users,
        db_connections_active: now.db_connections_active,
        db_connections_max: now.db_connections_max,
        http_connections_open: now.http_connections_open,
        scan_queue_pending: now.scan_queue_pending,
        scan_workers_busy: now.scan_workers_busy,
        scan_workers_capacity: now.scan_workers_capacity,
        ..CurrentMetrics::default()
    };
    if let Some(base) = baseline(history, now, RATE_WINDOW_SECS) {
        let secs = now.at - base.at;
        let requests = growth(base.requests, now.requests);
        current.rate_window_seconds = secs;
        current.requests_per_minute = Some(requests * 60.0 / secs as f64);
        current.error_rate =
            (requests > 0.0).then(|| growth(base.errors_5xx, now.errors_5xx) / requests);
        current.p95_latency_seconds = p95_between(base, now);
    }
    if let Some(base) = baseline(history, now, COUNT_WINDOW_SECS) {
        current.count_window_seconds = now.at - base.at;
        current.downloads = growth(base.downloads, now.downloads);
        current.uploads = growth(base.uploads, now.uploads);
        current.auth_failures = growth(base.auth_failures, now.auth_failures);
        current.scans = growth(base.scans, now.scans);
        current.scan_failures = growth(base.scan_failures, now.scan_failures);
    }
    let readings: Vec<&Sample> = history
        .iter()
        .filter(|s| s.at < now.at)
        .chain(std::iter::once(now))
        .collect();
    let series = readings
        .windows(2)
        .map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            SeriesPoint {
                at: b.at,
                seconds: b.at - a.at,
                requests: growth(a.requests, b.requests),
                errors_5xx: growth(a.errors_5xx, b.errors_5xx),
                errors_4xx: growth(a.errors_4xx, b.errors_4xx),
                p95_latency_seconds: p95_between(a, b),
                downloads: growth(a.downloads, b.downloads),
                uploads: growth(a.uploads, b.uploads),
                auth_failures: growth(a.auth_failures, b.auth_failures),
                storage_used_bytes: b.storage_used_bytes,
            }
        })
        .collect();
    MetricsSummary {
        enabled: true,
        generated_at: now.at,
        interval_seconds: SAMPLE_INTERVAL.as_secs(),
        current,
        series,
    }
}

/// Add a reading, dropping the oldest beyond [`HISTORY_LEN`].
pub fn record(sample: Sample) {
    let mut history = HISTORY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    history.push_back(sample);
    while history.len() > HISTORY_LEN {
        history.pop_front();
    }
}

/// The summary as of now: a fresh reading of `handle` against the history.
pub fn summary_now(handle: &PrometheusHandle) -> MetricsSummary {
    let now = parse_exposition(&handle.render(), chrono::Utc::now().timestamp());
    let history: Vec<Sample> = HISTORY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .cloned()
        .collect();
    summarize(&history, &now)
}

/// Take a reading every [`SAMPLE_INTERVAL`] for the life of the process.
pub fn spawn_sampler(handle: Arc<PrometheusHandle>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SAMPLE_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let text = handle.render();
            record(parse_exposition(&text, chrono::Utc::now().timestamp()));
        }
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const EXPOSITION: &str = r#"# HELP ak_http_responses_total HTTP responses sent.
# TYPE ak_http_responses_total counter
ak_http_responses_total{method="GET",path="/a",status="200"} 90
ak_http_responses_total{method="GET",path="/b",status="404"} 6
ak_http_responses_total{method="POST",path="/c \"q\"",status="503"} 4
ak_http_request_duration_seconds_bucket{method="GET",path="/a",status="200",le="0.1"} 50
ak_http_request_duration_seconds_bucket{method="GET",path="/a",status="200",le="1"} 90
ak_http_request_duration_seconds_bucket{method="GET",path="/a",status="200",le="+Inf"} 90
ak_http_request_duration_seconds_bucket{method="GET",path="/b",status="404",le="0.1"} 10
ak_http_request_duration_seconds_bucket{method="GET",path="/b",status="404",le="1"} 10
ak_http_request_duration_seconds_bucket{method="GET",path="/b",status="404",le="+Inf"} 10
ak_artifact_downloads_total{format="npm",repository="r"} 7
ak_artifact_uploads_total{format="npm",repository="r"} 2
ak_auth_failures_total{surface="api",reason="expired"} 3
ak_security_scans_total{scanner="trivy",status="success"} 5
ak_security_scans_total{scanner="trivy",status="failure"} 1
ak_storage_used_bytes 1024
ak_artifacts 12
ak_artifacts_total 12
ak_scan_queue_depth{kind="proxy_file",state="pending"} 4
ak_scan_queue_depth{kind="proxy_file",state="claimed"} 9
ak_db_pool_connections_active 3
"#;

    #[test]
    fn exposition_is_read_into_a_sample() {
        let s = parse_exposition(EXPOSITION, 100);
        assert_eq!(s.at, 100);
        assert_eq!(s.requests, 100.0);
        assert_eq!(s.errors_5xx, 4.0);
        assert_eq!(s.errors_4xx, 6.0);
        assert_eq!(
            s.latency_buckets,
            vec![(0.1, 60.0), (1.0, 100.0), (f64::INFINITY, 100.0)]
        );
        assert_eq!((s.downloads, s.uploads, s.auth_failures), (7.0, 2.0, 3.0));
        assert_eq!((s.scans, s.scan_failures), (6.0, 1.0));
        assert_eq!(s.storage_used_bytes, Some(1024.0));
        assert_eq!(
            s.artifacts,
            Some(12.0),
            "the deprecated _total gauge is not added in"
        );
        assert_eq!(s.scan_queue_pending, Some(4.0));
        assert_eq!(s.db_connections_active, Some(3.0));
        assert_eq!(s.users, None);
    }

    #[test]
    fn labels_with_escapes_parse() {
        let labels = parse_labels(r#"a="x\"y",b="1\\2",c="l\n2""#);
        assert_eq!(
            labels,
            vec![
                ("a".into(), "x\"y".into()),
                ("b".into(), "1\\2".into()),
                ("c".into(), "l\n2".into())
            ]
        );
        assert_eq!(parse_line("broken"), None);
        assert_eq!(parse_line("# TYPE x counter"), None);
        assert_eq!(
            parse_line("x NaN").map(|(n, _, v)| (n, v.is_nan())),
            Some(("x", true))
        );
    }

    #[test]
    fn counters_that_go_down_were_reset() {
        assert_eq!(growth(10.0, 15.0), 5.0);
        assert_eq!(growth(10.0, 3.0), 3.0);
    }

    fn with_buckets(at: i64, buckets: &[(f64, f64)]) -> Sample {
        Sample {
            at,
            latency_buckets: buckets.to_vec(),
            ..Sample::default()
        }
    }

    #[test]
    fn p95_interpolates_inside_its_bucket() {
        let before = with_buckets(0, &[(0.1, 0.0), (1.0, 0.0), (f64::INFINITY, 0.0)]);
        // 100 requests: 50 under 100 ms, 50 between 100 ms and 1 s.
        let after = with_buckets(60, &[(0.1, 50.0), (1.0, 100.0), (f64::INFINITY, 100.0)]);
        let p95 = p95_between(&before, &after).unwrap();
        assert!((p95 - 0.91).abs() < 1e-9, "{p95}");
        assert_eq!(p95_between(&after, &after), None, "no request in between");
        // Everything above the last finite bound: report that bound.
        let slow = with_buckets(120, &[(0.1, 50.0), (1.0, 100.0), (f64::INFINITY, 200.0)]);
        assert_eq!(p95_between(&after, &slow), Some(1.0));
    }

    fn reading(at: i64, requests: f64, errors: f64, downloads: f64) -> Sample {
        Sample {
            at,
            requests,
            errors_5xx: errors,
            downloads,
            ..Sample::default()
        }
    }

    #[test]
    fn summary_rates_use_the_five_minute_window() {
        let history: Vec<Sample> = (0..10)
            .map(|m| reading(m * 60, m as f64 * 100.0, m as f64, m as f64))
            .collect();
        let now = reading(600, 1000.0, 20.0, 10.0);
        let summary = summarize(&history, &now);
        assert!(summary.enabled);
        // Baseline is the reading at 300 s: 500 requests in 300 s.
        assert_eq!(summary.current.rate_window_seconds, 300);
        assert_eq!(summary.current.requests_per_minute, Some(100.0));
        assert_eq!(summary.current.error_rate, Some(15.0 / 500.0));
        // Less than an hour of history: counts cover all of it.
        assert_eq!(summary.current.count_window_seconds, 600);
        assert_eq!(summary.current.downloads, 10.0);
        assert_eq!(summary.series.len(), 10);
        assert_eq!(summary.series.last().unwrap().requests, 100.0);
        assert_eq!(summary.series.last().unwrap().errors_5xx, 11.0);
    }

    #[test]
    fn a_fresh_process_has_no_rates_yet() {
        let now = reading(60, 5.0, 0.0, 0.0);
        let summary = summarize(&[], &now);
        assert_eq!(summary.current.rate_window_seconds, 0);
        assert_eq!(summary.current.requests_per_minute, None);
        assert!(summary.series.is_empty());
        assert!(!MetricsSummary::disabled(1).enabled);
    }

    #[test]
    fn the_ring_buffer_keeps_a_day() {
        for i in 0..(HISTORY_LEN as i64 + 5) {
            record(reading(i, 0.0, 0.0, 0.0));
        }
        let history = HISTORY.lock().unwrap();
        assert_eq!(history.len(), HISTORY_LEN);
        assert_eq!(history.front().unwrap().at, 5);
    }
}
