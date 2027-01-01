//! Cleanup policy runs (task 8.7, REQ-AF-CLEANUP-004, 006, 010, 011).
//!
//! - `PUT $CU/<kind>/policies/<key>/run[?dryRun=true]`: an unknown policy is
//!   `404`, a disabled one `400` "is disabled"; otherwise a `compat_cu_runs`
//!   row is inserted (`RUNNING`) and the answer is `202 {"triggerId":n}`
//!   while a tokio task does the work.
//! - The task selects the items (package versions through [`select`],
//!   builds from `compat_build_info`, release bundles from
//!   `compat_lc_bundles`), stores them as the run's `candidates` (the report
//!   rows) and `totalItems`. A dry run stops there with `cleanedItems` `0`;
//!   a real run deletes each item natively (artifacts soft-deleted through
//!   [`ArtifactService`], bundles through the bundle store) and counts
//!   `cleanedItems` / `bytes_processed`. The run ends `COMPLETED`, `STOPPED`
//!   or `FAILED`.
//! - `PUT $CU/policies/runs/<runId> {"action":"stop"}` sets the run's
//!   `stop_requested` flag, which the task checks before each deletion; an
//!   unknown run is `404`, a finished one `400`.
//!
//! A deleted file lands in the trash can (`auto-trashcan`, the soft-deleted
//! row plus its `trash.*` properties, see [`trash`]) unless the policy sets
//! `skipTrashcan`, in which case the run purges the row and its stored object
//! right away (REQ-AF-CLEANUP-006).

use arsenal_store::StorePool;
use axum::{
    extract::{OriginalUri, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::crud::{not_found, store};
use super::policy::PolicyKind;
use super::select::{self, Candidate};
use crate::api::SharedState;
use crate::compat::aql::parser::wildcard;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::guard;
use crate::compat::lifecycle::repo::BUNDLE_PACKAGE_TYPE;
use crate::compat::storage_ext::trash;
use crate::services::repository_service::RepositoryService;

type Answer = Result<Response, ArtifactoryError>;

/// One processed item, as the run stores it for its report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// `<repo>/<lead path>` for a package, `<name>/<number>` for a build,
    /// `<name>/<version>` for a release bundle.
    pub path: String,
    pub package: String,
    pub version: String,
    pub size: i64,
}

/// What deleting one item takes.
#[derive(Debug, Clone)]
enum Action {
    Package(Candidate),
    Build {
        name: String,
        number: String,
    },
    Bundle {
        id: Uuid,
        name: String,
        version: String,
    },
}

struct Planned {
    item: Item,
    action: Action,
}

/// Whether the query asks for a dry run (`dryRun=true`, case-insensitive).
pub fn is_dry_run(query: Option<&str>) -> bool {
    query.is_some_and(|q| {
        q.split('&').any(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            k == "dryRun" && v.eq_ignore_ascii_case("true")
        })
    })
}

fn criteria(doc: &Value) -> Map<String, Value> {
    doc.get("searchCriteria")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The `{name, projectKey}` entries of `field` (`includedBuilds`,
/// `releaseBundles`); an absent list matches every name.
fn named(c: &Map<String, Value>, field: &str) -> Vec<(String, String)> {
    match c.get(field).and_then(Value::as_array) {
        None => vec![("**".into(), String::new())],
        Some(list) => list
            .iter()
            .filter_map(|e| {
                let name = e.get("name").and_then(Value::as_str)?;
                let project = e.get("projectKey").and_then(Value::as_str).unwrap_or("");
                Some((name.to_string(), project.to_string()))
            })
            .collect(),
    }
}

fn names_match(entries: &[(String, String)], name: &str, project: Option<&str>) -> bool {
    entries.iter().any(|(pattern, p)| {
        wildcard(pattern, name) && (p.is_empty() || Some(p.as_str()) == project)
    })
}

fn old_enough(c: &Map<String, Value>, created: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    let days = select::days(c, "createdBefore");
    days <= 0 || created < now - Duration::days(days)
}

/// Whether a build matches a build policy: an `includedBuilds` name (and
/// project when given) and the age condition.
pub fn build_matches(doc: &Value, name: &str, started: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    let c = criteria(doc);
    names_match(&named(&c, "includedBuilds"), name, None) && old_enough(&c, started, now)
}

/// Whether a release bundle version matches a bundle policy: a
/// `releaseBundles` name (and project), the age condition, and no
/// promotion to an `excludePromotedEnvironments` environment.
pub fn bundle_matches(
    doc: &Value,
    name: &str,
    project: Option<&str>,
    created: DateTime<Utc>,
    promoted_to: &[String],
    now: DateTime<Utc>,
) -> bool {
    let c = criteria(doc);
    let excluded: Vec<String> = c
        .get("excludePromotedEnvironments")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    names_match(&named(&c, "releaseBundles"), name, project)
        && old_enough(&c, created, now)
        && !promoted_to
            .iter()
            .any(|env| excluded.iter().any(|p| wildcard(p, env)))
}

/// The answer to a stop request on a run in `status` (`None`: unknown).
pub fn stop_refusal(id: i64, status: Option<&str>) -> Option<ArtifactoryError> {
    match status {
        None => Some(ArtifactoryError::not_found(format!(
            "Run '{id}' does not exist"
        ))),
        Some("RUNNING") => None,
        Some(s) => Some(ArtifactoryError::bad_request(format!(
            "Run '{id}' is not running (status {s})"
        ))),
    }
}

/// The final status of a run.
pub fn final_status(stopped: bool, failed: bool) -> &'static str {
    if failed {
        "FAILED"
    } else if stopped {
        "STOPPED"
    } else {
        "COMPLETED"
    }
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    tracing::error!("compat cleanup runs: {e}");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

async fn plan_packages(db: &StorePool, doc: &Value) -> Result<Vec<Planned>, ArtifactoryError> {
    Ok(select::matching(db, doc)
        .await?
        .into_iter()
        .map(|c| Planned {
            item: Item {
                path: c.full_path(),
                package: c.package.clone(),
                version: c.version.clone(),
                size: c.size,
            },
            action: Action::Package(c),
        })
        .collect())
}

async fn plan_builds(db: &StorePool, doc: &Value) -> Result<Vec<Planned>, ArtifactoryError> {
    let rows: Vec<(String, String, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT name, number, started FROM compat_build_info ORDER BY name, started",
    )
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let now = Utc::now();
    Ok(rows
        .into_iter()
        .filter(|(name, _, started)| build_matches(doc, name, *started, now))
        .map(|(name, number, _)| Planned {
            item: Item {
                path: format!("{name}/{number}"),
                package: name.clone(),
                version: number.clone(),
                size: 0,
            },
            action: Action::Build { name, number },
        })
        .collect())
}

type BundleRow = (
    Uuid,
    String,
    String,
    Option<String>,
    DateTime<Utc>,
    Vec<String>,
);

async fn plan_bundles(db: &StorePool, doc: &Value) -> Result<Vec<Planned>, ArtifactoryError> {
    let rows: Vec<BundleRow> = arsenal_store::query_as(
        "SELECT b.id, b.name, b.version, b.project_key, b.created_at, \
                COALESCE(ARRAY(SELECT DISTINCT p.environment FROM compat_lc_promotions p \
                               WHERE p.bundle_id = b.id), '{}') \
         FROM compat_lc_bundles b WHERE b.deleted_at IS NULL AND NOT b.draft \
         ORDER BY b.name, b.created_at",
    )
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let now = Utc::now();
    Ok(rows
        .into_iter()
        .filter(|(_, name, _, project, created, envs)| {
            bundle_matches(doc, name, project.as_deref(), *created, envs, now)
        })
        .map(|(id, name, version, _, _, _)| Planned {
            item: Item {
                path: format!("{name}/{version}"),
                package: name.clone(),
                version: version.clone(),
                size: 0,
            },
            action: Action::Bundle { id, name, version },
        })
        .collect())
}

async fn plan(
    db: &StorePool,
    kind: PolicyKind,
    doc: &Value,
) -> Result<Vec<Planned>, ArtifactoryError> {
    match kind {
        PolicyKind::Package => plan_packages(db, doc).await,
        PolicyKind::Build => plan_builds(db, doc).await,
        PolicyKind::ReleaseBundle => plan_bundles(db, doc).await,
    }
}

/// Why `repo`/`path` may not be cleaned, when a live release bundle
/// protects it or it lies in a bundle repository.
pub fn protected_refusal(repo: &str, path: &str, target: &guard::Target) -> Option<String> {
    if target.package_type.as_deref() == Some(BUNDLE_PACKAGE_TYPE) {
        return Some(format!("'{repo}' is a release bundle repository"));
    }
    target.protecting_bundle.as_ref().map(|(name, version)| {
        format!(
            "'{repo}/{}' is protected by release bundle '{name}' version '{version}'",
            guard::normalize(path)
        )
    })
}

/// Whether a policy document asks to bypass the trash can.
fn skips_trashcan(doc: &Value) -> bool {
    doc.get("skipTrashcan").and_then(Value::as_bool) == Some(true)
}

/// Soft-delete every live file at or below each of the candidate's paths
/// through the native artifact service and, for a container repository,
/// drop the tag row. With `skip_trash` the deleted rows are purged at once
/// (row and stored object); otherwise each file's compat properties move
/// into the trash can like a manual delete's do.
async fn delete_package(
    state: &SharedState,
    c: &Candidate,
    skip_trash: bool,
) -> Result<(), String> {
    let repo = RepositoryService::new(state.db.clone())
        .get_by_key(&c.repo_key)
        .await
        .map_err(|e| e.to_string())?;
    let storage = state
        .storage_for_repo(&repo.storage_location())
        .map_err(|e| e.to_string())?;
    let service = state.create_artifact_service(storage);
    // A file a live release bundle promoted stays (REQ-LIFECYCLE-019, finding
    // 6 of the wave review): the version fails before anything is deleted.
    for path in &c.delete_paths {
        let target = guard::lookup(&state.db, &c.repo_key, path, true)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(refusal) = protected_refusal(&c.repo_key, path, &target) {
            return Err(refusal);
        }
    }
    for path in &c.delete_paths {
        let rows: Vec<(Uuid, String)> = arsenal_store::query_as(
            "SELECT id, path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
             AND (path = $2 OR starts_with(path, $2 || '/'))",
        )
        .bind(repo.id)
        .bind(path)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for (id, file) in rows {
            if let Err(e) = service.delete(id).await {
                // A file removed meanwhile is gone either way.
                if !matches!(e, crate::error::AppError::NotFound(_)) {
                    return Err(e.to_string());
                }
                continue;
            }
            if skip_trash {
                purge(state, id).await?;
            } else {
                trash::on_delete(state, &c.repo_key, "local", &file, None).await;
            }
        }
        arsenal_store::query(
            "DELETE FROM compat_properties WHERE repository_id = $1 \
             AND (path = $2 OR starts_with(path, $2 || '/'))",
        )
        .bind(repo.id)
        .bind(path)
        .execute(&state.db)
        .await
        .map_err(|e| e.to_string())?;
    }
    if repo.format.handler_key() == "oci" {
        arsenal_store::query(
            "DELETE FROM oci_tags WHERE repository_id = $1 AND name = $2 AND tag = $3",
        )
        .bind(repo.id)
        .bind(&c.package)
        .bind(&c.version)
        .execute(&state.db)
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Purge the just soft-deleted row `id` (`skipTrashcan`). Container content
/// the trash service refuses to purge (`Conflict`) stays soft-deleted, and a
/// row purged meanwhile is gone either way.
async fn purge(state: &SharedState, id: Uuid) -> Result<(), String> {
    match crate::api::handlers::trash::trash_service(state)
        .purge(id)
        .await
    {
        Ok(_)
        | Err(crate::error::AppError::NotFound(_))
        | Err(crate::error::AppError::Conflict(_)) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

async fn delete_item(state: &SharedState, action: &Action, skip_trash: bool) -> Result<(), String> {
    match action {
        Action::Package(c) => delete_package(state, c, skip_trash).await,
        Action::Build { name, number } => {
            arsenal_store::query("DELETE FROM compat_build_info WHERE name = $1 AND number = $2")
                .bind(name)
                .bind(number)
                .execute(&state.db)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        Action::Bundle { id, name, version } => {
            let manifest = crate::compat::lifecycle::bundles::create::manifest_path(name, version);
            crate::compat::lifecycle::bundles::store::delete_version(
                &state.db,
                *id,
                &manifest,
                "cleanup-policy",
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
        }
    }
}

async fn stop_requested(db: &StorePool, id: i64) -> bool {
    arsenal_store::query_scalar("SELECT stop_requested FROM compat_cu_runs WHERE trigger_id = $1")
        .bind(id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

async fn finish(db: &StorePool, id: i64, status: &str) {
    if let Err(e) = arsenal_store::query(
        "UPDATE compat_cu_runs SET status = $2, finished_at = now() WHERE trigger_id = $1",
    )
    .bind(id)
    .bind(status)
    .execute(db)
    .await
    {
        tracing::error!("compat cleanup run {id}: cannot record status {status}: {e}");
    }
}

/// The run itself: select, record the items, delete unless dry.
async fn work(state: SharedState, id: i64, key: String, kind: PolicyKind, doc: Value, dry: bool) {
    let db = state.db.clone();
    let planned = match plan(&db, kind, &doc).await {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(
                "compat cleanup run {id}: selection failed: {:?}",
                e.messages
            );
            return finish(&db, id, "FAILED").await;
        }
    };
    let items: Vec<&Item> = planned.iter().map(|p| &p.item).collect();
    if let Err(e) = arsenal_store::query(
        "UPDATE compat_cu_runs SET total_items = $2, candidates = $3 WHERE trigger_id = $1",
    )
    .bind(id)
    .bind(planned.len() as i64)
    .bind(json!(items))
    .execute(&db)
    .await
    {
        tracing::error!("compat cleanup run {id}: {e}");
        return finish(&db, id, "FAILED").await;
    }
    let mut stopped = false;
    let skip_trash = skips_trashcan(&doc);
    if !dry {
        for p in &planned {
            if stop_requested(&db, id).await {
                stopped = true;
                break;
            }
            let (cleaned, failed, bytes) = match delete_item(&state, &p.action, skip_trash).await {
                Ok(()) => (1i64, 0i64, p.item.size),
                Err(e) => {
                    tracing::warn!("compat cleanup run {id}: {} not deleted: {e}", p.item.path);
                    (0, 1, 0)
                }
            };
            let _ = arsenal_store::query(
                "UPDATE compat_cu_runs SET cleaned_items = cleaned_items + $2, \
                 failed_items = failed_items + $3, bytes_processed = bytes_processed + $4 \
                 WHERE trigger_id = $1",
            )
            .bind(id)
            .bind(cleaned)
            .bind(failed)
            .bind(bytes)
            .execute(&db)
            .await;
        }
    }
    let report: Vec<Item> = items.into_iter().cloned().collect();
    super::reports::write_report(&state, id, &key, &report, dry).await;
    finish(&db, id, final_status(stopped, false)).await;
}

/// Insert a `RUNNING` run row; its `trigger_id`.
async fn start(
    db: &StorePool,
    key: &str,
    kind: PolicyKind,
    dry: bool,
    manual: bool,
) -> Result<i64, ArtifactoryError> {
    arsenal_store::query_scalar(
        "INSERT INTO compat_cu_runs (policy_key, item_type, dry_run, manual) \
         VALUES ($1, $2, $3, $4) RETURNING trigger_id",
    )
    .bind(key)
    .bind(kind.item_type())
    .bind(dry)
    .bind(manual)
    .fetch_one(db)
    .await
    .map_err(db_err)
}

/// `PUT $CU/<kind>/policies/<key>/run[?dryRun=true]`.
pub async fn trigger(
    State(state): State<SharedState>,
    uri: OriginalUri,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> Answer {
    let kind = super::crud::kind_of_path(uri.0.path())
        .ok_or_else(|| ArtifactoryError::not_found("Not Found"))?;
    let (doc, enabled) = store::get(&state.db, kind, &key)
        .await?
        .ok_or_else(|| not_found(&key))?;
    if !enabled {
        return Err(ArtifactoryError::bad_request(format!(
            "Policy '{key}' is disabled"
        )));
    }
    if store::is_running(&state.db, &key).await? {
        return Err(ArtifactoryError::bad_request(format!(
            "Policy '{key}' already has a run in progress"
        )));
    }
    let dry = is_dry_run(uri.0.query());
    let id = start(&state.db, &key, kind, dry, true).await?;
    tokio::spawn(work(state.clone(), id, key.clone(), kind, doc, dry));
    Ok((StatusCode::ACCEPTED, Json(json!({ "triggerId": id }))).into_response())
}

/// `PUT $CU/policies/runs/<runId> {"action":"stop"}`.
pub async fn stop(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(run_id): Path<String>,
    body: axum::body::Bytes,
) -> Answer {
    let action = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.get("action").and_then(Value::as_str).map(str::to_string));
    if !action.is_some_and(|a| a.eq_ignore_ascii_case("stop")) {
        return Err(ArtifactoryError::bad_request(
            "Invalid action, the supported action is 'stop'",
        ));
    }
    let Ok(id) = run_id.parse::<i64>() else {
        return Err(ArtifactoryError::not_found(format!(
            "Run '{run_id}' does not exist"
        )));
    };
    let status: Option<String> =
        arsenal_store::query_scalar("SELECT status FROM compat_cu_runs WHERE trigger_id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await
            .map_err(db_err)?;
    if let Some(refusal) = stop_refusal(id, status.as_deref()) {
        return Err(refusal);
    }
    arsenal_store::query("UPDATE compat_cu_runs SET stop_requested = true WHERE trigger_id = $1")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    Ok(StatusCode::OK.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promoted_files_and_bundle_repositories_are_not_cleaned() {
        let free = guard::Target::default();
        assert_eq!(protected_refusal("g", "a/b", &free), None);
        let promoted = guard::Target {
            package_type: Some("generic".into()),
            protecting_bundle: Some(("rb".into(), "1".into())),
        };
        let m = protected_refusal("g", "/a/b", &promoted).unwrap();
        assert!(m.contains("'g/a/b'") && m.contains("'rb'") && m.contains("'1'"));
        let bundles = guard::Target {
            package_type: Some(BUNDLE_PACKAGE_TYPE.into()),
            protecting_bundle: None,
        };
        assert!(protected_refusal("release-bundles-v2", "x", &bundles).is_some());
    }

    #[test]
    fn only_an_explicit_skip_trashcan_bypasses_the_trash() {
        assert!(skips_trashcan(&json!({"skipTrashcan": true})));
        assert!(!skips_trashcan(&json!({"skipTrashcan": false})));
        assert!(!skips_trashcan(&json!({"skipTrashcan": "true"})));
        assert!(!skips_trashcan(&json!({})));
    }

    fn ago(days: i64) -> DateTime<Utc> {
        Utc::now() - Duration::days(days)
    }

    #[test]
    fn dry_run_flag() {
        assert!(is_dry_run(Some("dryRun=true")));
        assert!(is_dry_run(Some("a=b&dryRun=TRUE")));
        assert!(!is_dry_run(Some("dryRun=false")));
        assert!(!is_dry_run(Some("dryRun")));
        assert!(!is_dry_run(None));
    }

    #[test]
    fn builds_match_by_name_and_age() {
        let doc = json!({"searchCriteria":{"includedBuilds":[{"name":"app-*","projectKey":""}],
                                           "createdBeforeInDays":30}});
        let now = Utc::now();
        assert!(build_matches(&doc, "app-1", ago(40), now));
        assert!(!build_matches(&doc, "app-1", ago(10), now));
        assert!(!build_matches(&doc, "other", ago(40), now));
        let months = json!({"searchCriteria":{"includedBuilds":[{"name":"**"}],
                                              "createdBeforeInMonths":1}});
        assert!(build_matches(&months, "x", ago(31), now));
        assert!(!build_matches(&months, "x", ago(29), now));
        let none = json!({"searchCriteria":{"includedBuilds":[]}});
        assert!(!build_matches(&none, "x", ago(400), now));
    }

    #[test]
    fn bundles_honour_projects_and_promotions() {
        let doc = json!({"searchCriteria":{
            "releaseBundles":[{"name":"**","projectKey":""},{"name":"p-*","projectKey":"proj"}],
            "excludePromotedEnvironments":["PROD*"], "createdBeforeInDays":1}});
        let now = Utc::now();
        assert!(bundle_matches(&doc, "rb", None, ago(2), &[], now));
        assert!(!bundle_matches(&doc, "rb", None, ago(0), &[], now));
        assert!(!bundle_matches(
            &doc,
            "rb",
            None,
            ago(2),
            &["PROD-EU".into()],
            now
        ));
        assert!(bundle_matches(
            &doc,
            "rb",
            None,
            ago(2),
            &["DEV".into()],
            now
        ));
        let scoped =
            json!({"searchCriteria":{"releaseBundles":[{"name":"p-*","projectKey":"proj"}]}});
        assert!(bundle_matches(
            &scoped,
            "p-1",
            Some("proj"),
            ago(0),
            &[],
            now
        ));
        assert!(!bundle_matches(&scoped, "p-1", Some("x"), ago(0), &[], now));
        assert!(!bundle_matches(
            &scoped,
            "q-1",
            Some("proj"),
            ago(0),
            &[],
            now
        ));
    }

    #[test]
    fn stop_answers() {
        assert_eq!(stop_refusal(1, None).unwrap().status, StatusCode::NOT_FOUND);
        assert!(stop_refusal(1, Some("RUNNING")).is_none());
        assert_eq!(
            stop_refusal(1, Some("COMPLETED")).unwrap().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn statuses() {
        assert_eq!(final_status(false, false), "COMPLETED");
        assert_eq!(final_status(true, false), "STOPPED");
        assert_eq!(final_status(true, true), "FAILED");
    }

    #[test]
    fn items_serialise_for_reports() {
        let i = Item {
            path: "r/a/b.txt".into(),
            package: "a".into(),
            version: "b.txt".into(),
            size: 3,
        };
        let v = json!(vec![&i]);
        assert_eq!(v[0]["path"], "r/a/b.txt");
        let back: Vec<Item> = serde_json::from_value(v).unwrap();
        assert_eq!(back, vec![i]);
    }
}
