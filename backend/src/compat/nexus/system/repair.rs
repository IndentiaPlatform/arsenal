//! Data repair (reconciliation) plans (N5.9, REQ-NEXUS-SYSTEM-025):
//! `/v1/plan`, `/v1/plan/summary`, `/v1/plan/details`, `/v1/plan/{id}`.
//!
//! A plan is a row of `nexus_repair_plans` (migration 672), one per
//! repository of each selected blob store. Creating plans needs a
//! `blobstore.planReconciliation` task; the plan's `configuration` is that
//! task's configuration (`.id`, `.typeId`, ... plus its properties) with the
//! query parameters applied and the `planStartDate`..`planEndDate` window
//! they describe. The details are the fork's storage scrub findings
//! (migration 249, missing or corrupt objects) of the repository inside the
//! window, copied when the plan is made; a plan with none gets Nexus's single
//! `n/a` detail ("The previous task run did not create any plan records").
//! Plans are made inside the request,
//! so they are listed as soon as the 204 is sent.
//!
//! Executing (`PUT`) needs a `blobstore.executeReconciliationPlan` task and is
//! validated only: the fork repairs scrub findings itself from a verified
//! copy, so there is nothing a plan could add, and an execution changes no
//! data.

use std::collections::HashMap;

use arsenal_store::StorePool;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::schedule::iso;
use super::task_catalog;
use super::tasks::{self, TaskRow};
use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::repos::blobstores;
use crate::compat::nexus::repos::model::DEFAULT_BLOB_STORE;
use crate::models::repository::DELETING_PREFIX;

const PLANS: &str = "/service/rest/v1/plan";
const SUMMARY: &str = "/service/rest/v1/plan/summary";
const DETAILS: &str = "/service/rest/v1/plan/details";
const PLAN: &str = "/service/rest/v1/plan/{id}";

const PLAN_TASK: &str = "blobstore.planReconciliation";
const EXECUTE_TASK: &str = "blobstore.executeReconciliationPlan";
/// The blob store selector meaning "every store".
const ALL_STORES: &str = "(All Blob Stores)";
const PLANNED: &str = "PLANNED";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            PLANS,
            get(list).post(create).put(execute_all).delete(delete_all),
        )
        .route(SUMMARY, get(summary))
        .route(DETAILS, get(details))
        .route(PLAN, get(get_one).put(execute_one).delete(delete_one))
}

// -------------------------------------------------------------------- model

#[derive(Debug, Clone, arsenal_store::FromRow)]
struct PlanRow {
    id: i32,
    repository: Option<String>,
    blob_store: String,
    state: String,
    created: DateTime<Utc>,
    started: Option<DateTime<Utc>>,
    configuration: Value,
}

impl PlanRow {
    /// The list entry (`PlanXO`).
    fn render(&self) -> Value {
        json!({
            "id": self.id,
            "repository": self.repository,
            "blobStore": self.blob_store,
            "state": self.state,
            "started": self.started.map(iso),
            "created": iso(self.created),
            "configuration": self.configuration,
        })
    }

    /// `GET /v1/plan/{id}`: the plan with its details.
    fn render_one(&self, details: &[DetailRow]) -> Value {
        json!({
            "id": self.id,
            "repository": self.repository,
            "state": self.state,
            "created": iso(self.created),
            "configuration": self.configuration,
            "details": details.iter().map(DetailRow::render).collect::<Vec<_>>(),
            "continuationToken": Value::Null,
        })
    }
}

#[derive(Debug, Clone, arsenal_store::FromRow)]
struct DetailRow {
    id: i32,
    plan_id: i32,
    blob_id: String,
    repository: Option<String>,
    date_path_ref: Option<String>,
    path: Option<String>,
    action: String,
    state: String,
    reason: Option<String>,
    asset_name: Option<String>,
}

impl DetailRow {
    fn render(&self) -> Value {
        json!({
            "id": self.id,
            "planId": self.plan_id,
            "blobId": self.blob_id,
            "repository": self.repository,
            "datePathRef": self.date_path_ref,
            "path": self.path,
            "action": self.action,
            "state": self.state,
            "reason": self.reason,
            "assetName": self.asset_name,
        })
    }
}

fn db_error(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

fn no_task(kind: &str) -> NexusError {
    NexusError::validation([("*", format!("No task found for type: {kind}"))])
}

fn plan_not_found(id: &str) -> NexusError {
    NexusError::xo_text(
        StatusCode::NOT_FOUND,
        format!("Plan with id {id} not found"),
    )
}

/// The numeric plan id of a path segment; anything else is not a plan route.
fn plan_id(raw: &str) -> NexusResult<i64> {
    raw.parse::<i64>()
        .map_err(|_| NexusError::siesta(StatusCode::NOT_FOUND))
}

async fn first_task(db: &StorePool, kind: &str) -> NexusResult<TaskRow> {
    tasks::load_all(db, Some(kind))
        .await
        .map_err(db_error)?
        .into_iter()
        .next()
        .ok_or_else(|| no_task(kind))
}

// ------------------------------------------------------------ plan request

/// The `POST /v1/plan` query, as Nexus reads it.
#[derive(Debug, Default, PartialEq, Eq)]
struct PlanRequest {
    blob_stores: Vec<String>,
    repositories: Vec<String>,
    start_date: Option<String>,
    end_date: Option<String>,
    since: Vec<(&'static str, String)>,
}

const SINCE_KEYS: [&str; 3] = ["sinceDays", "sinceHours", "sinceMinutes"];

fn csv(v: Option<&String>) -> Vec<String> {
    v.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

impl PlanRequest {
    fn from_query(q: &HashMap<String, String>) -> Self {
        let present = |k: &str| q.get(k).filter(|v| !v.trim().is_empty()).cloned();
        Self {
            blob_stores: csv(q.get("blobStores")),
            repositories: csv(q.get("repositories")),
            start_date: present("startDate"),
            end_date: present("endDate"),
            since: SINCE_KEYS
                .iter()
                .filter_map(|k| present(k).map(|v| (*k, v)))
                .collect(),
        }
    }
}

/// A date parameter: RFC 3339 or a plain `YYYY-MM-DD` (midnight UTC).
fn parse_date(s: &str) -> Option<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|t| t.and_utc())
}

/// The look-back of `sinceDays` / `sinceHours` / `sinceMinutes` values.
fn since_duration<'a>(
    values: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> NexusResult<Option<Duration>> {
    let mut total: Option<Duration> = None;
    for (key, raw) in values {
        let n: i64 = raw
            .trim()
            .parse()
            .ok()
            .filter(|n| *n >= 0)
            .ok_or_else(|| NexusError::siesta(StatusCode::BAD_REQUEST))?;
        let d = match key {
            "sinceDays" => Duration::days(n),
            "sinceHours" => Duration::hours(n),
            _ => Duration::minutes(n),
        };
        total = Some(total.unwrap_or_else(Duration::zero) + d);
    }
    Ok(total)
}

/// The task's configuration with the request applied, and the window.
fn plan_configuration(
    task: &TaskRow,
    req: &PlanRequest,
    now: DateTime<Utc>,
) -> NexusResult<Map<String, Value>> {
    let kind = task_catalog::lookup(&task.kind);
    let mut cfg = Map::new();
    cfg.insert(".id".into(), Value::String(task.id.to_string()));
    cfg.insert(".name".into(), Value::String(task.name.clone()));
    cfg.insert(".typeId".into(), Value::String(task.kind.clone()));
    if let Some(name) = kind.type_name() {
        cfg.insert(".typeName".into(), Value::String(name.to_string()));
    }
    cfg.insert(".enabled".into(), Value::String(task.enabled.to_string()));
    cfg.insert(
        ".notificationCondition".into(),
        Value::String(task.notification_condition.clone()),
    );
    cfg.insert(".visible".into(), Value::String("true".into()));
    cfg.insert(".exposed".into(), Value::String("true".into()));
    cfg.insert(".recoverable".into(), Value::String("false".into()));
    cfg.insert(
        ".created".into(),
        Value::String(task.created_at.to_rfc3339_opts(SecondsFormat::Millis, true)),
    );
    if let Some(props) = task.properties.as_object() {
        for (k, v) in props {
            if let Some(s) = v.as_str() {
                cfg.insert(k.clone(), Value::String(s.to_string()));
            }
        }
    }
    // a look-back in the request replaces the task's own
    if !req.since.is_empty() || req.start_date.is_some() {
        for k in SINCE_KEYS {
            cfg.remove(k);
        }
        cfg.insert("taskScope".into(), Value::String("duration".into()));
    }
    // Nexus writes all three look-back keys, "0" for the ones not given
    if !req.since.is_empty() {
        for k in SINCE_KEYS {
            let v = req
                .since
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.as_str());
            cfg.insert(k.to_string(), Value::String(v.unwrap_or("0").to_string()));
        }
    }
    if !req.blob_stores.is_empty() {
        cfg.insert(
            "blobstoreName".into(),
            Value::String(req.blob_stores.join(",")),
        );
    }
    if !req.repositories.is_empty() {
        cfg.insert(
            "repositoryName".into(),
            Value::String(req.repositories.join(",")),
        );
    }
    let bad = || NexusError::siesta(StatusCode::BAD_REQUEST);
    let end = match &req.end_date {
        Some(s) => parse_date(s).ok_or_else(bad)?,
        None => now,
    };
    let start = match &req.start_date {
        Some(s) => parse_date(s).ok_or_else(bad)?,
        None => {
            let since = since_duration(
                SINCE_KEYS
                    .iter()
                    .filter_map(|k| cfg.get(*k).and_then(Value::as_str).map(|v| (*k, v))),
            )?;
            match since {
                Some(d) => end - d,
                None => DateTime::<Utc>::UNIX_EPOCH,
            }
        }
    };
    cfg.insert("planStartDate".into(), Value::String(iso(start)));
    cfg.insert("planEndDate".into(), Value::String(iso(end)));
    Ok(cfg)
}

/// The stores a request selects: the named ones, or all for none /
/// `(All Blob Stores)`.
async fn selected_stores(db: &StorePool, req: &PlanRequest) -> NexusResult<Vec<String>> {
    if req.blob_stores.is_empty() || req.blob_stores.iter().any(|s| s == ALL_STORES) {
        return Ok(blobstores::load_all(db)
            .await
            .map_err(db_error)?
            .into_iter()
            .map(|s| s.name)
            .collect());
    }
    Ok(req.blob_stores.clone())
}

/// Repositories (id, name) stored in `store`, optionally restricted by name.
async fn repositories_of(
    db: &StorePool,
    store: &str,
    names: &[String],
) -> Result<Vec<(Uuid, String)>, arsenal_store::Error> {
    arsenal_store::query_as(
        "SELECT r.id, r.key FROM repositories r \
         LEFT JOIN nexus_repo_config c ON c.repository_id = r.id \
         WHERE COALESCE(c.blob_store, $1) = $2 \
           AND NOT starts_with(r.key, $3) \
           AND (cardinality($4::text[]) = 0 OR r.key = ANY($4)) \
         ORDER BY r.key",
    )
    .bind(DEFAULT_BLOB_STORE)
    .bind(store)
    .bind(DELETING_PREFIX)
    .bind(names)
    .fetch_all(db)
    .await
}

/// The detail Nexus records for a run that found nothing to repair.
const NOTHING_TO_DO: &str = "The previous task run did not create any plan records";

/// Record one plan and copy its details from the scrub findings (or the
/// "nothing to do" detail when there are none).
async fn insert_plan(
    db: &StorePool,
    task: Uuid,
    repo: Option<(Uuid, &str)>,
    store: &str,
    cfg: &Map<String, Value>,
    window: (DateTime<Utc>, DateTime<Utc>),
    notify_only: bool,
) -> Result<(), arsenal_store::Error> {
    let mut tx = db.begin().await?;
    let id: i32 = arsenal_store::query_scalar(
        "INSERT INTO nexus_repair_plans (task_id, repository, blob_store, configuration) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(task)
    .bind(repo.map(|(_, n)| n))
    .bind(store)
    .bind(Value::Object(cfg.clone()))
    .fetch_one(&mut *tx)
    .await?;
    let mut found = 0;
    if let Some((repo_id, name)) = repo {
        found = arsenal_store::query(
            "INSERT INTO nexus_repair_plan_details \
               (plan_id, blob_id, repository, date_path_ref, path, action, reason, asset_name) \
             SELECT $1, f.object_id::text, $2, \
                    to_char(f.detected_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
                    to_char(f.detected_at AT TIME ZONE 'UTC', 'YYYY/MM/DD/HH24/MI/'), \
                    $3, f.status, f.storage_key \
             FROM storage_scrub_findings f \
             WHERE f.repository_id = $4 AND f.status IN ('missing', 'corrupt') \
               AND f.detected_at BETWEEN $5 AND $6 \
             ORDER BY f.detected_at, f.id",
        )
        .bind(id)
        .bind(name)
        .bind(if notify_only { "NOTIFY" } else { "DELETE" })
        .bind(repo_id)
        .bind(window.0)
        .bind(window.1)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    }
    if found == 0 {
        arsenal_store::query(
            "INSERT INTO nexus_repair_plan_details \
               (plan_id, blob_id, repository, date_path_ref, path, action, reason, asset_name) \
             VALUES ($1, '', $2, to_char(NOW() AT TIME ZONE 'UTC', \
                     'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
                     to_char(NOW() AT TIME ZONE 'UTC', 'YYYY/MM/DD/HH24/MI/'), 'n/a', $3, '')",
        )
        .bind(id)
        .bind(repo.map_or("undefined", |(_, n)| n))
        .bind(NOTHING_TO_DO)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

fn window_of(cfg: &Map<String, Value>) -> (DateTime<Utc>, DateTime<Utc>) {
    let at = |k: &str| {
        cfg.get(k)
            .and_then(Value::as_str)
            .and_then(parse_date)
            .unwrap_or_else(Utc::now)
    };
    (at("planStartDate"), at("planEndDate"))
}

// ---------------------------------------------------------------- handlers

async fn load_plans(db: &StorePool) -> Result<Vec<PlanRow>, arsenal_store::Error> {
    arsenal_store::query_as(
        "SELECT id, repository, blob_store, state, created, started, configuration \
         FROM nexus_repair_plans ORDER BY id",
    )
    .fetch_all(db)
    .await
}

async fn load_plan(db: &StorePool, id: i64) -> Result<Option<PlanRow>, arsenal_store::Error> {
    arsenal_store::query_as(
        "SELECT id, repository, blob_store, state, created, started, configuration \
         FROM nexus_repair_plans WHERE id = $1::bigint",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

async fn load_details(
    db: &StorePool,
    plan: Option<i32>,
) -> Result<Vec<DetailRow>, arsenal_store::Error> {
    arsenal_store::query_as(
        "SELECT id, plan_id, blob_id, repository, date_path_ref, path, action, state, reason, \
                asset_name \
         FROM nexus_repair_plan_details WHERE ($1::int IS NULL OR plan_id = $1) \
         ORDER BY plan_id, id",
    )
    .bind(plan)
    .fetch_all(db)
    .await
}

fn page(items: Vec<Value>) -> Response {
    Json(json!({ "items": items, "continuationToken": Value::Null })).into_response()
}

/// `GET /v1/plan`.
async fn list(State(state): State<SharedState>) -> NexusResult<Response> {
    let plans = load_plans(&state.db).await.map_err(db_error)?;
    Ok(page(plans.iter().map(PlanRow::render).collect()))
}

/// The summary of `plans`.
fn summarize(plans: &[PlanRow]) -> Value {
    let mut stores: Vec<&str> = plans.iter().map(|p| p.blob_store.as_str()).collect();
    stores.sort_unstable();
    stores.dedup();
    let mut repos: Vec<&str> = plans
        .iter()
        .filter_map(|p| p.repository.as_deref())
        .collect();
    repos.sort_unstable();
    repos.dedup();
    let dates = |k: &str| -> Vec<DateTime<Utc>> {
        plans
            .iter()
            .filter_map(|p| p.configuration.get(k).and_then(Value::as_str))
            .filter_map(parse_date)
            .collect()
    };
    json!({
        "planCount": plans.len(),
        "blobStoreCount": stores.len(),
        "repositoryCount": repos.len(),
        "minStartDate": dates("planStartDate").into_iter().min().map(iso),
        "maxEndDate": dates("planEndDate").into_iter().max().map(iso),
    })
}

/// `GET /v1/plan/summary`.
async fn summary(State(state): State<SharedState>) -> NexusResult<Response> {
    let plans = load_plans(&state.db).await.map_err(db_error)?;
    Ok(Json(summarize(&plans)).into_response())
}

/// `GET /v1/plan/details`.
async fn details(State(state): State<SharedState>) -> NexusResult<Response> {
    let rows = load_details(&state.db, None).await.map_err(db_error)?;
    Ok(page(rows.iter().map(DetailRow::render).collect()))
}

/// `POST /v1/plan`.
async fn create(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> NexusResult<Response> {
    let db = &state.db;
    let task = first_task(db, PLAN_TASK).await?;
    let req = PlanRequest::from_query(&q);
    let now = Utc::now();
    let notify_only = task
        .properties
        .get("onlyNotify")
        .and_then(Value::as_str)
        .is_some_and(|v| v == "true");
    for store in selected_stores(db, &req).await? {
        let mut cfg = plan_configuration(&task, &req, now)?;
        if req.blob_stores.is_empty() || req.blob_stores.iter().any(|s| s == ALL_STORES) {
            cfg.insert("blobstoreName".into(), Value::String(store.clone()));
        }
        let window = window_of(&cfg);
        let repos = repositories_of(db, &store, &req.repositories)
            .await
            .map_err(db_error)?;
        if repos.is_empty() {
            insert_plan(db, task.id, None, &store, &cfg, window, notify_only)
                .await
                .map_err(db_error)?;
        }
        for (id, name) in &repos {
            insert_plan(
                db,
                task.id,
                Some((*id, name)),
                &store,
                &cfg,
                window,
                notify_only,
            )
            .await
            .map_err(db_error)?;
        }
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /v1/plan/{id}`.
async fn get_one(
    State(state): State<SharedState>,
    Path(raw): Path<String>,
) -> NexusResult<Response> {
    let id = plan_id(&raw)?;
    let plan = load_plan(&state.db, id)
        .await
        .map_err(db_error)?
        .ok_or_else(|| plan_not_found(&raw))?;
    let rows = load_details(&state.db, Some(plan.id))
        .await
        .map_err(db_error)?;
    Ok(Json(plan.render_one(&rows)).into_response())
}

/// `DELETE /v1/plan/{id}`: only a plan that has not started.
async fn delete_one(
    State(state): State<SharedState>,
    Path(raw): Path<String>,
) -> NexusResult<Response> {
    let id = plan_id(&raw)?;
    let plan = load_plan(&state.db, id)
        .await
        .map_err(db_error)?
        .ok_or_else(|| plan_not_found(&raw))?;
    if plan.state != PLANNED {
        return Err(NexusError::xo_text(
            StatusCode::BAD_REQUEST,
            format!(
                "Cannot delete plan with id {} because it has invalid state",
                plan.id
            ),
        ));
    }
    arsenal_store::query("DELETE FROM nexus_repair_plans WHERE id = $1")
        .bind(plan.id)
        .execute(&state.db)
        .await
        .map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /v1/plan`: every plan that has not started.
async fn delete_all(State(state): State<SharedState>) -> NexusResult<Response> {
    arsenal_store::query("DELETE FROM nexus_repair_plans WHERE state = $1")
        .bind(PLANNED)
        .execute(&state.db)
        .await
        .map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `PUT /v1/plan` (see the module note on execution).
async fn execute_all(State(state): State<SharedState>) -> NexusResult<Response> {
    first_task(&state.db, EXECUTE_TASK).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `PUT /v1/plan/{id}`: the execute task first, then the plan.
async fn execute_one(
    State(state): State<SharedState>,
    Path(raw): Path<String>,
) -> NexusResult<Response> {
    first_task(&state.db, EXECUTE_TASK).await?;
    let id = plan_id(&raw)?;
    load_plan(&state.db, id)
        .await
        .map_err(db_error)?
        .ok_or_else(|| plan_not_found(&raw))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn task(props: Value) -> TaskRow {
        TaskRow {
            id: Uuid::nil(),
            kind: PLAN_TASK.into(),
            name: "plan".into(),
            enabled: true,
            alert_email: None,
            notification_condition: "FAILURE".into(),
            properties: props,
            frequency: json!({"schedule":"manual"}),
            next_run: None,
            last_run: None,
            last_result: None,
            state: "WAITING".into(),
            message: None,
            created_at: Utc::now(),
        }
    }

    fn query(pairs: &[(&str, &str)]) -> PlanRequest {
        PlanRequest::from_query(
            &pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 26, 12, 0, 0).unwrap()
    }

    #[test]
    fn request_reads_lists_and_look_back() {
        let r = query(&[
            ("blobStores", "default, other"),
            ("repositories", ""),
            ("sinceDays", "1"),
            ("sinceHours", " "),
        ]);
        assert_eq!(r.blob_stores, vec!["default", "other"]);
        assert!(r.repositories.is_empty());
        assert_eq!(r.since, vec![("sinceDays", "1".to_string())]);
    }

    #[test]
    fn configuration_applies_the_query_over_the_task() {
        let t = task(
            json!({"taskScope":"duration","blobstoreName":"(All Blob Stores)",
            "sinceMinutes":"30","onlyNotify":"true"}),
        );
        let cfg = plan_configuration(
            &t,
            &query(&[("blobStores", "default"), ("sinceDays", "1")]),
            now(),
        )
        .unwrap();
        assert_eq!(cfg[".id"], Uuid::nil().to_string());
        assert_eq!(cfg[".typeId"], PLAN_TASK);
        assert_eq!(cfg["blobstoreName"], "default");
        assert_eq!(cfg["sinceDays"], "1");
        assert_eq!(cfg["sinceHours"], "0");
        assert_eq!(cfg["sinceMinutes"], "0");
        assert_eq!(cfg[".enabled"], "true");
        assert_eq!(cfg["onlyNotify"], "true");
        assert_eq!(cfg["planEndDate"], "2026-11-26T12:00:00.000+00:00");
        assert_eq!(cfg["planStartDate"], "2026-11-25T12:00:00.000+00:00");
    }

    #[test]
    fn configuration_falls_back_to_the_task_look_back() {
        let t = task(json!({"sinceMinutes":"30"}));
        let cfg = plan_configuration(&t, &PlanRequest::default(), now()).unwrap();
        assert_eq!(cfg["planStartDate"], "2026-11-26T11:30:00.000+00:00");
        let none = plan_configuration(&task(json!({})), &PlanRequest::default(), now()).unwrap();
        assert_eq!(none["planStartDate"], "1970-01-01T00:00:00.000+00:00");
    }

    #[test]
    fn explicit_dates_and_bad_numbers() {
        let t = task(json!({}));
        let cfg = plan_configuration(
            &t,
            &query(&[
                ("startDate", "2026-01-01"),
                ("endDate", "2026-01-02T00:00:00Z"),
            ]),
            now(),
        )
        .unwrap();
        assert_eq!(cfg["planStartDate"], "2026-01-01T00:00:00.000+00:00");
        assert_eq!(cfg["planEndDate"], "2026-01-02T00:00:00.000+00:00");
        let bad = plan_configuration(&t, &query(&[("sinceDays", "x")]), now()).unwrap_err();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        let bad = plan_configuration(&t, &query(&[("endDate", "soon")]), now()).unwrap_err();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn non_numeric_ids_are_not_plan_routes() {
        assert_eq!(plan_id("12").unwrap(), 12);
        assert_eq!(
            plan_id("not-a-number").unwrap_err().status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn errors_have_the_nexus_texts() {
        assert_eq!(
            no_task(PLAN_TASK).into_entries(),
            vec![crate::compat::nexus::error::ValidationEntry::new(
                "*",
                "No task found for type: blobstore.planReconciliation"
            )]
        );
        assert_eq!(plan_not_found("7").status(), StatusCode::NOT_FOUND);
    }

    fn plan(id: i32, repo: Option<&str>, store: &str, start: &str, end: &str) -> PlanRow {
        PlanRow {
            id,
            repository: repo.map(str::to_string),
            blob_store: store.into(),
            state: PLANNED.into(),
            created: now(),
            started: None,
            configuration: json!({"planStartDate": start, "planEndDate": end}),
        }
    }

    #[test]
    fn summary_counts_and_window() {
        assert_eq!(
            summarize(&[]),
            json!({"planCount":0,"blobStoreCount":0,"repositoryCount":0,
                   "minStartDate":null,"maxEndDate":null})
        );
        let s = summarize(&[
            plan(
                1,
                Some("a"),
                "default",
                "2026-11-25T12:00:00.000+00:00",
                "2026-11-26T12:00:00.000+00:00",
            ),
            plan(
                2,
                Some("b"),
                "default",
                "2026-11-24T12:00:00.000+00:00",
                "2026-11-26T11:00:00.000+00:00",
            ),
            plan(
                3,
                None,
                "other",
                "2026-11-25T12:00:00.000+00:00",
                "2026-11-26T13:00:00.000+00:00",
            ),
        ]);
        assert_eq!(s["planCount"], 3);
        assert_eq!(s["blobStoreCount"], 2);
        assert_eq!(s["repositoryCount"], 2);
        assert_eq!(s["minStartDate"], "2026-11-24T12:00:00.000+00:00");
        assert_eq!(s["maxEndDate"], "2026-11-26T13:00:00.000+00:00");
    }

    #[test]
    fn renderers_have_the_exact_keys() {
        let p = plan(4, Some("a"), "default", "x", "y");
        let keys = |v: &Value| {
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(
            keys(&p.render()),
            [
                "blobStore",
                "configuration",
                "created",
                "id",
                "repository",
                "started",
                "state"
            ]
        );
        let d = DetailRow {
            id: 1,
            plan_id: 4,
            blob_id: "b".into(),
            repository: Some("a".into()),
            date_path_ref: None,
            path: None,
            action: "DELETE".into(),
            state: PLANNED.into(),
            reason: Some("missing".into()),
            asset_name: None,
        };
        let one = p.render_one(std::slice::from_ref(&d));
        assert_eq!(
            keys(&one),
            [
                "configuration",
                "continuationToken",
                "created",
                "details",
                "id",
                "repository",
                "state"
            ]
        );
        assert_eq!(one["details"][0]["planId"], 4);
        assert_eq!(keys(&d.render()).len(), 10);
    }
}
