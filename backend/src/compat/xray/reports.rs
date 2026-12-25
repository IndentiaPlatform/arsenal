//! Xray reports over HTTP (plan task 6.1; REQ-XRAY-DATA-040-045, 080-089;
//! REQ-XRAY-POLICIES-030/031/068/082). Every route needs Manage Reports
//! ([`ReportsUser`]: a non-admin gets `403` with an empty body).
//!
//! - `POST /xray/api/v1/reports/<kind>` (`vulnerabilities`, `licenses`,
//!   `operationalRisks`, `violations`, `cveSearch`) validates the request
//!   ([`model::validate`]), stores it and answers
//!   `{"report_id","status":"pending"}`; the rows are produced in the
//!   background ([`crate::compat::scan::report`]).
//! - `GET|DELETE /xray/api/v1/reports/<id>`, `POST /reports/abort/<id>`,
//!   `GET /reports/<kind>/spec/<id>`, `GET /reports/summary/<id>`,
//!   `GET /reports/export/<id>?file_name=&format=json|csv|pdf`,
//!   `GET /reports/vulnerabilitiesFiltersCount/<id>`.
//! - `POST /xray/api/v1/reports` lists every report but CVE searches,
//!   `POST /reports/cveSearchList` lists those; both need the pagination
//!   parameters.
//! - `POST /xray/api/v{1,2}/reports/<kind>/<id>` reads the rows, paged.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::later::edge::router_404;
use crate::compat::scan::report as job;
use crate::compat::xray::audit;
use crate::compat::xray::report_model::{self as model, Kind, Report};
use crate::compat::xray::report_rows;
use crate::compat::xray::summary::internal;
use crate::compat::xray::wire::{info, parse_object, BodyError, Page, ReportsUser};

type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/reports", post(list))
        .route(
            "/xray/api/v1/reports/{seg}",
            post(create).get(details).delete(remove),
        )
        .route(
            "/xray/api/v1/reports/{seg}/{id}",
            post(post_sub).get(get_sub),
        )
        .route("/xray/api/v1/reports/{seg}/spec/{id}", get(spec))
        .route("/xray/api/v2/reports/{seg}/{id}", post(content_v2))
}

/// Starts the jobs of reports a restart left unfinished.
pub fn install(state: &SharedState) {
    job::resume(state);
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

#[derive(arsenal_store::FromRow)]
struct StoredRow {
    id: i64,
    kind: String,
    name: String,
    request: Value,
    status: String,
    total_artifacts: i32,
    processed_artifacts: i32,
    number_of_rows: i32,
    author: String,
    aborting_user: Option<String>,
    error: Option<String>,
    start_time: DateTime<Utc>,
    end_time: Option<DateTime<Utc>>,
}

impl StoredRow {
    fn into_report(self) -> Option<Report> {
        Some(Report {
            id: self.id,
            kind: Kind::from_segment(&self.kind)?,
            name: self.name,
            request: self.request,
            status: self.status,
            total_artifacts: self.total_artifacts.into(),
            processed_artifacts: self.processed_artifacts.into(),
            number_of_rows: self.number_of_rows.into(),
            author: self.author,
            aborting_user: self.aborting_user,
            error: self.error,
            start_time: self.start_time,
            end_time: self.end_time,
        })
    }
}

macro_rules! select_reports {
    ($tail:literal) => {
        concat!(
            "SELECT id, kind, name, request, status, total_artifacts, processed_artifacts, \
             jsonb_array_length(rows) AS number_of_rows, author, aborting_user, error, \
             start_time, end_time FROM compat_xr_reports ",
            $tail
        )
    };
}

async fn load(db: &arsenal_store::StorePool, id: i64) -> XResult<Option<Report>> {
    let row: Option<StoredRow> = arsenal_store::query_as(select_reports!("WHERE id = $1"))
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(internal)?;
    Ok(row.and_then(StoredRow::into_report))
}

async fn load_rows(db: &arsenal_store::StorePool, id: i64) -> XResult<Vec<Value>> {
    let rows: Option<Value> =
        arsenal_store::query_scalar("SELECT rows FROM compat_xr_reports WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await
            .map_err(internal)?;
    Ok(match rows {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    })
}

fn parse_id(s: &str) -> Option<i64> {
    s.parse::<i64>().ok().filter(|n| *n > 0)
}

/// The report `seg` names, or `404 <text>`.
async fn existing(db: &arsenal_store::StorePool, seg: &str, text: &str) -> XResult<Report> {
    let found = match parse_id(seg) {
        Some(id) => load(db, id).await?,
        None => None,
    };
    found.ok_or_else(|| XrayError::new(StatusCode::NOT_FOUND, text))
}

fn respond(r: XResult<Response>) -> Response {
    r.unwrap_or_else(IntoResponse::into_response)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn create(
    State(state): State<SharedState>,
    ReportsUser(auth): ReportsUser,
    Path(seg): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if seg == "cveSearchList" {
        return respond(list_kind(&state, &query, true).await);
    }
    let Some(kind) = Kind::from_segment(&seg) else {
        return router_404();
    };
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            // `versions` is read before validation drops it from the echo.
            let listed = model::listed_versions(&body);
            let request = model::validate(kind, body)?;
            for (build, versions) in listed {
                let mut missing = Vec::new();
                for v in versions {
                    if !job::build_version_exists(&state.db, &build, &v)
                        .await
                        .map_err(internal)?
                    {
                        missing.push(v);
                    }
                }
                if !missing.is_empty() {
                    return Err(model::versions_not_found(&build, &missing));
                }
            }
            let name = request
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let id: i64 = arsenal_store::query_scalar(
                "INSERT INTO compat_xr_reports (kind, name, request, author) \
                 VALUES ($1, $2, $3, $4) RETURNING id",
            )
            .bind(kind.segment())
            .bind(&name)
            .bind(Value::Object(request))
            .bind(&auth.username)
            .fetch_one(&state.db)
            .await
            .map_err(internal)?;
            audit::record(
                &state.db,
                audit::REPORT_CREATED,
                &name,
                json!({ "report_id": id, "type": kind.segment() }),
                &auth.username,
            )
            .await;
            job::spawn(state.clone(), id);
            Ok(Json(json!({ "report_id": id, "status": "pending" })).into_response())
        }
        .await,
    )
}

async fn list(
    State(state): State<SharedState>,
    ReportsUser(_): ReportsUser,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    respond(list_kind(&state, &query, false).await)
}

async fn list_kind(
    state: &SharedState,
    query: &HashMap<String, String>,
    cve: bool,
) -> XResult<Response> {
    let page = Page::required(query)?;
    let rows: Vec<StoredRow> =
        arsenal_store::query_as(select_reports!("WHERE (kind = 'cveSearch') = $1"))
            .bind(cve)
            .fetch_all(&state.db)
            .await
            .map_err(internal)?;
    let mut entries: Vec<Value> = rows
        .into_iter()
        .filter_map(StoredRow::into_report)
        .map(|r| model::details_doc(&r))
        .collect();
    let order_by = query.get("order_by").map(String::as_str).unwrap_or("id");
    let desc = query
        .get("direction")
        .is_some_and(|d| d.eq_ignore_ascii_case("desc"));
    model::sort_reports(&mut entries, order_by, desc);
    let total = entries.len();
    let page_rows = page.slice(&entries).to_vec();
    Ok(Json(json!({ "total_reports": total, "reports": page_rows })).into_response())
}

async fn details(
    State(state): State<SharedState>,
    ReportsUser(_): ReportsUser,
    Path(seg): Path<String>,
) -> Response {
    respond(
        async {
            let r = existing(&state.db, &seg, model::UNKNOWN_REPORT).await?;
            Ok(Json(model::details_doc(&r)).into_response())
        }
        .await,
    )
}

async fn remove(
    State(state): State<SharedState>,
    ReportsUser(auth): ReportsUser,
    Path(seg): Path<String>,
) -> Response {
    respond(
        async {
            let id = parse_id(&seg)
                .ok_or_else(|| XrayError::new(StatusCode::NOT_FOUND, model::NO_SUCH_ID))?;
            let done = arsenal_store::query("DELETE FROM compat_xr_reports WHERE id = $1")
                .bind(id)
                .execute(&state.db)
                .await
                .map_err(internal)?;
            if done.rows_affected() == 0 {
                return Err(XrayError::new(StatusCode::NOT_FOUND, model::NO_SUCH_ID));
            }
            audit::record(
                &state.db,
                audit::REPORT_DELETED,
                &id.to_string(),
                json!({ "report_id": id }),
                &auth.username,
            )
            .await;
            Ok(info(StatusCode::OK, model::DELETED))
        }
        .await,
    )
}

async fn spec(
    State(state): State<SharedState>,
    ReportsUser(_): ReportsUser,
    Path((seg, id)): Path<(String, String)>,
) -> Response {
    if Kind::from_segment(&seg).is_none() {
        return router_404();
    }
    respond(
        async {
            let r = existing(&state.db, &id, model::UNKNOWN_REPORT).await?;
            Ok(Json(model::spec_doc(&r.request)).into_response())
        }
        .await,
    )
}

async fn post_sub(
    State(state): State<SharedState>,
    ReportsUser(auth): ReportsUser,
    Path((seg, id)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if seg == "abort" {
        return respond(abort(&state, &id, &auth.username).await);
    }
    match Kind::from_segment(&seg) {
        Some(kind) => respond(content(&state, kind, &id, &query, &body, false).await),
        None => router_404(),
    }
}

async fn content_v2(
    State(state): State<SharedState>,
    ReportsUser(_): ReportsUser,
    Path((seg, id)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    match Kind::from_segment(&seg) {
        Some(kind) => respond(content(&state, kind, &id, &query, &body, true).await),
        None => router_404(),
    }
}

async fn get_sub(
    State(state): State<SharedState>,
    ReportsUser(_): ReportsUser,
    Path((seg, id)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    respond(
        async {
            match seg.as_str() {
                "export" => export(&state, &id, &query).await,
                "summary" => {
                    let r = existing(&state.db, &id, model::NOT_FOUND).await?;
                    Ok(Json(model::details_doc(&r)).into_response())
                }
                "vulnerabilitiesFiltersCount" => {
                    let r = existing(&state.db, &id, model::UNKNOWN_REPORT).await?;
                    let rows = load_rows(&state.db, r.id).await?;
                    Ok(Json(model::filters_count(&rows)).into_response())
                }
                _ => Ok(router_404()),
            }
        }
        .await,
    )
}

async fn abort(state: &SharedState, seg: &str, user: &str) -> XResult<Response> {
    let r = existing(&state.db, seg, model::NO_SUCH_ID).await?;
    let done = arsenal_store::query(
        "UPDATE compat_xr_reports SET status = 'aborted', aborting_user = $2, end_time = now() \
         WHERE id = $1 AND status IN ('pending', 'running')",
    )
    .bind(r.id)
    .bind(user)
    .execute(&state.db)
    .await
    .map_err(internal)?;
    if done.rows_affected() == 0 {
        return Err(XrayError::new(
            StatusCode::BAD_REQUEST,
            format!("cannot abort report. report is already {}", r.status),
        ));
    }
    Ok(info(StatusCode::OK, model::ABORTED))
}

/// The rows of a report in the form `v2` (or v1) reads them.
fn shaped(kind: Kind, rows: &[Value], v2: bool) -> Vec<Value> {
    rows.iter()
        .map(|r| match (kind, v2) {
            (Kind::Vulnerabilities, false) => model::vuln_v1(r),
            (Kind::Vulnerabilities, true) => model::vuln_v2(r),
            (Kind::Violations, false) => report_rows::violation_v1(r),
            _ => r.clone(),
        })
        .collect()
}

async fn content(
    state: &SharedState,
    kind: Kind,
    seg: &str,
    query: &HashMap<String, String>,
    body: &[u8],
    v2: bool,
) -> XResult<Response> {
    let r = existing(&state.db, seg, model::UNKNOWN_REPORT).await?;
    if r.kind != kind {
        return Err(XrayError::new(StatusCode::NOT_FOUND, model::UNKNOWN_REPORT));
    }
    let page = Page::required(query)?;
    let filters = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        Value::Object(parse_object(body, BodyError::Request)?)
            .get("filters")
            .cloned()
            .unwrap_or(Value::Null)
    };
    let mut rows = load_rows(&state.db, r.id).await?;
    if kind == Kind::Vulnerabilities && filters.is_object() {
        report_rows::vuln_filter_check(&filters, v2)?;
        rows.retain(|row| report_rows::vuln_content_matches(row, &filters, v2));
    }
    let mut rows = if kind == Kind::Violations && v2 {
        report_rows::violation_v2(&rows)
    } else {
        shaped(kind, &rows, v2)
    };
    if let Some(order_by) = query.get("order_by").filter(|o| !o.is_empty()) {
        if kind == Kind::CveSearch && !model::CVE_ROW_FIELDS.contains(&order_by.as_str()) {
            return Err(XrayError::new(StatusCode::BAD_REQUEST, model::BAD_ORDER_BY));
        }
        let desc = query
            .get("direction")
            .is_some_and(|d| d.eq_ignore_ascii_case("desc"));
        model::sort_rows(&mut rows, order_by, desc);
    }
    let total = rows.len();
    let page_rows = page.slice(&rows).to_vec();
    let mut doc = Map::new();
    if kind == Kind::CveSearch {
        doc.insert(
            "cve".into(),
            r.request.get("cve").cloned().unwrap_or(json!("")),
        );
        doc.insert(
            "produced_at".into(),
            json!(r
                .end_time
                .unwrap_or(r.start_time)
                .to_rfc3339_opts(SecondsFormat::Secs, true)),
        );
        doc.insert("created_by".into(), json!(r.author));
    }
    doc.insert("total_rows".into(), json!(total));
    doc.insert("rows".into(), Value::Array(page_rows));
    Ok(Json(Value::Object(doc)).into_response())
}

async fn export(
    state: &SharedState,
    seg: &str,
    query: &HashMap<String, String>,
) -> XResult<Response> {
    let r = existing(&state.db, seg, model::NO_SUCH_ID).await?;
    let format = query
        .get("format")
        .and_then(|f| model::export_format(f))
        .ok_or_else(|| XrayError::new(StatusCode::BAD_REQUEST, model::UNSUPPORTED_EXPORT))?;
    let file_name = query
        .get("file_name")
        .filter(|f| !f.is_empty())
        .cloned()
        .unwrap_or_else(|| r.name.clone());
    let rows = shaped(r.kind, &load_rows(&state.db, r.id).await?, false);
    let zip = model::export_zip(&r.name, &rows, format, &file_name).map_err(internal)?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{file_name}.zip\""),
            ),
        ],
        zip,
    )
        .into_response())
}
