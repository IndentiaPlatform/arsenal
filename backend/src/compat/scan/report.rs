//! Report generation (plan task 6.1): a report created through
//! [`crate::compat::xray::reports`] is produced in the background from the
//! stored findings, licences and violations of the artifacts in its scope.
//!
//! The job waits [`START_DELAY`] in `pending` (an abort sent right after the
//! create lands, as on the original), turns `running`, walks the scope's
//! artifacts (checking for an abort or delete between artifacts) and stores
//! the rows with `completed`. Reports left `pending`/`running` by a restart
//! are picked up again by [`resume`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arsenal_store::StorePool;
use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::scan::{build, findings, oprisk, state, view};
use crate::compat::xray::report_model::{self as model, ArtifactCtx, Kind};
use crate::compat::xray::report_rows as rows;
use crate::compat::xray::summary::Located;
use crate::util::glob::glob_match;

/// How long a new report stays `pending` before it runs.
pub const START_DELAY: Duration = Duration::from_secs(2);

/// Starts the job of report `id`.
pub fn spawn(state: SharedState, id: i64) {
    tokio::spawn(async move {
        tokio::time::sleep(START_DELAY).await;
        if let Err(e) = run(&state, id).await {
            tracing::warn!(error = %e, id, "compat xray report failed");
            let _ = arsenal_store::query(
                "UPDATE compat_xr_reports SET status = 'failed', error = $2, end_time = now() \
                 WHERE id = $1 AND status IN ('pending', 'running')",
            )
            .bind(id)
            .bind(e.to_string())
            .execute(&state.db)
            .await;
        }
    });
}

/// Restarts the jobs of reports a restart interrupted.
pub fn resume(state: &SharedState) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if cfg!(test) || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        STARTED.store(false, Ordering::SeqCst);
        return;
    };
    let state = state.clone();
    handle.spawn(async move {
        let ids: Vec<i64> = arsenal_store::query_scalar(
            "SELECT id FROM compat_xr_reports WHERE status IN ('pending', 'running') ORDER BY id",
        )
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
        for id in ids {
            spawn(state.clone(), id);
        }
    });
}

async fn still_running(db: &StorePool, id: i64) -> arsenal_store::Result<bool> {
    let s: Option<String> =
        arsenal_store::query_scalar("SELECT status FROM compat_xr_reports WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?;
    Ok(s.as_deref() == Some("running"))
}

/// Produces report `id`.
pub async fn run(state: &SharedState, id: i64) -> arsenal_store::Result<()> {
    let db = &state.db;
    let row: Option<(String, Value)> = arsenal_store::query_as(
        "UPDATE compat_xr_reports SET status = 'running' \
         WHERE id = $1 AND status IN ('pending', 'running') RETURNING kind, request",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    let Some((kind, request)) = row else {
        return Ok(());
    };
    let Some(kind) = Kind::from_segment(&kind) else {
        return Ok(());
    };
    let artifacts = scope(db, &request).await?;
    arsenal_store::query("UPDATE compat_xr_reports SET total_artifacts = $2 WHERE id = $1")
        .bind(id)
        .bind(artifacts.len() as i32)
        .execute(db)
        .await?;
    let mut rows: Vec<Value> = Vec::new();
    for (n, a) in artifacts.iter().enumerate() {
        if !still_running(db, id).await? {
            return Ok(());
        }
        rows.extend(artifact_rows(state, kind, &request, a).await?);
        arsenal_store::query("UPDATE compat_xr_reports SET processed_artifacts = $2 WHERE id = $1")
            .bind(id)
            .bind((n + 1) as i32)
            .execute(db)
            .await?;
    }
    arsenal_store::query(
        "UPDATE compat_xr_reports SET status = 'completed', rows = $2, end_time = now(), \
         processed_artifacts = total_artifacts WHERE id = $1 AND status = 'running'",
    )
    .bind(id)
    .bind(Value::Array(rows))
    .execute(db)
    .await?;
    Ok(())
}

/// Whether `path` passes a repository scope's path patterns.
pub fn path_selected(path: &str, include: &[String], exclude: &[String]) -> bool {
    (include.is_empty() || include.iter().any(|p| glob_match(p, path)))
        && !exclude.iter().any(|p| glob_match(p, path))
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The live artifacts a report's `resources` name.
pub async fn scope(db: &StorePool, request: &Value) -> arsenal_store::Result<Vec<Located>> {
    let res = request.get("resources").cloned().unwrap_or(json!({}));
    let mut out: Vec<Located> = Vec::new();
    for r in res
        .get("repositories")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = r.get("name").and_then(Value::as_str).unwrap_or("");
        let mut keys = vec![name.to_string()];
        keys.extend(state::stored_key(name).map(str::to_string));
        let include = strings(r.get("include_path_patterns"));
        let exclude = strings(r.get("exclude_path_patterns"));
        let rows: Vec<Located> = arsenal_store::query_as(
            "SELECT a.id, r.key AS repo_key, a.path, \
             COALESCE(a.checksum_sha256::text, '') AS sha256, r.format::text AS format \
             FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
             WHERE a.is_deleted = false AND r.key = ANY($1) ORDER BY r.key, a.path",
        )
        .bind(&keys)
        .fetch_all(db)
        .await?;
        out.extend(
            rows.into_iter()
                .filter(|a| path_selected(&a.path, &include, &exclude)),
        );
    }
    if let Some(b) = res.get("builds") {
        out.extend(build_members(db, b).await?);
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(a.id));
    Ok(out)
}

async fn build_members(db: &StorePool, builds: &Value) -> arsenal_store::Result<Vec<Located>> {
    let latest = builds
        .get("number_of_latest_versions")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .max(1);
    let mut names = strings(builds.get("names"));
    for item in builds
        .get("builds_with_repos")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(b) = item
            .get("build")
            .and_then(Value::as_str)
            .filter(|b| !b.is_empty())
        {
            names.push(b.to_string());
        }
    }
    let include = strings(builds.get("include_patterns"));
    let exclude = strings(builds.get("exclude_patterns"));
    if !include.is_empty() {
        let all: Vec<String> =
            arsenal_store::query_scalar("SELECT DISTINCT name FROM compat_build_info")
                .fetch_all(db)
                .await?;
        names.extend(
            all.into_iter()
                .filter(|n| path_selected(n, &include, &exclude)),
        );
    }
    let mut out = Vec::new();
    for name in names {
        let bodies: Vec<Value> = arsenal_store::query_scalar(
            "SELECT body FROM compat_build_info WHERE name = $1 \
             ORDER BY started DESC, created_at DESC LIMIT $2",
        )
        .bind(&name)
        .bind(latest)
        .fetch_all(db)
        .await?;
        for body in bodies {
            out.extend(build::members(db, &build::checksums(&body)).await?);
        }
    }
    Ok(out)
}

/// Whether build `name` has run `number`.
pub async fn build_version_exists(
    db: &StorePool,
    name: &str,
    number: &str,
) -> arsenal_store::Result<bool> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_build_info WHERE name = $1 AND number = $2)",
    )
    .bind(name)
    .bind(number)
    .fetch_one(db)
    .await
}

async fn scanned_at(db: &StorePool, id: Uuid) -> arsenal_store::Result<Option<DateTime<Utc>>> {
    let t: Option<Option<DateTime<Utc>>> = arsenal_store::query_scalar(
        "SELECT scanned_at FROM compat_xr_artifacts WHERE artifact_id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(t.flatten())
}

/// The rows one artifact adds to a report of `kind`.
pub async fn artifact_rows(
    state: &SharedState,
    kind: Kind,
    request: &Value,
    a: &Located,
) -> arsenal_store::Result<Vec<Value>> {
    let db = &state.db;
    let runs = state::latest_runs(db, &[a.id])
        .await
        .map_err(|e| arsenal_store::Error::Protocol(e.to_string()))?
        .remove(&a.id)
        .unwrap_or_default();
    if state::sca(&runs) != state::Status::Done {
        return Ok(Vec::new());
    }
    findings::ensure(db, Some(&state.storage_registry), a.id).await?;
    let ctx = ArtifactCtx {
        repo_key: a.repo_key.clone(),
        path: a.path.clone(),
        scanned_at: scanned_at(db, a.id)
            .await?
            .or_else(|| state::scanned_at(&runs)),
        project_keys: Vec::new(),
    };
    let comps = view::components(db, a.id).await?;
    Ok(match kind {
        Kind::Vulnerabilities => model::vuln_rows(&ctx, &view::issues(db, a.id).await?, &comps),
        Kind::Licenses => model::license_rows(&ctx, &comps),
        Kind::CveSearch => {
            let cve = request.get("cve").and_then(Value::as_str).unwrap_or("");
            model::cve_rows(&ctx, &view::issues(db, a.id).await?, &comps, cve)
        }
        Kind::Violations => {
            let filters = request.get("filters").cloned().unwrap_or(json!({}));
            let facts = violation_facts(db, a.id).await?;
            let oprisk = if facts.iter().any(|f| f.kind == "operational_risk") {
                oprisk_fields(db, &comps).await?
            } else {
                HashMap::new()
            };
            let issues = view::issues(db, a.id).await?;
            let vctx = rows::ViolationCtx {
                artifact: &ctx,
                sha256: a.sha256.trim(),
                issues: &issues,
                comps: &comps,
                oprisk: &oprisk,
            };
            rows::violation_rows(&vctx, &facts)
                .into_iter()
                .filter(|r| model::violation_matches(r, &filters))
                .collect()
        }
        Kind::OperationalRisks => {
            let filters = request.get("filters").cloned().unwrap_or(json!({}));
            rows::oprisk_rows(&ctx, &comps, &oprisk_fields(db, &comps).await?)
                .into_iter()
                .filter(|r| oprisk_matches(r, &filters))
                .collect()
        }
    })
}

/// The operational-risk row fields of `comps`, by component id.
async fn oprisk_fields(
    db: &StorePool,
    comps: &[view::ComponentView],
) -> arsenal_store::Result<HashMap<String, Map<String, Value>>> {
    Ok(oprisk::assessments(db, comps)
        .await?
        .into_iter()
        .map(|(id, a)| (id, a.fields()))
        .collect())
}

/// Whether an operational-risk row passes the report's `filters`
/// (`risks[]`, `component`, `artifact`).
pub fn oprisk_matches(row: &Value, filters: &Value) -> bool {
    let get = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("");
    let risks = strings(filters.get("risks"));
    if !risks.is_empty() && !risks.iter().any(|r| r.eq_ignore_ascii_case(get("risk"))) {
        return false;
    }
    for key in ["component", "artifact"] {
        if let Some(p) = filters.get(key).and_then(Value::as_str) {
            if !glob_match(&p.to_ascii_lowercase(), &get(key).to_ascii_lowercase()) {
                return false;
            }
        }
    }
    true
}

#[derive(arsenal_store::FromRow)]
struct ViolationRow {
    kind: String,
    severity: String,
    issue_id: String,
    components: Vec<String>,
    watch_id: Uuid,
    watch_name: String,
    policy_name: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    rule_id: Option<Uuid>,
    rule_author: Option<String>,
    rule_created: Option<DateTime<Utc>>,
    rule_notes: Option<String>,
}

/// The stored violations of an artifact, with the ignore rule that covers
/// each of them.
async fn violation_facts(
    db: &StorePool,
    artifact_id: Uuid,
) -> arsenal_store::Result<Vec<rows::ViolationFact>> {
    let found: Vec<ViolationRow> = arsenal_store::query_as(
        "SELECT v.kind, v.severity, v.issue_id, v.components, w.id AS watch_id, \
         w.name AS watch_name, p.name AS policy_name, v.created_at, v.updated_at, \
         g.id AS rule_id, g.author AS rule_author, g.created_at AS rule_created, \
         g.notes AS rule_notes \
         FROM compat_xr_violations v \
         JOIN compat_xr_watches w ON w.id = v.watch_id \
         JOIN compat_xr_policies p ON p.id = v.policy_id \
         LEFT JOIN compat_xr_ignore_rules g ON g.id = v.ignore_rule_id \
         WHERE v.artifact_id = $1 ORDER BY v.created_at, v.issue_id, p.name",
    )
    .bind(artifact_id)
    .fetch_all(db)
    .await?;
    Ok(found
        .into_iter()
        .map(|r| rows::ViolationFact {
            kind: r.kind,
            severity: r.severity,
            issue_id: r.issue_id,
            components: r.components,
            watch_id: r.watch_id,
            watch_name: r.watch_name,
            policy_name: r.policy_name,
            ignore: r.rule_id.map(|id| rows::IgnoreRef {
                id,
                author: r.rule_author.unwrap_or_default(),
                created: r.rule_created.unwrap_or(r.created_at),
                notes: r.rule_notes.unwrap_or_default(),
            }),
            created: r.created_at,
            updated: r.updated_at,
        })
        .collect())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_patterns_include_then_exclude() {
        let inc = vec!["lodash/*".to_string()];
        let exc = vec!["x/*".to_string()];
        assert!(path_selected("lodash/-/lodash-4.17.15.tgz", &inc, &exc));
        assert!(!path_selected("other/a.tgz", &inc, &exc));
        assert!(!path_selected("x/a.tgz", &[], &exc));
        assert!(path_selected("any/thing", &[], &[]));
    }

    #[test]
    fn oprisk_rows_follow_the_report_filters() {
        let row = json!({"risk":"High","component":"npm://lodash:4.17.15","artifact":"npm://lodash:4.17.15"});
        assert!(oprisk_matches(&row, &json!({})));
        assert!(oprisk_matches(&row, &json!({"risks":["high","Low"]})));
        assert!(!oprisk_matches(&row, &json!({"risks":["None"]})));
        assert!(oprisk_matches(&row, &json!({"component":"*LODASH*"})));
        assert!(!oprisk_matches(&row, &json!({"artifact":"*react*"})));
    }
}
