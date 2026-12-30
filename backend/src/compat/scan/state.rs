//! Scan state of indexed artifacts (plan task 2.2; REQ-SCAN-012, 013, 015,
//! 016).
//!
//! The SCA state is derived live from the latest native `scan_results` row
//! of each scanner ([`sca`]); Xray's own part is when the scan worker last
//! evaluated the artifact's watches (`compat_xr_artifacts.evaluated_at`,
//! migration 1254), which tells `violations` `PENDING` from `DONE`
//! ([`violations`]). Re-indexing goes through the native scanner's public
//! prepare + scan calls, the same path `POST /api/v1/security/scan` takes.

use std::collections::HashMap;

use arsenal_store::StorePool;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::error::{AppError, Result};

/// An Xray scan status, as the wire spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotSupported,
    NotScanned,
    Pending,
    Scanning,
    Done,
    Failed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotSupported => "NOT_SUPPORTED",
            Self::NotScanned => "NOT_SCANNED",
            Self::Pending => "PENDING",
            Self::Scanning => "SCANNING",
            Self::Done => "DONE",
            Self::Failed => "FAILED",
        }
    }

    /// Whether nothing more will happen without a new scan.
    pub fn is_final(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::NotSupported)
    }
}

/// The latest native run of one scanner on one artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub scan_type: String,
    pub status: String,
    pub completed_at: Option<DateTime<Utc>>,
}

/// The SCA status of an artifact from the latest run of each scanner:
///
/// - no run yet: `PENDING` (queued; the upload hook prepares the rows)
/// - every scanner `not_applicable`: `NOT_SUPPORTED`
/// - a run still pending or running: `PENDING` while none has started,
///   else `SCANNING`
/// - otherwise `DONE` when one scanner completed (a scanner that is not
///   installed fails on every artifact and does not spoil the rest),
///   `FAILED` when all failed
pub fn sca(runs: &[Run]) -> Status {
    if runs.is_empty() {
        return Status::Pending;
    }
    let relevant: Vec<&Run> = runs
        .iter()
        .filter(|r| r.status != "not_applicable")
        .collect();
    if relevant.is_empty() {
        return Status::NotSupported;
    }
    let open = |r: &&Run| r.status == "pending" || r.status == "running";
    if relevant.iter().any(open) {
        return if relevant.iter().all(|r| r.status == "pending") {
            Status::Pending
        } else {
            Status::Scanning
        };
    }
    if relevant.iter().any(|r| r.status == "completed") {
        Status::Done
    } else {
        Status::Failed
    }
}

/// When the latest scan finished: the last finish time of the runs, once
/// they are all final.
pub fn scanned_at(runs: &[Run]) -> Option<DateTime<Utc>> {
    if !sca(runs).is_final() {
        return None;
    }
    runs.iter().filter_map(|r| r.completed_at).max()
}

/// The `violations` status: `NOT_SCANNED` when no watch covers the
/// artifact (or nothing scans it); `DONE` once the worker evaluated the
/// watches after the scan finished; `PENDING` before.
pub fn violations(
    covered: bool,
    sca: Status,
    scanned: Option<DateTime<Utc>>,
    evaluated: Option<DateTime<Utc>>,
) -> Status {
    if !covered || sca == Status::NotSupported {
        return Status::NotScanned;
    }
    if sca == Status::Failed {
        return Status::Failed;
    }
    match (sca, scanned, evaluated) {
        (Status::Done, Some(s), Some(e)) if e >= s => Status::Done,
        (Status::Done, None, Some(_)) => Status::Done,
        _ => Status::Pending,
    }
}

/// The `overall` status: the SCA status, except that a watched artifact is
/// `DONE` only once its violations are too (REQ-SCAN-013).
pub fn overall(covered: bool, sca: Status, violations: Status) -> Status {
    if covered && sca == Status::Done {
        violations
    } else {
        sca
    }
}

fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The `artifact/status` document.
pub fn status_doc(
    covered: bool,
    runs: &[Run],
    evaluated: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Value {
    let s = sca(runs);
    let scanned = scanned_at(runs);
    let v = violations(covered, s, scanned, evaluated);
    let o = overall(covered, s, v);
    let time = rfc3339(scanned.unwrap_or(now));
    let vtime = rfc3339(evaluated.filter(|_| v == Status::Done).unwrap_or(now));
    json!({
        "overall": { "status": o.as_str(), "time": time },
        "details": {
            "sca": { "status": s.as_str(), "time": time },
            "contextual_analysis": { "status": Status::NotSupported.as_str(), "time": time },
            "exposures": { "status": Status::NotScanned.as_str(), "time": time },
            "violations": { "status": v.as_str(), "time": vtime },
        },
    })
}

/// `stats/indexStatus` counters from the SCA status of each live artifact
/// of a repository: `potential` all of them, `completed` those whose scan
/// is final, `started` those being scanned.
pub fn index_counts<I: IntoIterator<Item = Status>>(statuses: I) -> Value {
    let (mut completed, mut potential, mut started) = (0u64, 0u64, 0u64);
    for s in statuses {
        potential += 1;
        if s.is_final() {
            completed += 1;
        } else if s == Status::Scanning {
            started += 1;
        }
    }
    json!({ "completed": completed, "potential": potential, "started": started })
}

/// Whether a watch's resources cover repository `key`: an `all-repos`
/// entry, or a `repository` entry naming it (a remote's cached items are
/// also addressed as `<remote>-cache`).
pub fn covers(resources: &Value, key: &str) -> bool {
    let cache = format!("{key}-cache");
    resources.as_array().is_some_and(|list| {
        list.iter().any(|r| {
            let name = r.get("name").and_then(Value::as_str).unwrap_or_default();
            match r.get("type").and_then(Value::as_str) {
                Some("all-repos") => true,
                Some("repository") => name == key || name == cache,
                _ => false,
            }
        })
    })
}

/// The repository key a request names: `<remote>-cache` addresses the
/// remote's cached items, stored under the remote itself.
pub fn stored_key(key: &str) -> Option<&str> {
    key.strip_suffix("-cache").filter(|k| !k.is_empty())
}

/// A live artifact addressed by repository key and path.
#[derive(Debug, Clone)]
pub struct Target {
    pub artifact_id: Uuid,
    pub repository_id: Uuid,
    /// The stored repository key (`<remote>` for `<remote>-cache`).
    pub repo_key: String,
}

/// Why an addressed artifact cannot be scanned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    NotIndexed,
    NotFound,
}

/// The `404` text for an unknown or unindexed artifact.
pub fn missing_text(m: &Missing, repo: &str, path: &str) -> String {
    let what = match m {
        Missing::NotIndexed => "is not indexed",
        Missing::NotFound => "does not exist",
    };
    format!("artifact at path {repo}/{path} {what}")
}

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// Resolves `repo`/`path` to a live artifact of an indexed repository.
pub async fn resolve(
    db: &StorePool,
    repo: &str,
    path: &str,
) -> Result<std::result::Result<Target, Missing>> {
    let path = path.trim_matches('/');
    let mut keys = vec![repo];
    keys.extend(stored_key(repo));
    for key in keys {
        let row: Option<(Uuid, Uuid, bool)> = arsenal_store::query_as(
            "SELECT a.id, r.id, COALESCE((c.config->>'xrayIndex')::boolean, false) \
             FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
             LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
             WHERE r.key = $1 AND a.path = ANY($2) AND a.is_deleted = false \
             ORDER BY array_position($2, a.path::text) LIMIT 1",
        )
        .bind(key)
        .bind(crate::compat::scan::inventory::image::candidates(path))
        .fetch_optional(db)
        .await
        .map_err(db_err)?;
        if let Some((artifact_id, repository_id, indexed)) = row {
            let t = Target {
                artifact_id,
                repository_id,
                repo_key: key.to_string(),
            };
            return Ok(if indexed {
                Ok(t)
            } else {
                Err(Missing::NotIndexed)
            });
        }
    }
    Ok(Err(Missing::NotFound))
}

/// A run joined with its artifact's repository format and path.
type RunRow = (Uuid, String, String, Option<DateTime<Utc>>, String, String);

/// The latest run of each scanner for each of `artifact_ids`.
pub async fn latest_runs(db: &StorePool, artifact_ids: &[Uuid]) -> Result<HashMap<Uuid, Vec<Run>>> {
    let rows: Vec<RunRow> = arsenal_store::query_as(
        "SELECT DISTINCT ON (s.artifact_id, s.scan_type) s.artifact_id, s.scan_type, \
             s.status, s.completed_at, r.format::text, a.path \
             FROM scan_results s JOIN artifacts a ON a.id = s.artifact_id \
             JOIN repositories r ON r.id = a.repository_id WHERE s.artifact_id = ANY($1) \
             ORDER BY s.artifact_id, s.scan_type, s.created_at DESC, s.id DESC",
    )
    .bind(artifact_ids)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let mut out: HashMap<Uuid, Vec<Run>> = HashMap::new();
    for (id, scan_type, status, completed_at, format, path) in rows {
        // A JSON or XML file not named as an SBOM is not scanned (REQ-XRAY-DATA-096).
        let status = if crate::compat::scan::inventory::sbom::misnamed(&format, &path) {
            "not_applicable".to_string()
        } else {
            status
        };
        out.entry(id).or_default().push(Run {
            scan_type,
            status,
            completed_at,
        });
    }
    Ok(out)
}

/// Whether an active watch covers repository `key`.
pub async fn watched(db: &StorePool, key: &str) -> Result<bool> {
    let all: Vec<Value> =
        arsenal_store::query_scalar("SELECT resources FROM compat_xr_watches WHERE active = true")
            .fetch_all(db)
            .await
            .map_err(db_err)?;
    Ok(all.iter().any(|r| covers(r, key)))
}

/// When the worker last evaluated `artifact_id`.
pub async fn evaluated_at(db: &StorePool, artifact_id: Uuid) -> Result<Option<DateTime<Utc>>> {
    let at: Option<Option<DateTime<Utc>>> = arsenal_store::query_scalar(
        "SELECT evaluated_at FROM compat_xr_artifacts WHERE artifact_id = $1",
    )
    .bind(artifact_id)
    .fetch_optional(db)
    .await
    .map_err(db_err)?;
    Ok(at.flatten())
}

/// Records that the scan of `artifact_id` finished at `scanned` and its
/// watches were evaluated now.
pub async fn mark_evaluated(
    db: &StorePool,
    artifact_id: Uuid,
    repository_id: Uuid,
    scanned: Option<DateTime<Utc>>,
) -> Result<()> {
    arsenal_store::query(
        "INSERT INTO compat_xr_artifacts (artifact_id, repository_id, scanned_at, evaluated_at) \
         SELECT $1, $2, $3, now() WHERE EXISTS (SELECT 1 FROM artifacts WHERE id = $1) \
         ON CONFLICT (artifact_id) DO UPDATE SET scanned_at = EXCLUDED.scanned_at, \
           evaluated_at = now(), updated_at = now()",
    )
    .bind(artifact_id)
    .bind(repository_id)
    .bind(scanned)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// The `artifact/status` document of a resolved artifact.
pub async fn status_of(db: &StorePool, target: &Target) -> Result<Value> {
    let runs = latest_runs(db, &[target.artifact_id])
        .await?
        .remove(&target.artifact_id)
        .unwrap_or_default();
    let covered = watched(db, &target.repo_key).await?;
    let evaluated = evaluated_at(db, target.artifact_id).await?;
    Ok(status_doc(covered, &runs, evaluated, Utc::now()))
}

/// The `stats/indexStatus` counters of repository `key` (`None`: no such
/// repository).
pub async fn index_status(db: &StorePool, key: &str) -> Result<Option<Value>> {
    let mut repo: Option<Uuid> = None;
    let mut keys = vec![key];
    keys.extend(stored_key(key));
    for k in keys {
        repo = arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
            .bind(k)
            .fetch_optional(db)
            .await
            .map_err(db_err)?;
        if repo.is_some() {
            break;
        }
    }
    let Some(repo) = repo else {
        return Ok(None);
    };
    let ids: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM artifacts WHERE repository_id = $1 AND is_deleted = false",
    )
    .bind(repo)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let runs = latest_runs(db, &ids).await?;
    let statuses = ids
        .iter()
        .map(|id| sca(runs.get(id).map(Vec::as_slice).unwrap_or_default()))
        // Files nothing scans are not part of the index.
        .filter(|s| *s != Status::NotSupported);
    Ok(Some(index_counts(statuses)))
}

/// Queues a fresh native scan of `artifact_id` (dedup bypassed, so the
/// scanners really run again).
pub async fn rescan(state: &SharedState, artifact_id: Uuid) -> Result<()> {
    use crate::services::scanner_service::prepared_pairs_to_map;
    let scanner = state
        .scanner_service
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("Scanner service not configured".into()))?
        .clone();
    let prepared = scanner
        .prepare_artifact_scan(artifact_id, true, true)
        .await?;
    let prepared_map = prepared_pairs_to_map(prepared);
    if state.config.scan_queue_enabled {
        let prepared = serde_json::to_value(&prepared_map)
            .map_err(|e| AppError::Internal(format!("could not encode the prepared scan: {e}")))?;
        crate::services::scan_queue::ScanQueue::new(state.db.clone())
            .enqueue_hosted_artifact(
                artifact_id,
                &prepared,
                true,
                crate::services::scan_queue::PRIORITY_HOSTED,
            )
            .await?;
        return Ok(());
    }
    tokio::spawn(async move {
        if let Err(e) = scanner
            .scan_artifact_with_prepared(artifact_id, prepared_map, true, true)
            .await
        {
            tracing::error!(%artifact_id, error = %e, "compat xray re-index scan failed");
        }
    });
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(secs: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(secs, 0).unwrap()
    }

    fn run(t: &str, s: &str, done: Option<i64>) -> Run {
        Run {
            scan_type: t.into(),
            status: s.into(),
            completed_at: done.map(at),
        }
    }

    #[test]
    fn sca_follows_the_latest_runs() {
        assert_eq!(sca(&[]), Status::Pending);
        assert_eq!(
            sca(&[run("model", "not_applicable", Some(1))]),
            Status::NotSupported
        );
        assert_eq!(
            sca(&[
                run("dependency", "pending", None),
                run("model", "not_applicable", Some(1))
            ]),
            Status::Pending
        );
        assert_eq!(
            sca(&[
                run("dependency", "running", None),
                run("filesystem", "pending", None)
            ]),
            Status::Scanning
        );
        assert_eq!(
            sca(&[
                run("dependency", "completed", Some(5)),
                run("filesystem", "pending", None)
            ]),
            Status::Scanning
        );
        // A scanner that is not installed fails everywhere; the rest counts.
        assert_eq!(
            sca(&[
                run("dependency", "completed", Some(5)),
                run("grype", "failed", Some(6))
            ]),
            Status::Done
        );
        assert_eq!(sca(&[run("grype", "failed", Some(6))]), Status::Failed);
    }

    #[test]
    fn scanned_at_is_the_last_finish_once_final() {
        let done = [
            run("dependency", "completed", Some(5)),
            run("filesystem", "completed", Some(9)),
            run("model", "not_applicable", Some(2)),
        ];
        assert_eq!(scanned_at(&done), Some(at(9)));
        let open = [
            run("dependency", "completed", Some(5)),
            run("filesystem", "running", None),
        ];
        assert_eq!(scanned_at(&open), None);
    }

    #[test]
    fn violations_wait_for_the_evaluation() {
        use Status::*;
        assert_eq!(violations(false, Done, Some(at(5)), None), NotScanned);
        assert_eq!(violations(true, NotSupported, None, None), NotScanned);
        assert_eq!(violations(true, Pending, None, None), Pending);
        assert_eq!(violations(true, Failed, None, None), Failed);
        assert_eq!(violations(true, Done, Some(at(5)), None), Pending);
        // An evaluation older than the latest scan (a re-index) is stale.
        assert_eq!(violations(true, Done, Some(at(5)), Some(at(4))), Pending);
        assert_eq!(violations(true, Done, Some(at(5)), Some(at(5))), Done);
        assert_eq!(violations(true, Done, None, Some(at(1))), Done);
    }

    #[test]
    fn overall_waits_for_violations_only_when_watched() {
        use Status::*;
        assert_eq!(overall(false, Done, NotScanned), Done);
        assert_eq!(overall(true, Done, Pending), Pending);
        assert_eq!(overall(true, Done, Done), Done);
        assert_eq!(overall(true, Scanning, Pending), Scanning);
    }

    #[test]
    fn status_doc_has_every_detail() {
        let runs = [run("dependency", "completed", Some(10))];
        let d = status_doc(false, &runs, None, at(100));
        assert_eq!(d["overall"]["status"], "DONE");
        assert_eq!(d["overall"]["time"], "1970-01-01T00:00:10Z");
        assert_eq!(d["details"]["sca"]["status"], "DONE");
        assert_eq!(d["details"]["violations"]["status"], "NOT_SCANNED");
        assert_eq!(
            d["details"]["contextual_analysis"]["status"],
            "NOT_SUPPORTED"
        );
        assert_eq!(d["details"]["exposures"]["status"], "NOT_SCANNED");
        let d = status_doc(true, &runs, None, at(100));
        assert_eq!(d["overall"]["status"], "PENDING");
        assert_eq!(d["details"]["violations"]["status"], "PENDING");
        let d = status_doc(true, &runs, Some(at(11)), at(100));
        assert_eq!(d["overall"]["status"], "DONE");
        assert_eq!(d["details"]["violations"]["time"], "1970-01-01T00:00:11Z");
        // Not scanned yet: the time is now.
        let d = status_doc(false, &[], None, at(100));
        assert_eq!(d["overall"]["status"], "PENDING");
        assert_eq!(d["overall"]["time"], "1970-01-01T00:01:40Z");
    }

    #[test]
    fn index_counts_count_final_and_running_scans() {
        use Status::*;
        assert_eq!(
            index_counts([Done, Failed, Scanning, Pending]),
            json!({"completed": 2, "potential": 4, "started": 1})
        );
        assert_eq!(
            index_counts([]),
            json!({"completed": 0, "potential": 0, "started": 0})
        );
    }

    #[test]
    fn watches_cover_named_and_all_repositories() {
        let named = json!([{"type": "repository", "name": "r1", "bin_mgr_id": "default"}]);
        assert!(covers(&named, "r1"));
        assert!(!covers(&named, "r2"));
        let cache = json!([{"type": "repository", "name": "rem-cache"}]);
        assert!(covers(&cache, "rem"));
        assert!(covers(&json!([{"type": "all-repos"}]), "any"));
        assert!(!covers(&json!([{"type": "build", "name": "r1"}]), "r1"));
        assert!(!covers(&json!({}), "r1"));
    }

    #[test]
    fn cache_keys_name_their_remote() {
        assert_eq!(stored_key("rem-cache"), Some("rem"));
        assert_eq!(stored_key("rem"), None);
        assert_eq!(stored_key("-cache"), None);
    }

    #[test]
    fn missing_texts_name_the_path() {
        assert_eq!(
            missing_text(&Missing::NotIndexed, "r", "a/b.tgz"),
            "artifact at path r/a/b.tgz is not indexed"
        );
        assert_eq!(
            missing_text(&Missing::NotFound, "r", "x"),
            "artifact at path r/x does not exist"
        );
    }
}
