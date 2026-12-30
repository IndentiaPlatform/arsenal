//! System log viewer of the Artifactory UI (REQ-INTEGRATIONS-020). Only the
//! live logs are routed here; the log files are
//! `compat::platform::ui::af_security`'s:
//!
//! - `GET /artifactory/ui/systemlogs/initialize` → the four log names and
//!   `refreshRateSecs: 10`;
//! - `GET /artifactory/ui/systemlogs/logData?id=<log>&offset=<n>` →
//!   `{logContent, lastUpdateModified, lastUpdateLabel}`, an unknown log
//!   `404` `{"error":"Log named <id> not found!"}`;
//! - `GET /artifactory/ui/systemlogs/downloadFile?id=<log>` → the whole log as
//!   `application/octet-stream`;
//! - live logs, `GET /artifactory/ui/v1/system/logs/config|data?id=<log>`:
//!   the self-hosted answer (`200`), with `data` limited to one call per
//!   caller per refresh interval (`429` "Refresh rate exceeded.").
//!
//! The fork writes its log to stdout, not to Artifactory's four files. The
//! content comes from `<COMPAT_SYSTEM_LOG_DIR>/<log>` when that directory is
//! configured and the file exists; otherwise a known log is served empty
//! (`lastUpdateModified: 0`). Admin only, like the original.

use std::collections::HashMap;
use std::io::SeekFrom;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::{
    body::Body,
    extract::Query,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::compat::auth::CompatAdmin;

/// The logs the original offers, in its order.
pub const LOG_NAMES: [&str; 4] = [
    "artifactory-service.log",
    "artifactory-access.log",
    "artifactory-import-export.log",
    "artifactory-request.log",
];

/// Seconds between two live-log `data` calls of one caller.
pub const REFRESH_RATE_SECS: u64 = 10;

/// At most this much of a log goes into one `logData` answer (the tail).
const READ_CAP: u64 = 256 * 1024;

/// Directory holding files named like [`LOG_NAMES`].
const LOG_DIR_ENV: &str = "COMPAT_SYSTEM_LOG_DIR";

/// The live-log routes. `systemlogs/{initialize,logData,downloadFile}` are
/// `compat::platform::ui::af_security`'s (REQ-ACCESS-108).
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/artifactory/ui/v1/system/logs/config", get(live_config))
        .route("/artifactory/ui/v1/system/logs/data", get(live_data))
}

// ------------------------------------------------------------ pure model ----

#[derive(Debug, Default, Deserialize)]
pub struct LogQuery {
    id: Option<String>,
    offset: Option<String>,
}

/// The requested log, if it is one of [`LOG_NAMES`]; otherwise the original's
/// `404` (with an empty name when `id` is absent).
pub fn known_log(id: Option<&str>) -> Result<&'static str, Response> {
    let id = id.unwrap_or_default();
    LOG_NAMES.iter().copied().find(|n| *n == id).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Log named {id} not found!") })),
        )
            .into_response()
    })
}

/// `{"errors":[{"status":..,"message":..}]}` with the keys in the original's
/// order (`serde_json::Value` would sort them).
pub fn ordered_errors(status: StatusCode, message: &str) -> Response {
    let body = format!(
        r#"{{"errors":[{{"status":{},"message":{}}}]}}"#,
        status.as_u16(),
        Value::String(message.to_string())
    );
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        Body::from(body),
    )
        .into_response()
}

/// The `offset` parameter; anything unparsable reads from the start.
pub fn parse_offset(raw: Option<&str>) -> u64 {
    raw.and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0)
}

/// Where to start reading a log of `len` bytes: at `offset`, but never more
/// than [`READ_CAP`] before the end.
pub fn read_start(len: u64, offset: u64) -> u64 {
    offset.max(len.saturating_sub(READ_CAP)).min(len)
}

/// `lastUpdateModified` (epoch milliseconds) and `lastUpdateLabel` of a log.
pub fn update_stamp(modified: Option<SystemTime>) -> (u64, String) {
    let Some(ms) = modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
    else {
        return (0, String::new());
    };
    let label = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms as i64)
        .map(|t| t.format("%d-%m-%y %H:%M:%S").to_string())
        .unwrap_or_default();
    (ms, label)
}

/// One live-log `data` call per caller per interval.
#[derive(Debug)]
pub struct RefreshGate {
    interval: Duration,
    last: Mutex<HashMap<String, Instant>>,
}

impl RefreshGate {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: Mutex::new(HashMap::new()),
        }
    }

    /// `true` when `caller` may read now (and records the call).
    pub fn admit(&self, caller: &str, now: Instant) -> bool {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let interval = self.interval;
        last.retain(|_, t| now.saturating_duration_since(*t) < interval);
        if last.contains_key(caller) {
            return false;
        }
        last.insert(caller.to_string(), now);
        true
    }
}

fn gate() -> &'static RefreshGate {
    static GATE: OnceLock<RefreshGate> = OnceLock::new();
    GATE.get_or_init(|| RefreshGate::new(Duration::from_secs(REFRESH_RATE_SECS)))
}

// ------------------------------------------------------------------- I/O ----

fn log_path(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os(LOG_DIR_ENV).filter(|d| !d.is_empty())?;
    Some(PathBuf::from(dir).join(name))
}

/// `{logContent, lastUpdateModified, lastUpdateLabel}` of a log from `offset`.
async fn log_view(name: &str, offset: u64) -> Value {
    let (content, modified) = match log_path(name) {
        Some(path) => read_tail(&path, offset).await.unwrap_or_default(),
        None => Default::default(),
    };
    let (ms, label) = update_stamp(modified);
    json!({ "logContent": content, "lastUpdateModified": ms, "lastUpdateLabel": label })
}

async fn read_tail(
    path: &std::path::Path,
    offset: u64,
) -> std::io::Result<(String, Option<SystemTime>)> {
    let mut file = tokio::fs::File::open(path).await?;
    let meta = file.metadata().await?;
    let start = read_start(meta.len(), offset);
    file.seek(SeekFrom::Start(start)).await?;
    let mut buf = Vec::new();
    file.take(READ_CAP).read_to_end(&mut buf).await?;
    Ok((
        String::from_utf8_lossy(&buf).into_owned(),
        meta.modified().ok(),
    ))
}

// -------------------------------------------------------------- handlers ----

fn log_list() -> Value {
    json!({ "logs": LOG_NAMES, "refreshRateSecs": REFRESH_RATE_SECS })
}

async fn live_config(_: CompatAdmin) -> Json<Value> {
    Json(log_list())
}

async fn live_data(CompatAdmin(user): CompatAdmin, Query(q): Query<LogQuery>) -> Response {
    let name = match known_log(q.id.as_deref()) {
        Ok(name) => name,
        Err(resp) => return resp,
    };
    if !gate().admit(&user.username, Instant::now()) {
        return ordered_errors(StatusCode::TOO_MANY_REQUESTS, "Refresh rate exceeded.");
    }
    Json(log_view(name, parse_offset(q.offset.as_deref())).await).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use crate::compat::auth::CompatPrincipal;
    use crate::models::access_scope::AccessScope;
    use axum::body::to_bytes;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn body_of(resp: Response) -> (StatusCode, Vec<u8>) {
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        (status, body.to_vec())
    }

    async fn call(path: &str, principal: Option<CompatPrincipal>) -> Response {
        let mut req = Request::builder().uri(path).body(Body::empty()).unwrap();
        if let Some(p) = principal {
            req.extensions_mut().insert(p);
        }
        routes::<()>().oneshot(req).await.unwrap()
    }

    fn admin(name: &str) -> Option<CompatPrincipal> {
        Some(CompatPrincipal::User(AuthExtension {
            username: name.into(),
            is_admin: true,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        }))
    }

    #[test]
    fn unknown_log_is_404_with_its_name() {
        assert_eq!(
            known_log(Some("artifactory-request.log")).unwrap(),
            "artifactory-request.log"
        );
        assert_eq!(
            known_log(Some("x.log")).unwrap_err().status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn not_found_bodies() {
        let (status, body) = body_of(known_log(Some("nope.log")).unwrap_err()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, br#"{"error":"Log named nope.log not found!"}"#);
        let (_, body) = body_of(known_log(None).unwrap_err()).await;
        assert_eq!(body, br#"{"error":"Log named  not found!"}"#);
    }

    #[tokio::test]
    async fn errors_keep_status_before_message() {
        let (status, body) = body_of(ordered_errors(
            StatusCode::TOO_MANY_REQUESTS,
            "Refresh rate exceeded.",
        ))
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            body,
            br#"{"errors":[{"status":429,"message":"Refresh rate exceeded."}]}"#
        );
    }

    #[test]
    fn offsets_and_tail() {
        assert_eq!(parse_offset(None), 0);
        assert_eq!(parse_offset(Some("x")), 0);
        assert_eq!(parse_offset(Some("12")), 12);
        assert_eq!(read_start(100, 0), 0);
        assert_eq!(read_start(100, 40), 40);
        assert_eq!(read_start(100, 400), 100);
        assert_eq!(read_start(READ_CAP + 10, 0), 10);
    }

    #[test]
    fn stamps() {
        assert_eq!(update_stamp(None), (0, String::new()));
        let t = UNIX_EPOCH + Duration::from_millis(1_764_633_600_123);
        let (ms, label) = update_stamp(Some(t));
        assert_eq!(ms, 1_764_633_600_123);
        assert_eq!(label, "02-12-25 00:00:00");
    }

    #[test]
    fn refresh_gate_is_per_caller_and_interval() {
        let g = RefreshGate::new(Duration::from_secs(10));
        let t0 = Instant::now();
        assert!(g.admit("a", t0));
        assert!(!g.admit("a", t0 + Duration::from_secs(9)));
        assert!(g.admit("b", t0 + Duration::from_secs(9)));
        assert!(g.admit("a", t0 + Duration::from_secs(10)));
    }

    #[tokio::test]
    async fn live_config_lists_the_four_logs() {
        // `systemlogs/initialize` (same list) is `platform::ui::af_security`'s.
        let (status, body) =
            body_of(call("/artifactory/ui/v1/system/logs/config", admin("u")).await).await;
        assert_eq!(status, StatusCode::OK);
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["logs"].as_array().unwrap().len(), 4);
        assert_eq!(v["refreshRateSecs"], 10);
    }

    #[tokio::test]
    async fn anonymous_is_refused() {
        let resp = call("/artifactory/ui/v1/system/logs/config", None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn live_data_reads_the_log() {
        // `systemlogs/{logData,downloadFile}` are `platform::ui::af_security`'s.
        let (status, body) = body_of(
            call(
                "/artifactory/ui/v1/system/logs/data?id=artifactory-request.log&offset=0",
                admin("live-read-test-user"),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let v: Value = serde_json::from_slice(&body).unwrap();
        for k in ["logContent", "lastUpdateModified", "lastUpdateLabel"] {
            assert!(v.get(k).is_some(), "{k}: {v}");
        }
    }

    #[tokio::test]
    async fn live_data_checks_the_name_then_the_rate() {
        let who = "live-data-test-user";
        let resp = call("/artifactory/ui/v1/system/logs/data", admin(who)).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let path = "/artifactory/ui/v1/system/logs/data?id=artifactory-request.log";
        assert_eq!(call(path, admin(who)).await.status(), StatusCode::OK);
        let (status, body) = body_of(call(path, admin(who)).await).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            body,
            br#"{"errors":[{"status":429,"message":"Refresh rate exceeded."}]}"#
        );
        let resp = call("/artifactory/ui/v1/system/logs/config", admin(who)).await;
        assert_eq!(resp.status(), StatusCode::OK);
    }
}
