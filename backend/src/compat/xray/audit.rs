//! The Xray audit log (`compat_xr_audit_log`, migration 1252; plan task 9.3,
//! REQ-XRAY-DATA-007, 114, best effort 130).
//!
//! Governance events are written by the watch, policy, ignore-rule, webhook
//! and report routes ([`record`]). The admin routes read them:
//!
//! - `GET audit_logs/enabled` → `{"enabled":true}`.
//! - `POST audit_logs/search` → `{"data":[...],"total_count","offset"}`.
//!   The body carries the filters (`search_query`, `from`/`to`, `order_by`,
//!   `direction`); paging comes from the URL (`num_of_rows`, `page_num`,
//!   `offset`; default page size 100) and the same keys in the body are
//!   ignored. `total_count` counts this page; `offset` is where the next page
//!   starts, `-1` when the page is not full.
//! - `POST audit_logs/export` → a zip with `audit_logs_<ts>Z.csv` of every
//!   matching event (the same filters, no paging).
//! - `DELETE audit_logs/purge_all` → empty `200` once every event is gone.
//!
//! The original's "audit condition expression language" is not documented,
//! and every form the trial was sent was refused, so a non-empty
//! `search_query` is always refused as `invalid_search_query`.

use std::collections::HashMap;

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::xray::projects::db_error;
use crate::compat::xray::wire::XrayAdmin;

pub const WATCH_CREATED: &str = "watchCreated";
pub const WATCH_UPDATED: &str = "watchUpdated";
pub const WATCH_DELETED: &str = "watchDeleted";
pub const POLICY_CREATED: &str = "policyCreated";
pub const POLICY_UPDATED: &str = "policyUpdated";
pub const POLICY_DELETED: &str = "policyDeleted";
pub const IGNORE_RULE_CREATED: &str = "ignoreRuleCreated";
pub const IGNORE_RULE_DELETED: &str = "ignoreRuleDeleted";
pub const WEBHOOK_CREATED: &str = "webhookCreated";
pub const WEBHOOK_UPDATED: &str = "webhookUpdated";
pub const WEBHOOK_DELETED: &str = "webhookDeleted";
pub const REPORT_CREATED: &str = "reportCreated";
pub const REPORT_DELETED: &str = "reportDeleted";

/// `400` for a filter of the wrong type or an unparseable time.
pub const BAD_FILTERS: &str = "Failed to parse request filters params";
/// The page size without `num_of_rows`.
pub const DEFAULT_ROWS: i64 = 100;
/// The largest page served.
pub const MAX_ROWS: i64 = 10_000;
/// The most rows one export holds.
pub const MAX_EXPORT: i64 = 100_000;

/// Records one event. A failure is logged, never returned: the audit log
/// does not decide whether the change itself succeeds.
pub async fn record(db: &StorePool, event: &str, subject: &str, details: Value, user: &str) {
    let done = arsenal_store::query(
        "INSERT INTO compat_xr_audit_log (event_name, event_subject, event_details, triggered_by)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(event)
    .bind(subject)
    .bind(details)
    .bind(user)
    .execute(db)
    .await;
    if let Err(e) = done {
        tracing::warn!(error = %e, event, subject, "compat xray audit log write failed");
    }
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/audit_logs/enabled", get(enabled))
        .route("/xray/api/v1/audit_logs/search", post(search))
        .route("/xray/api/v1/audit_logs/export", post(export))
        .route("/xray/api/v1/audit_logs/purge_all", delete(purge_all))
}

// ---------------------------------------------------------------------------
// The request model (pure)
// ---------------------------------------------------------------------------

/// One failed field of a validation problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub field: &'static str,
    pub code: &'static str,
    pub message: &'static str,
}

/// Why a search body was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// `400 {"error":"Failed to parse request filters params"}`.
    Filters,
    /// The `400` validation problem document.
    Invalid(Vec<FieldError>),
}

impl Refusal {
    pub fn into_response(self) -> Response {
        match self {
            Self::Filters => XrayError::new(StatusCode::BAD_REQUEST, BAD_FILTERS).into_response(),
            Self::Invalid(errors) => (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/problem+json")],
                Json(problem_doc(&errors)),
            )
                .into_response(),
        }
    }
}

/// The validation problem document for `errors`.
pub fn problem_doc(errors: &[FieldError]) -> Value {
    json!({
        "type": "/xray/api/v1/errors/validation",
        "title": "Validation Error",
        "status": 400,
        "detail": "One or more fields failed validation",
        "errors": errors.iter().map(|e| json!({
            "field": e.field,
            "code": e.code,
            "message": e.message,
        })).collect::<Vec<_>>(),
    })
}

/// The sortable columns: wire name → SQL column.
const COLUMNS: &[(&str, &str)] = &[
    ("id", "id"),
    ("event_name", "event_name"),
    ("event_subject", "event_subject"),
    ("occurred_at", "occurred_at"),
    ("triggered_by", "triggered_by"),
    ("correlation_id", "correlation_id"),
];

/// The filters of a search or export body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filters {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// A column of [`COLUMNS`] (its SQL name).
    pub order_by: &'static str,
    pub ascending: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            from: None,
            to: None,
            order_by: "occurred_at",
            ascending: false,
        }
    }
}

/// A string field: absent or `null` is `None`; another type is refused.
fn text<'a>(body: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, Refusal> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(Refusal::Filters),
    }
}

fn time(body: &Map<String, Value>, key: &str) -> Result<Option<DateTime<Utc>>, Refusal> {
    match text(body, key)?.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => DateTime::parse_from_rfc3339(s)
            .map(|t| Some(t.with_timezone(&Utc)))
            .map_err(|_| Refusal::Filters),
    }
}

/// Parses a search or export body (empty means `{}`).
pub fn parse_filters(body: &[u8]) -> Result<Filters, Refusal> {
    let body: Map<String, Value> = if body.iter().all(u8::is_ascii_whitespace) {
        Map::new()
    } else {
        match serde_json::from_slice(body) {
            Ok(Value::Object(m)) => m,
            _ => return Err(Refusal::Filters),
        }
    };
    let from = time(&body, "from")?;
    let to = time(&body, "to")?;
    let query = text(&body, "search_query")?;
    let order = text(&body, "order_by")?;
    let direction = text(&body, "direction")?;

    let mut errors = Vec::new();
    if query.is_some_and(|q| !q.trim().is_empty()) {
        errors.push(FieldError {
            field: "search_query",
            code: "invalid_search_query",
            message: "search query could not be parsed",
        });
    }
    let order_by = match order.map(str::trim).filter(|s| !s.is_empty()) {
        None => Some("occurred_at"),
        Some(o) => COLUMNS.iter().find(|(k, _)| *k == o).map(|(_, c)| *c),
    };
    if order_by.is_none() {
        errors.push(FieldError {
            field: "order_by",
            code: "invalid_order_by",
            message: "order by must be one of the audit log columns",
        });
    }
    let ascending = match direction {
        None => Some(false),
        Some("asc") => Some(true),
        Some("desc") => Some(false),
        Some(_) => None,
    };
    if ascending.is_none() {
        errors.push(FieldError {
            field: "direction",
            code: "invalid_direction",
            message: "direction must be asc or desc",
        });
    }
    if !errors.is_empty() {
        return Err(Refusal::Invalid(errors));
    }
    Ok(Filters {
        from,
        to,
        order_by: order_by.unwrap_or("occurred_at"),
        ascending: ascending.unwrap_or(false),
    })
}

/// The page of a search, read from the URL query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paging {
    pub start: i64,
    pub rows: i64,
}

/// `num_of_rows` (default 100), then `offset` or else `page_num` (1-based).
/// A value that is not a positive number is left at its default.
pub fn paging(q: &HashMap<String, String>) -> Paging {
    let num = |k: &str| q.get(k).and_then(|v| v.trim().parse::<i64>().ok());
    let rows = num("num_of_rows")
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_ROWS)
        .min(MAX_ROWS);
    let start = match num("offset").filter(|n| *n >= 0) {
        Some(o) => o,
        None => (num("page_num").filter(|n| *n > 0).unwrap_or(1) - 1).saturating_mul(rows),
    };
    Paging { start, rows }
}

/// Where the next page starts: `-1` once a page is not full.
pub fn next_offset(p: Paging, got: usize) -> i64 {
    if got as i64 >= p.rows {
        p.start + got as i64
    } else {
        -1
    }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct Event {
    pub id: Uuid,
    pub event_name: String,
    pub event_subject: String,
    pub event_details: Value,
    pub occurred_at: DateTime<Utc>,
    pub triggered_by: String,
    pub correlation_id: Uuid,
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl Event {
    pub fn doc(&self) -> Value {
        json!({
            "id": self.id.to_string(),
            "eventName": self.event_name,
            "eventSubject": self.event_subject,
            "eventDetails": self.event_details,
            "occurredAt": stamp(self.occurred_at),
            "triggeredBy": self.triggered_by,
            "correlationId": self.correlation_id.to_string(),
        })
    }
}

/// The search answer for `events` read at `p`.
pub fn page_doc(events: &[Event], p: Paging) -> Value {
    json!({
        "data": events.iter().map(Event::doc).collect::<Vec<_>>(),
        "total_count": events.len(),
        "offset": next_offset(p, events.len()),
    })
}

/// One CSV field, quoted when it needs to be.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The export CSV.
pub fn csv(events: &[Event]) -> String {
    let mut out = String::from(
        "id,event_name,event_subject,event_details,occurred_at,triggered_by,correlation_id\n",
    );
    for e in events {
        let fields = [
            e.id.to_string(),
            e.event_name.clone(),
            e.event_subject.clone(),
            e.event_details.to_string(),
            stamp(e.occurred_at),
            e.triggered_by.clone(),
            e.correlation_id.to_string(),
        ];
        let line: Vec<String> = fields.iter().map(|f| csv_field(f)).collect();
        out.push_str(&line.join(","));
        out.push('\n');
    }
    out
}

/// `audit_logs_<YYYY-MM-DD>T<hh-mm-ss>Z.csv`.
pub fn export_name(at: DateTime<Utc>) -> String {
    format!("audit_logs_{}.csv", at.format("%Y-%m-%dT%H-%M-%SZ"))
}

async fn load(
    db: &StorePool,
    f: &Filters,
    start: i64,
    rows: i64,
) -> arsenal_store::Result<Vec<Event>> {
    let dir = if f.ascending { "ASC" } else { "DESC" };
    // `order_by` is one of the fixed column names of [`COLUMNS`].
    let sql = format!(
        "SELECT id, event_name, event_subject, event_details, occurred_at, triggered_by,
                correlation_id
           FROM compat_xr_audit_log
          WHERE ($1::timestamptz IS NULL OR occurred_at >= $1)
            AND ($2::timestamptz IS NULL OR occurred_at <= $2)
          ORDER BY {col} {dir}, occurred_at {dir}, id {dir}
          LIMIT $3 OFFSET $4",
        col = f.order_by,
    );
    arsenal_store::query_as::<_, Event>(arsenal_store::AssertSqlSafe(sql))
        .bind(f.from)
        .bind(f.to)
        .bind(rows)
        .bind(start)
        .fetch_all(db)
        .await
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn enabled(_admin: XrayAdmin) -> Response {
    Json(json!({ "enabled": true })).into_response()
}

async fn search(
    State(state): State<SharedState>,
    _admin: XrayAdmin,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let f = match parse_filters(&body) {
        Ok(f) => f,
        Err(r) => return r.into_response(),
    };
    let p = paging(&q);
    match load(&state.db, &f, p.start, p.rows).await {
        Ok(events) => Json(page_doc(&events, p)).into_response(),
        Err(e) => db_error(e).into_response(),
    }
}

async fn export(State(state): State<SharedState>, _admin: XrayAdmin, body: Bytes) -> Response {
    let f = match parse_filters(&body) {
        Ok(f) => f,
        Err(r) => return r.into_response(),
    };
    let events = match load(&state.db, &f, 0, MAX_EXPORT).await {
        Ok(e) => e,
        Err(e) => return db_error(e).into_response(),
    };
    let now = Utc::now();
    let entries = vec![(export_name(now), csv(&events).into_bytes())];
    match crate::compat::scan::sbom::export::zip(&entries) {
        Ok(zip) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/zip".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!(
                        "attachment; filename=\"audit_logs_{}.zip\"",
                        now.format("%Y-%m-%dT%H-%M-%SZ")
                    ),
                ),
            ],
            zip,
        )
            .into_response(),
        Err(e) => {
            tracing::warn!(error = %e, "compat xray audit export zip failed");
            XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
                .into_response()
        }
    }
}

async fn purge_all(State(state): State<SharedState>, _admin: XrayAdmin) -> Response {
    match arsenal_store::query("DELETE FROM compat_xr_audit_log")
        .execute(&state.db)
        .await
    {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => db_error(e).into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn fields(r: Refusal) -> Vec<(&'static str, &'static str)> {
        match r {
            Refusal::Invalid(e) => e.iter().map(|e| (e.field, e.code)).collect(),
            Refusal::Filters => panic!("not a validation problem"),
        }
    }

    #[test]
    fn empty_bodies_take_the_defaults() {
        assert_eq!(parse_filters(b""), Ok(Filters::default()));
        assert_eq!(parse_filters(b" {} "), Ok(Filters::default()));
        // Paging keys in the body are ignored.
        assert_eq!(
            parse_filters(br#"{"num_of_rows":2,"limit":2}"#),
            Ok(Filters::default())
        );
    }

    #[test]
    fn order_and_direction_are_read() {
        let f = parse_filters(br#"{"order_by":"event_name","direction":"asc"}"#).unwrap();
        assert_eq!((f.order_by, f.ascending), ("event_name", true));
        let f = parse_filters(br#"{"order_by":"occurred_at"}"#).unwrap();
        assert_eq!((f.order_by, f.ascending), ("occurred_at", false));
    }

    #[test]
    fn the_time_window_is_rfc3339() {
        let f = parse_filters(br#"{"from":"2000-01-01T00:00:00Z","to":"2000-01-01T00:10:00Z"}"#)
            .unwrap();
        assert_eq!(
            f.from,
            Some(Utc.with_ymd_and_hms(2000, 1, 1, 0, 0, 0).unwrap())
        );
        assert_eq!(
            f.to,
            Some(Utc.with_ymd_and_hms(2000, 1, 1, 0, 10, 0).unwrap())
        );
        assert_eq!(parse_filters(br#"{"from":1}"#), Err(Refusal::Filters));
        assert_eq!(
            parse_filters(br#"{"to":"yesterday"}"#),
            Err(Refusal::Filters)
        );
        assert_eq!(parse_filters(b"[1]"), Err(Refusal::Filters));
        assert_eq!(parse_filters(b"{nope"), Err(Refusal::Filters));
    }

    #[test]
    fn every_search_query_is_refused() {
        for q in [
            "bogus(((",
            "eventName=x",
            "eventName:x",
            "eventName = 'x'",
            "event_name == 'x'",
            "eventName like 'x%'",
            "event_name in ('x')",
        ] {
            let body = json!({ "search_query": q }).to_string();
            let r = parse_filters(body.as_bytes()).unwrap_err();
            assert_eq!(
                fields(r),
                vec![("search_query", "invalid_search_query")],
                "{q}"
            );
        }
        assert!(parse_filters(br#"{"search_query":""}"#).is_ok());
    }

    #[test]
    fn bad_order_and_direction_are_problems() {
        let r = parse_filters(br#"{"order_by":"bogus"}"#).unwrap_err();
        assert_eq!(fields(r), vec![("order_by", "invalid_order_by")]);
        let r = parse_filters(br#"{"direction":"sideways"}"#).unwrap_err();
        assert_eq!(fields(r), vec![("direction", "invalid_direction")]);
        let r = parse_filters(br#"{"order_by":"x","direction":"y"}"#).unwrap_err();
        assert_eq!(
            fields(r),
            vec![
                ("order_by", "invalid_order_by"),
                ("direction", "invalid_direction")
            ]
        );
    }

    #[test]
    fn the_problem_document_has_its_shape() {
        let doc = problem_doc(&[FieldError {
            field: "direction",
            code: "invalid_direction",
            message: "m",
        }]);
        assert_eq!(doc["title"], "Validation Error");
        assert_eq!(doc["status"], 400);
        assert!(doc["type"]
            .as_str()
            .unwrap()
            .ends_with("/errors/validation"));
        assert_eq!(doc["detail"], "One or more fields failed validation");
        assert_eq!(doc["errors"][0]["field"], "direction");
        assert_eq!(doc["errors"][0]["code"], "invalid_direction");
    }

    #[test]
    fn paging_comes_from_the_url() {
        assert_eq!(
            paging(&q(&[])),
            Paging {
                start: 0,
                rows: 100
            }
        );
        assert_eq!(
            paging(&q(&[("num_of_rows", "2"), ("page_num", "2")])),
            Paging { start: 2, rows: 2 }
        );
        assert_eq!(
            paging(&q(&[("num_of_rows", "2"), ("offset", "7")])),
            Paging { start: 7, rows: 2 }
        );
        assert_eq!(
            paging(&q(&[("num_of_rows", "0"), ("page_num", "x")])),
            Paging {
                start: 0,
                rows: 100
            }
        );
        assert_eq!(paging(&q(&[("num_of_rows", "999999")])).rows, MAX_ROWS);
    }

    #[test]
    fn the_next_offset_follows_a_full_page() {
        let p = Paging { start: 0, rows: 2 };
        assert_eq!(next_offset(p, 2), 2);
        assert_eq!(next_offset(Paging { start: 2, rows: 2 }, 2), 4);
        assert_eq!(next_offset(p, 1), -1);
        assert_eq!(next_offset(p, 0), -1);
    }

    fn event(name: &str, subject: &str) -> Event {
        Event {
            id: Uuid::nil(),
            event_name: name.into(),
            event_subject: subject.into(),
            event_details: json!({ "a": "b,c" }),
            occurred_at: Utc.with_ymd_and_hms(2026, 12, 16, 10, 11, 12).unwrap(),
            triggered_by: "admin".into(),
            correlation_id: Uuid::nil(),
        }
    }

    #[test]
    fn a_page_counts_its_own_rows() {
        let doc = page_doc(
            &[event(WATCH_CREATED, "w1"), event(POLICY_CREATED, "p1")],
            Paging { start: 0, rows: 2 },
        );
        assert_eq!(doc["total_count"], 2);
        assert_eq!(doc["offset"], 2);
        assert_eq!(doc["data"][0]["eventName"], "watchCreated");
        assert_eq!(doc["data"][0]["eventSubject"], "w1");
        assert_eq!(doc["data"][0]["occurredAt"], "2026-12-16T10:11:12.000Z");
        assert_eq!(doc["data"][0]["triggeredBy"], "admin");
        for k in ["id", "eventDetails", "correlationId"] {
            assert!(doc["data"][0].get(k).is_some(), "{k}");
        }
        let empty = page_doc(
            &[],
            Paging {
                start: 0,
                rows: 100,
            },
        );
        assert_eq!(empty, json!({ "data": [], "total_count": 0, "offset": -1 }));
    }

    #[test]
    fn the_export_is_quoted_csv() {
        let out = csv(&[event(WATCH_CREATED, "a\"b")]);
        let mut lines = out.lines();
        assert!(lines.next().unwrap().starts_with("id,event_name,"));
        let row = lines.next().unwrap();
        assert!(row.contains(",watchCreated,\"a\"\"b\","), "{row}");
        assert!(row.contains("\"{\"\"a\"\":\"\"b,c\"\"}\""), "{row}");
        assert_eq!(
            export_name(Utc.with_ymd_and_hms(2026, 12, 16, 10, 11, 12).unwrap()),
            "audit_logs_2026-12-16T10-11-12Z.csv"
        );
    }

    #[test]
    fn refusals_answer_400() {
        assert_eq!(
            Refusal::Filters.into_response().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            Refusal::Invalid(vec![]).into_response().status(),
            StatusCode::BAD_REQUEST
        );
    }
}
