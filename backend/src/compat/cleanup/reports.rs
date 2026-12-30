//! Cleanup policy reports (task 8.8, REQ-AF-CLEANUP-006, 008, 022).
//!
//! - After each run the processed items are written as
//!   `<policyKey>/<runId>.csv` into the system repository
//!   `jfrog-policy-reports-local` (generic).
//! - `GET $CU/policies/runs/downloadReport?policyKey=&runId=` answers a zip
//!   (`application/zip`, attachment named after the policy key and run id)
//!   holding that CSV, rebuilt from the run's stored items so a report
//!   repository cleaned by hand does not lose it.
//! - `GET $CU/policies/runs/summaryReports?policyKey=&triggerId=` answers
//!   `policySummary`, `executionSummary`, `processedItemsSummary` and
//!   `runConfiguration` (ISO-8601 times); a missing policy key or run id
//!   answers `400`, an unknown run `404`.

use std::io::Write;

use arsenal_store::StorePool;
use axum::{
    extract::{RawQuery, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use bytes::Bytes;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};

use super::model::CU;
use super::run::Item;
use super::views::{fetch_run, query_param, upper_item_type, RunRow};
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::repo::{ensure_system_repo, SystemRepo};
use crate::error::Result;
use crate::models::repository::Repository;

type Answer = std::result::Result<Response, ArtifactoryError>;

/// Key of the reports repository.
pub const REPORTS_REPO: &str = "jfrog-policy-reports-local";

/// The reports repository: a generic local repository.
pub fn reports_repo() -> SystemRepo {
    SystemRepo {
        key: REPORTS_REPO.to_string(),
        package_type: "generic",
        project: None,
        description: "Cleanup policy reports",
    }
}

/// Ensure the reports repository exists and return it.
pub async fn ensure_reports_repo(state: &SharedState) -> Result<Repository> {
    ensure_system_repo(state, &reports_repo()).await
}

/// `$CU/policies/runs/downloadReport`.
pub fn download_path() -> String {
    format!("{CU}/policies/runs/downloadReport")
}

/// `$CU/policies/runs/summaryReports`.
pub fn summary_path() -> String {
    format!("{CU}/policies/runs/summaryReports")
}

/// Path of a run's CSV inside the reports repository.
pub fn report_path(key: &str, run_id: i64) -> String {
    format!("{key}/{run_id}.csv")
}

/// The attachment name of a run's report zip.
pub fn zip_name(key: &str, run_id: i64) -> String {
    format!("cleanup-report-{key}-{run_id}.zip")
}

fn quoted(field: &str) -> String {
    format!("\"{}\"", field.replace('"', "\"\""))
}

/// The CSV report of a run: a header, then one row per processed item with
/// every field quoted.
pub fn csv(items: &[Item], dry_run: bool) -> String {
    let status = if dry_run { "DRY_RUN" } else { "PROCESSED" };
    let mut out = String::from("\"Path\",\"Package\",\"Version\",\"Size\",\"Status\"\n");
    for i in items {
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            quoted(&i.path),
            quoted(&i.package),
            quoted(&i.version),
            quoted(&i.size.to_string()),
            quoted(status)
        ));
    }
    out
}

/// A zip holding one file `name` with `content`.
pub fn zip_of(name: &str, content: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        w.start_file(name, opts).map_err(std::io::Error::other)?;
        w.write_all(content)?;
        w.finish().map_err(std::io::Error::other)?;
    }
    Ok(buf.into_inner())
}

fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The `summaryReports` body of a run, with the policy document if the
/// policy still exists.
pub fn summary(run: &RunRow, policy: Option<&Value>) -> Value {
    let end = run.finished_at;
    let criteria = policy
        .and_then(|p| p.get("searchCriteria"))
        .cloned()
        .unwrap_or(Value::Null);
    json!({
        "policySummary": {
            "policyName": run.policy_key,
            "policyKey": run.policy_key,
            "itemType": upper_item_type(&run.item_type),
            "description": policy.and_then(|p| p.get("description")).cloned().unwrap_or(Value::Null),
            "enabled": policy.and_then(|p| p.get("enabled")).cloned().unwrap_or(Value::Null),
            "dryRun": run.dry_run,
            "manual": run.manual,
        },
        "executionSummary": {
            "runId": run.trigger_id,
            "status": run.status,
            "startTime": iso(run.started_at),
            "endTime": end.map(iso),
            "durationInMillis": end.map(|e| (e - run.started_at).num_milliseconds()),
        },
        "processedItemsSummary": {
            "totalItems": run.total_items,
            "cleanedItems": run.cleaned_items,
            "failedItems": run.failed_items,
            "bytesProcessed": run.bytes_processed,
        },
        "runConfiguration": {
            "dryRun": run.dry_run,
            "manual": run.manual,
            "skipTrashcan": policy.and_then(|p| p.get("skipTrashcan")).cloned().unwrap_or(json!(false)),
            "cronExp": policy.and_then(|p| p.get("cronExp")).cloned().unwrap_or(Value::Null),
            "searchCriteria": criteria,
        },
    })
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    tracing::error!("compat cleanup reports: {e}");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

async fn run_items(db: &StorePool, id: i64) -> std::result::Result<Vec<Item>, ArtifactoryError> {
    let v: Value =
        arsenal_store::query_scalar("SELECT candidates FROM compat_cu_runs WHERE trigger_id = $1")
            .bind(id)
            .fetch_one(db)
            .await
            .map_err(db_err)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// Write a finished run's CSV into the reports repository and record its
/// path on the run. Failures are logged: the report download rebuilds the
/// CSV from the run's items anyway.
pub async fn write_report(state: &SharedState, id: i64, key: &str, items: &[Item], dry: bool) {
    let path = report_path(key, id);
    let result = async {
        let repo = ensure_reports_repo(state).await?;
        let storage = state.storage_for_repo(&repo.storage_location())?;
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        state
            .create_artifact_service(storage)
            .upload(
                repo.id,
                &path,
                &name,
                None,
                "text/csv",
                Bytes::from(csv(items, dry)),
                None,
            )
            .await?;
        arsenal_store::query("UPDATE compat_cu_runs SET report_path = $2 WHERE trigger_id = $1")
            .bind(id)
            .bind(format!("{REPORTS_REPO}/{path}"))
            .execute(&state.db)
            .await?;
        Ok::<(), crate::error::AppError>(())
    }
    .await;
    if let Err(e) = result {
        tracing::warn!("compat cleanup run {id}: report not written: {e}");
    }
}

/// `(policyKey, run id)` from the query; `run_param` names the id.
fn run_of(
    query: Option<&str>,
    run_param: &str,
) -> std::result::Result<(String, i64), ArtifactoryError> {
    let key = query_param(query, "policyKey")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ArtifactoryError::bad_request("policyKey is mandatory"))?;
    let raw = query_param(query, run_param)
        .or_else(|| query_param(query, "runId"))
        .or_else(|| query_param(query, "triggerId"))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ArtifactoryError::bad_request(format!("{run_param} is mandatory")))?;
    let id = raw
        .trim()
        .parse()
        .map_err(|_| ArtifactoryError::bad_request(format!("Invalid {run_param} '{raw}'")))?;
    Ok((key, id))
}

async fn run_or_404(
    db: &StorePool,
    key: &str,
    id: i64,
) -> std::result::Result<RunRow, ArtifactoryError> {
    fetch_run(db, key, id).await?.ok_or_else(|| {
        ArtifactoryError::not_found(format!("Run '{id}' of policy '{key}' does not exist"))
    })
}

/// `GET $CU/policies/runs/summaryReports?policyKey=&triggerId=`.
pub async fn summary_report(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    RawQuery(query): RawQuery,
) -> Answer {
    let (key, id) = run_of(query.as_deref(), "triggerId")?;
    let run = run_or_404(&state.db, &key, id).await?;
    let policy: Option<Value> = arsenal_store::query_scalar(
        "SELECT document FROM compat_cu_policies WHERE policy_key = $1 AND item_type = $2",
    )
    .bind(&key)
    .bind(&run.item_type)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(summary(&run, policy.as_ref())).into_response())
}

/// `GET $CU/policies/runs/downloadReport?policyKey=&runId=`.
pub async fn download_report(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    RawQuery(query): RawQuery,
) -> Answer {
    let (key, id) = run_of(query.as_deref(), "runId")?;
    let run = run_or_404(&state.db, &key, id).await?;
    let items = run_items(&state.db, id).await?;
    let file = format!("{key}-{id}.csv");
    let body = zip_of(&file, csv(&items, run.dry_run).as_bytes()).map_err(|e| {
        tracing::error!("compat cleanup report zip: {e}");
        ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "cannot build the report")
    })?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", zip_name(&key, id)),
            ),
        ],
        body,
    )
        .into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn item(path: &str) -> Item {
        Item {
            path: path.into(),
            package: "img".into(),
            version: "v\"1".into(),
            size: 12,
        }
    }

    #[test]
    fn reports_repo_is_generic_and_global() {
        let spec = reports_repo();
        assert_eq!(spec.key, "jfrog-policy-reports-local");
        assert_eq!(spec.package_type, "generic");
        assert!(spec.compat_config().is_empty());
    }

    #[test]
    fn csv_quotes_every_field() {
        let out = csv(&[item("r/img/v1/list.manifest.json")], true);
        let mut lines = out.lines();
        assert_eq!(
            lines.next().unwrap(),
            "\"Path\",\"Package\",\"Version\",\"Size\",\"Status\""
        );
        assert_eq!(
            lines.next().unwrap(),
            "\"r/img/v1/list.manifest.json\",\"img\",\"v\"\"1\",\"12\",\"DRY_RUN\""
        );
        assert!(lines.next().is_none());
        assert!(csv(&[], false).ends_with('\n'));
        assert!(csv(&[item("a")], false).contains("PROCESSED"));
    }

    #[test]
    fn zip_round_trips() {
        let z = zip_of("k-3.csv", b"hello").unwrap();
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(z)).unwrap();
        let mut f = a.by_name("k-3.csv").unwrap();
        let mut s = String::new();
        f.read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello");
    }

    #[test]
    fn names_carry_key_and_run() {
        assert_eq!(report_path("pk", 9), "pk/9.csv");
        let z = zip_name("pk", 9);
        assert!(z.contains("pk") && z.contains('9') && z.ends_with(".zip"));
        assert!(download_path().ends_with("/policies/runs/downloadReport"));
        assert!(summary_path().ends_with("/policies/runs/summaryReports"));
    }

    #[test]
    fn query_needs_key_and_run() {
        assert_eq!(
            run_of(None, "runId").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert!(run_of(Some("policyKey=k"), "triggerId").is_err());
        assert!(run_of(Some("policyKey=k&runId=x"), "runId").is_err());
        assert_eq!(
            run_of(Some("policyKey=k&triggerId=4"), "triggerId").unwrap(),
            ("k".to_string(), 4)
        );
    }

    #[test]
    fn summary_has_the_four_sections() {
        let t = Utc::now();
        let run = RunRow {
            trigger_id: 4,
            policy_key: "k".into(),
            item_type: "package".into(),
            dry_run: true,
            manual: true,
            status: "COMPLETED".into(),
            total_items: 1,
            cleaned_items: 0,
            failed_items: 0,
            bytes_processed: 0,
            started_at: t,
            finished_at: Some(t),
        };
        let doc = json!({"key":"k","skipTrashcan":true,"searchCriteria":{"repos":["r"]}});
        let s = summary(&run, Some(&doc));
        assert_eq!(s["policySummary"]["policyName"], "k");
        assert_eq!(s["policySummary"]["dryRun"], true);
        assert_eq!(s["processedItemsSummary"]["totalItems"], 1);
        assert_eq!(s["runConfiguration"]["skipTrashcan"], true);
        assert_eq!(s["runConfiguration"]["searchCriteria"]["repos"][0], "r");
        assert!(s["executionSummary"]["startTime"]
            .as_str()
            .unwrap()
            .ends_with('Z'));
        let bare = summary(&run, None);
        assert_eq!(bare["runConfiguration"]["skipTrashcan"], false);
    }
}
