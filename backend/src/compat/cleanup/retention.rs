//! Retention dashboard views under `$RT` (REQ-AF-CLEANUP-020).
//!
//! - `GET $RT/coverage`: local repositories covered by an enabled cleanup
//!   policy, plus the uncovered ones with their storage size;
//! - `GET $RT/policies/failures`: policies whose latest run failed;
//! - `GET $RT/impact?time_window_days=N`: bytes cleaned by real runs in the
//!   window, per policy (runs outlive their policy, so deleted policies stay);
//! - `GET $RT/repositories/<repo>/status`: the cleanup policies covering a
//!   repository with their recent real runs.
//!
//! Everything is read from `compat_cu_policies`, `compat_cu_runs` and the
//! native repositories and artifacts.

use std::collections::BTreeMap;

use axum::{
    extract::{Path, RawQuery, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use super::crud::hosts_packages;
use super::select::{all_repos, repos_in_scope, Criteria, RepoRow};
use super::views::query_param;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;

type Answer = Result<Response, ArtifactoryError>;

/// `$RT`: the retention dashboard root.
pub const RT: &str = "/artifactory/api/retentionTools";

/// How many recent runs a repository status lists per policy.
const RECENT_RUNS: usize = 5;

/// The retention view routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{RT}/coverage"), get(coverage))
        .route(&format!("{RT}/policies/failures"), get(failures))
        .route(&format!("{RT}/impact"), get(impact))
        .route(
            &format!("{RT}/repositories/{{repo}}/status"),
            get(repo_status),
        )
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    tracing::error!("compat retention views: {e}");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

/// A stored policy, as the views need it.
#[derive(Debug, Clone)]
pub struct Policy {
    pub key: String,
    pub enabled: bool,
    pub criteria: Criteria,
}

/// A finished real run, as the views need it.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub policy_key: String,
    pub status: String,
    pub bytes: i64,
    pub started: DateTime<Utc>,
}

/// The dashboard status of a run status.
pub fn run_status(status: &str) -> &str {
    match status {
        "COMPLETED" => "SUCCESS",
        other => other,
    }
}

/// `time_window_days`: required, a positive integer.
pub fn window_days(query: Option<&str>) -> Result<i64, ArtifactoryError> {
    let raw = query_param(query, "time_window_days")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            ArtifactoryError::bad_request("Query parameter 'time_window_days' is required.")
        })?;
    raw.trim()
        .parse::<i64>()
        .ok()
        .filter(|d| *d > 0)
        .ok_or_else(|| {
            ArtifactoryError::bad_request(
                "Query parameter 'time_window_days' must be a positive integer.",
            )
        })
}

/// Whether any of `policies` covers `repo`.
fn covering<'a>(policies: &'a [Policy], repo: &RepoRow) -> Vec<&'a Policy> {
    policies
        .iter()
        .filter(|p| !repos_in_scope(&p.criteria, std::slice::from_ref(repo)).is_empty())
        .collect()
}

/// The coverage document; `sizes` maps repository ids to stored bytes.
pub fn coverage_doc(repos: &[RepoRow], policies: &[Policy], sizes: &BTreeMap<Uuid, i64>) -> Value {
    let enabled: Vec<Policy> = policies.iter().filter(|p| p.enabled).cloned().collect();
    let local: Vec<&RepoRow> = repos
        .iter()
        .filter(|r| hosts_packages(r.repo_type.clone()))
        .collect();
    let (protected, unprotected): (Vec<&RepoRow>, Vec<&RepoRow>) = local
        .iter()
        .partition(|r| !covering(&enabled, r).is_empty());
    let total = local.len();
    let pct = if total == 0 {
        0.0
    } else {
        (protected.len() as f64 * 10000.0 / total as f64).round() / 100.0
    };
    let list: Vec<Value> = unprotected
        .iter()
        .map(|r| {
            json!({
                "repo_name": r.key,
                "project_key": r.project,
                "storage_size_bytes": sizes.get(&r.id).copied().unwrap_or(0),
            })
        })
        .collect();
    json!({
        "scope": "GLOBAL",
        "total_repositories": total,
        "protected_repositories_count": protected.len(),
        "unprotected_repositories_count": list.len(),
        "coverage_percentage": pct,
        "unprotected_repositories": list,
    })
}

/// The failures document: policies whose latest run (`latest`, newest
/// first per policy) failed.
pub fn failures_doc(policies: &[Policy], latest: &[Run]) -> Value {
    let list: Vec<Value> = policies
        .iter()
        .filter_map(|p| {
            let r = latest.iter().find(|r| r.policy_key == p.key)?;
            (r.status == "FAILED").then(|| {
                json!({
                    "policy_name": p.key,
                    "policy_type": "CLEANUP",
                    "enabled": p.enabled,
                    "last_run_time": r.started.timestamp_millis(),
                    "run_status": "FAILED",
                })
            })
        })
        .collect();
    json!({
        "scope": "GLOBAL",
        "total_failing_policies": list.len(),
        "failing_policies": list,
    })
}

/// The impact document from the real runs inside the window.
pub fn impact_doc(days: i64, runs: &[Run]) -> Value {
    let mut per: BTreeMap<&str, i64> = BTreeMap::new();
    for r in runs {
        *per.entry(r.policy_key.as_str()).or_default() += r.bytes;
    }
    let list: Vec<Value> = per
        .iter()
        .map(|(k, b)| {
            json!({ "policy_name": k, "policy_type": "CLEANUP", "total_yield_in_window": b })
        })
        .collect();
    json!({
        "scope": "GLOBAL",
        "time_window_days": days,
        "aggregate_bytes_processed": per.values().sum::<i64>(),
        "total_policies_matched": list.len(),
        "policies": list,
    })
}

/// The repository status document; `runs` are real runs, newest first.
pub fn status_doc(repo: &RepoRow, policies: &[Policy], runs: &[Run]) -> Value {
    let applied: Vec<Value> = covering(policies, repo)
        .into_iter()
        .map(|p| {
            let recent: Vec<Value> = runs
                .iter()
                .filter(|r| r.policy_key == p.key)
                .take(RECENT_RUNS)
                .map(|r| {
                    json!({
                        "run_time": r.started.timestamp_millis(),
                        "run_status": run_status(&r.status),
                        "bytes_processed": r.bytes,
                    })
                })
                .collect();
            json!({
                "policy_name": p.key,
                "policy_type": "CLEANUP",
                "enabled": p.enabled,
                "recent_runs": recent,
            })
        })
        .collect();
    json!({ "repository": repo.key, "applied_policies": applied })
}

async fn policies(db: &arsenal_store::StorePool) -> Result<Vec<Policy>, ArtifactoryError> {
    let rows: Vec<(String, bool, Value)> = arsenal_store::query_as(
        "SELECT policy_key, enabled, document FROM compat_cu_policies ORDER BY policy_key",
    )
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .map(|(key, enabled, doc)| Policy {
            key,
            enabled,
            criteria: Criteria::from_policy(&doc),
        })
        .collect())
}

type RunTuple = (String, String, i64, DateTime<Utc>);

fn to_runs(rows: Vec<RunTuple>) -> Vec<Run> {
    rows.into_iter()
        .map(|(policy_key, status, bytes, started)| Run {
            policy_key,
            status,
            bytes,
            started,
        })
        .collect()
}

/// `GET $RT/coverage`.
pub async fn coverage(State(state): State<SharedState>, CompatAdmin(_): CompatAdmin) -> Answer {
    let repos = all_repos(&state.db).await?;
    let pols = policies(&state.db).await?;
    let sizes: Vec<(Uuid, i64)> = arsenal_store::query_as(
        "SELECT repository_id, COALESCE(SUM(size_bytes), 0)::BIGINT FROM artifacts \
         WHERE is_deleted = false GROUP BY repository_id",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let sizes: BTreeMap<Uuid, i64> = sizes.into_iter().collect();
    Ok(Json(coverage_doc(&repos, &pols, &sizes)).into_response())
}

/// `GET $RT/policies/failures`.
pub async fn failures(State(state): State<SharedState>, CompatAdmin(_): CompatAdmin) -> Answer {
    let pols = policies(&state.db).await?;
    let latest: Vec<RunTuple> = arsenal_store::query_as(
        "SELECT DISTINCT ON (policy_key) policy_key, status, bytes_processed, started_at \
         FROM compat_cu_runs WHERE status <> 'RUNNING' ORDER BY policy_key, trigger_id DESC",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(failures_doc(&pols, &to_runs(latest))).into_response())
}

/// `GET $RT/impact?time_window_days=N`.
pub async fn impact(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    RawQuery(query): RawQuery,
) -> Answer {
    let days = window_days(query.as_deref())?;
    let since = Utc::now() - Duration::days(days);
    let rows: Vec<RunTuple> = arsenal_store::query_as(
        "SELECT policy_key, status, bytes_processed, started_at FROM compat_cu_runs \
         WHERE dry_run = false AND status <> 'RUNNING' AND started_at >= $1 \
         ORDER BY trigger_id DESC",
    )
    .bind(since)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(impact_doc(days, &to_runs(rows))).into_response())
}

/// `GET $RT/repositories/<repo>/status`.
pub async fn repo_status(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(repo): Path<String>,
) -> Answer {
    let repos = all_repos(&state.db).await?;
    let row = repos
        .iter()
        .find(|r| r.key == repo)
        .ok_or_else(|| ArtifactoryError::not_found(format!("Repository '{repo}' not found")))?;
    let pols = policies(&state.db).await?;
    let keys: Vec<String> = covering(&pols, row).iter().map(|p| p.key.clone()).collect();
    let rows: Vec<RunTuple> = arsenal_store::query_as(
        "SELECT policy_key, status, bytes_processed, started_at FROM compat_cu_runs \
         WHERE policy_key = ANY($1) AND dry_run = false AND status <> 'RUNNING' \
         ORDER BY trigger_id DESC",
    )
    .bind(&keys)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(status_doc(row, &pols, &to_runs(rows))).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::repository::{RepositoryFormat, RepositoryType};

    fn repo(key: &str, t: RepositoryType) -> RepoRow {
        RepoRow {
            id: Uuid::new_v4(),
            key: key.into(),
            format: RepositoryFormat::Generic,
            repo_type: t,
            project: None,
        }
    }

    fn policy(key: &str, repos: &[&str], enabled: bool) -> Policy {
        let doc = json!({"searchCriteria": {"packageTypes": ["generic"], "repos": repos,
                                             "includeAllProjects": true}});
        Policy {
            key: key.into(),
            enabled,
            criteria: Criteria::from_policy(&doc),
        }
    }

    fn run(key: &str, status: &str, bytes: i64) -> Run {
        Run {
            policy_key: key.into(),
            status: status.into(),
            bytes,
            started: Utc::now(),
        }
    }

    #[test]
    fn window_is_required_and_positive() {
        let e = window_days(None).unwrap_err();
        assert_eq!(
            e.messages,
            ["Query parameter 'time_window_days' is required."]
        );
        for q in [
            "time_window_days=0",
            "time_window_days=-1",
            "time_window_days=x",
        ] {
            assert!(window_days(Some(q)).unwrap_err().messages[0].contains("positive integer"));
        }
        assert_eq!(window_days(Some("time_window_days=7")).unwrap(), 7);
    }

    #[test]
    fn coverage_counts_enabled_policies_on_local_repos() {
        let a = repo("a", RepositoryType::Local);
        let b = repo("b", RepositoryType::Local);
        let c = repo("c", RepositoryType::Remote);
        let sizes = BTreeMap::from([(b.id, 42)]);
        let pols = [policy("p", &["a"], true), policy("q", &["b"], false)];
        let v = coverage_doc(&[a, b, c], &pols, &sizes);
        assert_eq!(v["scope"], "GLOBAL");
        assert_eq!(v["total_repositories"], 2);
        assert_eq!(v["protected_repositories_count"], 1);
        assert_eq!(v["coverage_percentage"], 50.0);
        assert_eq!(v["unprotected_repositories"][0]["repo_name"], "b");
        assert_eq!(v["unprotected_repositories"][0]["storage_size_bytes"], 42);
        assert!(v["unprotected_repositories"][0]["project_key"].is_null());
        assert_eq!(coverage_doc(&[], &[], &sizes)["coverage_percentage"], 0.0);
    }

    #[test]
    fn failures_list_only_failed_latest_runs() {
        let pols = [policy("p", &["a"], true), policy("q", &["a"], true)];
        let v = failures_doc(&pols, &[run("p", "FAILED", 0), run("q", "COMPLETED", 1)]);
        assert_eq!(v["total_failing_policies"], 1);
        assert_eq!(v["failing_policies"][0]["policy_name"], "p");
    }

    #[test]
    fn impact_sums_per_policy_including_deleted_ones() {
        let v = impact_doc(
            1,
            &[
                run("gone", "COMPLETED", 10),
                run("p", "COMPLETED", 5),
                run("p", "STOPPED", 2),
            ],
        );
        assert_eq!(v["time_window_days"], 1);
        assert_eq!(v["aggregate_bytes_processed"], 17);
        assert_eq!(v["total_policies_matched"], 2);
        assert_eq!(v["policies"][0]["policy_name"], "gone");
        assert_eq!(v["policies"][0]["policy_type"], "CLEANUP");
        assert_eq!(v["policies"][0]["total_yield_in_window"], 10);
        assert_eq!(v["policies"][1]["total_yield_in_window"], 7);
    }

    #[test]
    fn status_lists_covering_policies_with_recent_runs() {
        let r = repo("r", RepositoryType::Local);
        let pols = [
            policy("p", &["r"], false),
            policy("q", &["r*"], true),
            policy("x", &["other"], true),
        ];
        let v = status_doc(&r, &pols, &[run("q", "COMPLETED", 10)]);
        assert_eq!(v["repository"], "r");
        assert_eq!(v["applied_policies"].as_array().unwrap().len(), 2);
        assert_eq!(v["applied_policies"][0]["policy_name"], "p");
        assert_eq!(v["applied_policies"][0]["enabled"], false);
        assert_eq!(v["applied_policies"][0]["recent_runs"], json!([]));
        let q = &v["applied_policies"][1];
        assert_eq!(q["policy_type"], "CLEANUP");
        assert_eq!(q["recent_runs"][0]["run_status"], "SUCCESS");
        assert_eq!(q["recent_runs"][0]["bytes_processed"], 10);
        assert_eq!(run_status("FAILED"), "FAILED");
    }
}
