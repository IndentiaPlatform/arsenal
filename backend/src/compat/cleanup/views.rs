//! Cleanup views (REQ-AF-CLEANUP-006, 008).
//!
//! - `GET $CU/policies/view?itemTypes=[&policyKey=]` → `policies[]` with
//!   `lastRunData` once the policy has run;
//! - `GET $CU/policies/runs/view?itemTypes=&policyKey=[&pageNum=&pageSize=]`
//!   → `runViews[]` (newest first) plus `pagination`;
//! - `GET $CU/policies/runs/<key>/<triggerId>` → one run.
//!
//! `itemTypes` is mandatory (`400` "itemType is mandatory"); an unknown
//! type answers `400` listing the allowed ones.

use axum::{
    extract::{Path, RawQuery, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::model::CU;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;

type Answer = Result<Response, ArtifactoryError>;

/// The item types the views accept.
pub const ITEM_TYPES: [&str; 4] = ["package", "artifact", "build", "releaseBundle"];

/// `$CU/policies/runs/view`.
pub fn runs_view_path() -> String {
    format!("{CU}/policies/runs/view")
}

/// `$CU/policies/view`.
pub fn policies_view_path() -> String {
    format!("{CU}/policies/view")
}

/// The value of query parameter `name`, percent-decoded.
pub fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    query?.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == name).then(|| {
            urlencoding::decode(&v.replace('+', " "))
                .map(|s| s.into_owned())
                .unwrap_or_else(|_| v.to_string())
        })
    })
}

/// The `itemTypes` parameter (comma-separated), validated.
pub fn item_types(query: Option<&str>) -> Result<Vec<String>, ArtifactoryError> {
    let raw = query_param(query, "itemTypes")
        .or_else(|| query_param(query, "itemType"))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ArtifactoryError::bad_request("itemType is mandatory"))?;
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|t| {
            ITEM_TYPES
                .iter()
                .find(|k| k.eq_ignore_ascii_case(t))
                .map(|k| k.to_string())
                .ok_or_else(|| {
                    ArtifactoryError::bad_request(format!(
                        "Invalid itemType '{t}', allowed values are: {}",
                        ITEM_TYPES.join(", ")
                    ))
                })
        })
        .collect()
}

/// The upper-case item type a run view carries.
pub fn upper_item_type(item_type: &str) -> String {
    match item_type {
        "releaseBundle" => "RELEASE_BUNDLE".into(),
        other => other.to_ascii_uppercase(),
    }
}

/// One `compat_cu_runs` row.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct RunRow {
    pub trigger_id: i64,
    pub policy_key: String,
    pub item_type: String,
    pub dry_run: bool,
    pub manual: bool,
    pub status: String,
    pub total_items: i64,
    pub cleaned_items: i64,
    pub failed_items: i64,
    pub bytes_processed: i64,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

macro_rules! run_columns {
    () => {
        "trigger_id, policy_key, item_type, dry_run, manual, status, total_items, \
         cleaned_items, failed_items, bytes_processed, started_at, finished_at"
    };
}

macro_rules! run_filter {
    () => {
        "item_type = ANY($1) AND ($2::text IS NULL OR policy_key = $2)"
    };
}

/// The run view of a row (epoch-millisecond times).
pub fn run_view(r: &RunRow) -> Value {
    let end = r.finished_at.map(|t| t.timestamp_millis());
    json!({
        "runId": r.trigger_id,
        "policyKey": r.policy_key,
        "itemType": upper_item_type(&r.item_type),
        "status": r.status,
        "dryRun": r.dry_run,
        "manual": r.manual,
        "totalItems": r.total_items,
        "cleanedItems": r.cleaned_items,
        "failedItems": r.failed_items,
        "bytesProcessed": r.bytes_processed,
        "startTime": r.started_at.timestamp_millis(),
        "endTime": end,
        "durationInMillis": end.map(|e| e - r.started_at.timestamp_millis()),
    })
}

/// `(page, page size)` from `pageNum`/`page` and `pageSize` (defaults 1, 25).
pub fn paging(query: Option<&str>) -> (i64, i64) {
    let num = |n: &str| query_param(query, n).and_then(|v| v.parse::<i64>().ok());
    let page = num("pageNum").or_else(|| num("page")).unwrap_or(1).max(1);
    let size = num("pageSize").unwrap_or(25).clamp(1, 1000);
    (page, size)
}

/// The `pagination` object.
pub fn pagination(page: i64, size: i64, total: i64) -> Value {
    let last = ((total + size - 1) / size).max(1);
    json!({ "pageSize": size, "currentPage": page, "lastPage": last, "total": total })
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    tracing::error!("compat cleanup views: {e}");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

/// `GET $CU/policies/runs/view`.
pub async fn runs_view(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    RawQuery(query): RawQuery,
) -> Answer {
    let q = query.as_deref();
    let types = item_types(q)?;
    let key = query_param(q, "policyKey").filter(|s| !s.is_empty());
    let (page, size) = paging(q);
    let total: i64 = arsenal_store::query_scalar(concat!(
        "SELECT COUNT(*) FROM compat_cu_runs WHERE ",
        run_filter!()
    ))
    .bind(&types)
    .bind(&key)
    .fetch_one(&state.db)
    .await
    .map_err(db_err)?;
    let rows: Vec<RunRow> = arsenal_store::query_as(concat!(
        "SELECT ",
        run_columns!(),
        " FROM compat_cu_runs WHERE ",
        run_filter!(),
        " ORDER BY trigger_id DESC LIMIT $3 OFFSET $4"
    ))
    .bind(&types)
    .bind(&key)
    .bind(size)
    .bind((page - 1) * size)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(json!({
        "runViews": rows.iter().map(run_view).collect::<Vec<_>>(),
        "pagination": pagination(page, size, total),
    }))
    .into_response())
}

/// `GET $CU/policies/runs/<key>/<triggerId>`.
pub async fn run_details(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, trigger)): Path<(String, String)>,
) -> Answer {
    let missing =
        || ArtifactoryError::not_found(format!("Run '{trigger}' of policy '{key}' does not exist"));
    let id: i64 = trigger.parse().map_err(|_| missing())?;
    let row = fetch_run(&state.db, &key, id).await?.ok_or_else(missing)?;
    Ok(Json(run_view(&row)).into_response())
}

/// Run `id` of policy `key`, if any.
pub async fn fetch_run(
    db: &arsenal_store::StorePool,
    key: &str,
    id: i64,
) -> Result<Option<RunRow>, ArtifactoryError> {
    arsenal_store::query_as(concat!(
        "SELECT ",
        run_columns!(),
        " FROM compat_cu_runs WHERE trigger_id = $1 AND policy_key = $2"
    ))
    .bind(id)
    .bind(key)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// The `lastRunData` of a policy's latest run.
pub fn last_run_data(r: &RunRow) -> Value {
    json!({
        "runId": r.trigger_id,
        "status": r.status,
        "lastRunTime": r.started_at.timestamp_millis(),
        "dryRun": r.dry_run,
        "manual": r.manual,
        "totalItems": r.total_items,
        "cleanedItems": r.cleaned_items,
        "failedItems": r.failed_items,
    })
}

/// One `policies[]` entry: the stored document plus the view fields.
pub fn policy_view(
    key: &str,
    item_type: &str,
    enabled: bool,
    project_key: Option<&str>,
    doc: &Value,
    last: Option<&RunRow>,
) -> Value {
    let mut v = match doc {
        Value::Object(m) => Value::Object(m.clone()),
        _ => json!({}),
    };
    let project = project_key.filter(|p| !p.is_empty());
    v["policyKey"] = json!(key);
    v["key"] = json!(key);
    v["itemType"] = json!(item_type);
    v["enabled"] = json!(enabled);
    v["projectKey"] = json!(project.unwrap_or(""));
    v["displayProject"] = json!(project.unwrap_or("Global"));
    if let Some(r) = last {
        v["lastRunData"] = last_run_data(r);
    }
    v
}

type PolicyRow = (String, String, bool, Option<String>, Value);

/// `GET $CU/policies/view`.
pub async fn policies_view(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    RawQuery(query): RawQuery,
) -> Answer {
    let q = query.as_deref();
    let types = item_types(q)?;
    let key = query_param(q, "policyKey").filter(|s| !s.is_empty());
    let policies: Vec<PolicyRow> = arsenal_store::query_as(
        "SELECT policy_key, item_type, enabled, project_key, document \
         FROM compat_cu_policies WHERE item_type = ANY($1) \
         AND ($2::text IS NULL OR policy_key = $2) ORDER BY policy_key",
    )
    .bind(&types)
    .bind(&key)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let keys: Vec<String> = policies.iter().map(|p| p.0.clone()).collect();
    let runs: Vec<RunRow> = arsenal_store::query_as(concat!(
        "SELECT DISTINCT ON (policy_key) ",
        run_columns!(),
        " FROM compat_cu_runs WHERE policy_key = ANY($1) ORDER BY policy_key, trigger_id DESC"
    ))
    .bind(&keys)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let list: Vec<Value> = policies
        .iter()
        .map(|(k, t, enabled, project, doc)| {
            let last = runs.iter().find(|r| &r.policy_key == k);
            policy_view(k, t, *enabled, project.as_deref(), doc, last)
        })
        .collect();
    Ok(Json(json!({ "policies": list })).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_types_are_mandatory_and_checked() {
        assert_eq!(
            item_types(None).unwrap_err().messages,
            ["itemType is mandatory"]
        );
        assert!(item_types(Some("itemTypes=")).is_err());
        assert_eq!(
            item_types(Some("itemTypes=package,releasebundle")).unwrap(),
            ["package", "releaseBundle"]
        );
        let e = item_types(Some("itemTypes=bogus")).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.messages[0].contains("package, artifact, build, releaseBundle"));
        assert_eq!(
            item_types(Some("itemTypes=build%2Cpackage")).unwrap().len(),
            2
        );
    }

    #[test]
    fn views_are_upper_case_with_millis() {
        let t = Utc::now();
        let r = RunRow {
            trigger_id: 7,
            policy_key: "k".into(),
            item_type: "releaseBundle".into(),
            dry_run: true,
            manual: true,
            status: "COMPLETED".into(),
            total_items: 2,
            cleaned_items: 0,
            failed_items: 0,
            bytes_processed: 0,
            started_at: t,
            finished_at: Some(t),
        };
        let v = run_view(&r);
        assert_eq!(v["itemType"], "RELEASE_BUNDLE");
        assert_eq!(v["runId"], 7);
        assert_eq!(v["startTime"], t.timestamp_millis());
        assert_eq!(v["durationInMillis"], 0);
        assert_eq!(upper_item_type("package"), "PACKAGE");
    }

    #[test]
    fn policy_views_carry_last_run() {
        let t = Utc::now();
        let r = RunRow {
            trigger_id: 3,
            policy_key: "p".into(),
            item_type: "package".into(),
            dry_run: true,
            manual: true,
            status: "COMPLETED".into(),
            total_items: 1,
            cleaned_items: 0,
            failed_items: 0,
            bytes_processed: 0,
            started_at: t,
            finished_at: None,
        };
        let doc = json!({"key":"p","description":"d","enabled":true});
        let v = policy_view("p", "package", false, None, &doc, None);
        assert_eq!(v["enabled"], false);
        assert_eq!(v["displayProject"], "Global");
        assert_eq!(v["description"], "d");
        assert!(v.get("lastRunData").is_none());
        let v = policy_view("p", "package", true, Some("proj"), &doc, Some(&r));
        assert_eq!(v["displayProject"], "proj");
        assert_eq!(v["lastRunData"]["runId"], 3);
        assert_eq!(v["lastRunData"]["dryRun"], true);
        assert_eq!(v["lastRunData"]["lastRunTime"], t.timestamp_millis());
        assert_eq!(
            policies_view_path(),
            "/artifactory/api/cleanup/policies/view"
        );
    }

    #[test]
    fn paging_and_pagination() {
        assert_eq!(paging(None), (1, 25));
        assert_eq!(paging(Some("pageNum=3&pageSize=10")), (3, 10));
        assert_eq!(paging(Some("pageNum=0&pageSize=0")), (1, 1));
        let p = pagination(1, 10, 21);
        assert_eq!(p["lastPage"], 3);
        assert_eq!(pagination(1, 10, 0)["lastPage"], 1);
        assert_eq!(
            query_param(Some("policyKey=a%2Fb"), "policyKey").unwrap(),
            "a/b"
        );
    }
}
