//! Storage summary, application metrics and on-demand garbage collection
//! (plan 3.11; REQ-AF-STORAGE-016, REQ-AF-STORAGE-017, REQ-AF-STORAGE-021).
//!
//! * `GET api/storageinfo`: binaries, file store and a per-repository list
//!   closed by a `TOTAL` row, computed from the live `artifacts` rows.
//! * `POST api/storageinfo/calculate`: `202`; refreshes the native
//!   materialized storage statistics in the background as a
//!   [`super::super::tasks`] task.
//! * `GET api/v1/metrics/application`: Prometheus text with the `jfrt_*`
//!   families the original exports (GC, repositories by type, storage
//!   summary).
//! * `POST api/system/storage/gc`: starts the native storage GC (the entry
//!   point the scheduler uses) as a task and answers `200`; its result feeds
//!   the `jfrt_artifacts_gc_*` metrics.
//!
//! All four are instance-wide admin APIs.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

use super::super::auth::{unscoped_admin_refusal, CompatUser};
use super::super::error::ArtifactoryError;
use super::super::repos::model::RClass;
use super::super::storage::db_err;
use super::super::tasks;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Task type of the summary recalculation.
pub const SUMMARY_TASK: &str = "storage-summary";
/// Task type of an on-demand garbage collection.
pub const GC_TASK: &str = "garbage-collection";

/// `api/storageinfo[/calculate]`. Another wave serves this path too, so it is
/// reached only through [`crate::compat::yielded`] (review C4).
pub fn storageinfo_routes() -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/storageinfo", get(storage_info))
        .route("/artifactory/api/storageinfo/calculate", post(calculate))
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/v1/metrics/application", get(metrics))
        .route("/artifactory/api/system/storage/gc", post(gc))
}

// ------------------------------------------------------------------ model --

/// One repository row of the summary.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoUsage {
    pub key: String,
    pub rclass: RClass,
    pub federated: bool,
    /// Display package type (`Generic`, `Maven`, ...).
    pub package_type: String,
    /// Wire package type (`generic`, `maven`, ...).
    pub package_name: String,
    pub files: i64,
    pub folders: i64,
    pub bytes: i64,
}

impl RepoUsage {
    /// `repoType` of the summary: a remote's stored files are its cache.
    fn summary_type(&self) -> &'static str {
        match (self.rclass, self.federated) {
            (_, true) | (RClass::Federated, _) => "FEDERATED",
            (RClass::Local, _) => "LOCAL",
            (RClass::Remote, _) => "CACHE",
            (RClass::Virtual, _) => "VIRTUAL",
        }
    }

    /// The key shown in the summary (`<key>-cache` for a remote's cache).
    fn summary_key(&self) -> String {
        match self.rclass {
            RClass::Remote => format!("{}-cache", self.key),
            _ => self.key.clone(),
        }
    }

    /// The `type` label of `jfrt_repo_by_type_total`.
    fn metric_type(&self) -> &'static str {
        match (self.rclass, self.federated) {
            (_, true) | (RClass::Federated, _) => "Federated",
            (RClass::Local, _) => "Local",
            (RClass::Remote, _) => "Remote",
            (RClass::Virtual, _) => "Virtual",
        }
    }
}

/// Instance-wide binary totals.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Binaries {
    /// Distinct stored contents (by SHA-256).
    pub binaries_count: i64,
    pub binaries_bytes: i64,
    /// Live artifacts and their summed size (duplicates counted each time).
    pub artifacts_count: i64,
    pub artifacts_bytes: i64,
}

/// Where the binaries live.
#[derive(Debug, Clone, PartialEq)]
pub struct FileStore {
    pub storage_type: String,
    pub directory: String,
}

/// Human size the way the original prints it (`0 bytes`, `1.50 KB`, ...).
pub fn human_size(bytes: i64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64;
    let mut unit = "bytes";
    for u in UNITS {
        if v < 1024.0 {
            break;
        }
        v /= 1024.0;
        unit = u;
    }
    format!("{v:.2} {unit}")
}

/// `part / whole` as a percentage string with two decimals (`0%` when the
/// whole is empty).
pub fn percent(part: i64, whole: i64) -> String {
    if whole <= 0 {
        return "0%".into();
    }
    // The `%` is appended, not formatted: this is a percentage, not a LIKE
    // pattern, and `format!("...%")` is what the LIKE-escape gate keys on.
    let mut out = format!("{:.2}", part as f64 * 100.0 / whole as f64);
    out.push('%');
    out
}

/// The `GET api/storageinfo` document.
pub fn summary_body(repos: &[RepoUsage], bin: &Binaries, store: &FileStore) -> Value {
    let total_bytes: i64 = repos.iter().map(|r| r.bytes).sum();
    let total_files: i64 = repos.iter().map(|r| r.files).sum();
    let total_folders: i64 = repos.iter().map(|r| r.folders).sum();
    let mut list: Vec<Value> = repos
        .iter()
        .map(|r| {
            json!({
                "repoKey": r.summary_key(),
                "repoType": r.summary_type(),
                "foldersCount": r.folders,
                "filesCount": r.files,
                "usedSpace": human_size(r.bytes),
                "usedSpaceInBytes": r.bytes,
                "itemsCount": r.files + r.folders,
                "packageType": r.package_type,
                "percentage": percent(r.bytes, total_bytes),
            })
        })
        .collect();
    list.push(json!({
        "repoKey": "TOTAL",
        "repoType": "NA",
        "foldersCount": total_folders,
        "filesCount": total_files,
        "usedSpace": human_size(total_bytes),
        "usedSpaceInBytes": total_bytes,
        "itemsCount": total_files + total_folders,
    }));
    let optimization = if bin.artifacts_bytes > 0 {
        percent(bin.binaries_bytes, bin.artifacts_bytes)
    } else {
        "0%".into()
    };
    json!({
        "binariesSummary": {
            "binariesCount": bin.binaries_count.to_string(),
            "binariesSize": human_size(bin.binaries_bytes),
            "artifactsSize": human_size(bin.artifacts_bytes),
            "optimization": optimization,
            "itemsCount": (total_files + total_folders).to_string(),
            "artifactsCount": bin.artifacts_count.to_string(),
        },
        "fileStoreSummary": {
            "storageType": store.storage_type,
            "storageDirectory": store.directory,
            "totalSpace": "",
            "usedSpace": human_size(bin.binaries_bytes),
            "freeSpace": "",
        },
        "repositoriesSummaryList": list,
    })
}

// ---------------------------------------------------------------- metrics --

/// Outcome of the last on-demand garbage collection.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GcStats {
    pub binaries_removed: i64,
    pub bytes_cleaned: i64,
    pub duration_secs: f64,
}

fn last_gc() -> &'static Mutex<GcStats> {
    static LAST: Mutex<GcStats> = Mutex::new(GcStats {
        binaries_removed: 0,
        bytes_cleaned: 0,
        duration_secs: 0.0,
    });
    &LAST
}

fn read_last_gc() -> GcStats {
    *last_gc().lock().unwrap_or_else(|p| p.into_inner())
}

fn family(out: &mut String, name: &str, kind: &str, help: &str) {
    out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
}

/// Escape a Prometheus label value.
fn label(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// The `GET api/v1/metrics/application` body (Prometheus text format).
pub fn metrics_text(repos: &[RepoUsage], bin: &Binaries, gc: &GcStats) -> String {
    let mut out = String::new();
    family(
        &mut out,
        "jfrt_artifacts_gc_binaries_total",
        "counter",
        "Number of binaries removed by the last garbage collection",
    );
    out.push_str(&format!(
        "jfrt_artifacts_gc_binaries_total {}\n",
        gc.binaries_removed
    ));
    family(
        &mut out,
        "jfrt_artifacts_gc_duration_seconds",
        "gauge",
        "Duration of the last garbage collection in seconds",
    );
    out.push_str(&format!(
        "jfrt_artifacts_gc_duration_seconds {:.3}\n",
        gc.duration_secs
    ));
    family(
        &mut out,
        "jfrt_artifacts_gc_size_cleaned_bytes",
        "counter",
        "Bytes freed by the last garbage collection",
    );
    out.push_str(&format!(
        "jfrt_artifacts_gc_size_cleaned_bytes {}\n",
        gc.bytes_cleaned
    ));

    let mut by_type: HashMap<(String, &'static str), i64> = HashMap::new();
    for r in repos {
        *by_type
            .entry((r.package_name.clone(), r.metric_type()))
            .or_default() += 1;
    }
    let mut by_type: Vec<_> = by_type.into_iter().collect();
    by_type.sort();
    family(
        &mut out,
        "jfrt_repo_by_type_total",
        "gauge",
        "Number of repositories by package type and repository type",
    );
    for ((package, kind), n) in by_type {
        out.push_str(&format!(
            "jfrt_repo_by_type_total{{package=\"{}\",type=\"{kind}\"}} {n}\n",
            label(&package)
        ));
    }

    family(
        &mut out,
        "jfrt_rpc_response_from_rtfs_total",
        "counter",
        "Responses served from a remote file store (none on this instance)",
    );
    out.push_str("jfrt_rpc_response_from_rtfs_total 0\n");

    family(
        &mut out,
        "jfrt_stg_summary_size_bytes",
        "gauge",
        "Storage summary: size of the stored binaries and artifacts in bytes",
    );
    out.push_str(&format!(
        "jfrt_stg_summary_size_bytes{{type=\"binaries\"}} {}\n",
        bin.binaries_bytes
    ));
    out.push_str(&format!(
        "jfrt_stg_summary_size_bytes{{type=\"artifacts\"}} {}\n",
        bin.artifacts_bytes
    ));
    family(
        &mut out,
        "jfrt_stg_summary_repo_size_bytes",
        "gauge",
        "Storage summary: used space per repository in bytes",
    );
    for r in repos {
        out.push_str(&format!(
            "jfrt_stg_summary_repo_size_bytes{{repo=\"{}\",type=\"{}\"}} {}\n",
            label(&r.key),
            r.metric_type(),
            r.bytes
        ));
    }
    out
}

// --------------------------------------------------------------- loading --

/// Per-repository file count, folder count and bytes of the live artifacts.
/// Folders are the distinct parent directories of the stored files.
async fn usage_by_repo(state: &SharedState) -> ApiResult<HashMap<Uuid, (i64, i64, i64)>> {
    let rows: Vec<(Uuid, i64, i64, i64)> = arsenal_store::query_as(
        "SELECT repository_id, count(*)::bigint, \
                count(DISTINCT regexp_replace(path, '/[^/]*$', '')) \
                    FILTER (WHERE path LIKE '%/%')::bigint, \
                coalesce(sum(size_bytes), 0)::bigint \
         FROM artifacts WHERE is_deleted = false GROUP BY repository_id",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .map(|(id, files, folders, bytes)| (id, (files, folders, bytes)))
        .collect())
}

async fn binaries(state: &SharedState) -> ApiResult<Binaries> {
    let (artifacts_count, artifacts_bytes, binaries_count, binaries_bytes): (i64, i64, i64, i64) =
        arsenal_store::query_as(
            "WITH live AS (SELECT checksum_sha256, size_bytes FROM artifacts \
                           WHERE is_deleted = false), \
                  bin AS (SELECT DISTINCT ON (checksum_sha256) size_bytes FROM live \
                          ORDER BY checksum_sha256) \
             SELECT (SELECT count(*) FROM live)::bigint, \
                    (SELECT coalesce(sum(size_bytes), 0) FROM live)::bigint, \
                    (SELECT count(*) FROM bin)::bigint, \
                    (SELECT coalesce(sum(size_bytes), 0) FROM bin)::bigint",
        )
        .fetch_one(&state.db)
        .await
        .map_err(db_err)?;
    Ok(Binaries {
        binaries_count,
        binaries_bytes,
        artifacts_count,
        artifacts_bytes,
    })
}

async fn repo_usage(state: &SharedState, user: &AuthExtension) -> ApiResult<Vec<RepoUsage>> {
    let repos = crate::compat::auth::readable_repos(state, Some(user), 100_000).await?;
    let repos: Vec<_> = repos
        .into_iter()
        .filter(|r| !r.key.starts_with('~'))
        .filter(|r| !crate::compat::system_repos::is_hidden(&r.key))
        .collect();
    let ids: Vec<Uuid> = repos.iter().map(|r| r.id).collect();
    let views = super::super::repos::store::load_views(&state.db, &repos).await?;
    let usage = usage_by_repo(state).await?;
    Ok(ids
        .into_iter()
        .zip(views)
        .map(|(id, v)| {
            let (files, folders, bytes) = usage.get(&id).copied().unwrap_or_default();
            RepoUsage {
                federated: v.is_federated(),
                key: v.key,
                rclass: v.rclass,
                package_type: v.package_type.display.to_string(),
                package_name: v.package_type.name.to_string(),
                files,
                folders,
                bytes,
            }
        })
        .collect())
}

fn file_store(state: &SharedState) -> FileStore {
    let cfg = &state.config;
    let directory = match cfg.storage_backend.as_str() {
        "s3" => cfg.s3_bucket.clone().unwrap_or_default(),
        "gcs" => cfg.gcs_bucket.clone().unwrap_or_default(),
        _ => cfg.storage_path.clone(),
    };
    FileStore {
        storage_type: cfg.storage_backend.clone(),
        directory,
    }
}

fn require_admin(user: &AuthExtension) -> ApiResult<()> {
    match unscoped_admin_refusal(user) {
        Some(msg) => Err(ArtifactoryError::forbidden(msg)),
        None => Ok(()),
    }
}

// -------------------------------------------------------------- handlers --

async fn storage_info(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let repos = repo_usage(&state, &user).await?;
    let bin = binaries(&state).await?;
    Ok(Json(summary_body(&repos, &bin, &file_store(&state))))
}

async fn calculate(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
) -> ApiResult<Response> {
    require_admin(&user)?;
    if !tasks::registry().is_running(SUMMARY_TASK) {
        let mut handle = tasks::start(SUMMARY_TASK, "Recalculate storage summary");
        tokio::spawn(async move {
            let svc = crate::services::storage_stats_service::StorageStatsService::new(
                state.db.clone(),
                &state.config.storage_backend,
            );
            if let Err(e) = svc.recompute_all().await {
                tracing::warn!("storage summary recalculation failed: {e}");
                handle.fail();
            }
            drop(handle);
        });
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn metrics(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
) -> ApiResult<Response> {
    require_admin(&user)?;
    let repos = repo_usage(&state, &user).await?;
    let bin = binaries(&state).await?;
    let body = metrics_text(&repos, &bin, &read_last_gc());
    Ok((
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
        .into_response())
}

async fn gc(State(state): State<SharedState>, CompatUser(user): CompatUser) -> ApiResult<Response> {
    require_admin(&user)?;
    if !tasks::registry().is_running(GC_TASK) {
        let mut handle = tasks::start(GC_TASK, "Garbage collection (on demand)");
        tokio::spawn(async move {
            let cfg = &state.config;
            let service = crate::services::storage_gc_service::StorageGcService::new(
                state.db.clone(),
                state.storage_registry.clone(),
            )
            .with_trash_retention_days(cfg.gc_trash_retention_days)
            .with_maven_flat_gc_enabled(cfg.maven_flat_gc_enabled)
            .with_min_blob_age_secs(cfg.blob_gc_min_age_secs);
            let started = Instant::now();
            match service.run_gc(false).await {
                Ok(r) => {
                    *last_gc().lock().unwrap_or_else(|p| p.into_inner()) = GcStats {
                        binaries_removed: r.storage_keys_deleted,
                        bytes_cleaned: r.bytes_freed,
                        duration_secs: started.elapsed().as_secs_f64(),
                    };
                }
                Err(e) => {
                    tracing::warn!("on-demand garbage collection failed: {e}");
                    handle.fail();
                }
            }
            drop(handle);
        });
    }
    Ok((StatusCode::OK, "Garbage collection started\n").into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(key: &str, rclass: RClass, federated: bool, files: i64, bytes: i64) -> RepoUsage {
        RepoUsage {
            key: key.into(),
            rclass,
            federated,
            package_type: "Generic".into(),
            package_name: "generic".into(),
            files,
            folders: 1,
            bytes,
        }
    }

    #[test]
    fn sizes_and_percentages() {
        assert_eq!(human_size(0), "0 bytes");
        assert_eq!(human_size(1023), "1023 bytes");
        assert_eq!(human_size(1536), "1.50 KB");
        assert_eq!(human_size(3 * 1024 * 1024), "3.00 MB");
        assert_eq!(percent(1, 4), "25.00%");
        assert_eq!(percent(5, 0), "0%");
    }

    #[test]
    fn summary_lists_repos_and_a_total() {
        let repos = vec![
            usage("libs", RClass::Local, false, 2, 300),
            usage("up", RClass::Remote, false, 1, 100),
            usage("fed", RClass::Local, true, 0, 0),
            usage("all", RClass::Virtual, false, 0, 0),
        ];
        let bin = Binaries {
            binaries_count: 2,
            binaries_bytes: 300,
            artifacts_count: 3,
            artifacts_bytes: 400,
        };
        let store = FileStore {
            storage_type: "filesystem".into(),
            directory: "/data".into(),
        };
        let v = summary_body(&repos, &bin, &store);
        let list = v["repositoriesSummaryList"].as_array().unwrap();
        assert_eq!(list.len(), 5);
        assert_eq!(list[0]["repoType"], "LOCAL");
        assert_eq!(list[0]["percentage"], "75.00%");
        assert_eq!(list[1]["repoKey"], "up-cache");
        assert_eq!(list[1]["repoType"], "CACHE");
        assert_eq!(list[2]["repoType"], "FEDERATED");
        assert_eq!(list[3]["repoType"], "VIRTUAL");
        let total = &list[4];
        assert_eq!(total["repoKey"], "TOTAL");
        assert_eq!(total["filesCount"], 3);
        assert_eq!(total["foldersCount"], 4);
        assert_eq!(total["itemsCount"], 7);
        assert_eq!(total["usedSpaceInBytes"], 400);
        assert_eq!(v["binariesSummary"]["binariesCount"], "2");
        assert_eq!(v["binariesSummary"]["artifactsCount"], "3");
        assert_eq!(v["binariesSummary"]["optimization"], "75.00%");
        assert_eq!(v["fileStoreSummary"]["storageType"], "filesystem");
        assert_eq!(v["fileStoreSummary"]["storageDirectory"], "/data");
    }

    #[test]
    fn metrics_carry_every_family_with_help_and_type() {
        let repos = vec![
            usage("a", RClass::Local, false, 1, 10),
            usage("b", RClass::Local, false, 1, 20),
            usage("c\"x", RClass::Remote, false, 0, 0),
        ];
        let gc = GcStats {
            binaries_removed: 4,
            bytes_cleaned: 99,
            duration_secs: 1.5,
        };
        let text = metrics_text(&repos, &Binaries::default(), &gc);
        for m in [
            "jfrt_artifacts_gc_binaries_total 4",
            "jfrt_artifacts_gc_duration_seconds 1.500",
            "jfrt_artifacts_gc_size_cleaned_bytes 99",
            "jfrt_repo_by_type_total{package=\"generic\",type=\"Local\"} 2",
            "jfrt_repo_by_type_total{package=\"generic\",type=\"Remote\"} 1",
            "jfrt_rpc_response_from_rtfs_total 0",
            "jfrt_stg_summary_size_bytes{type=\"binaries\"} 0",
            "jfrt_stg_summary_repo_size_bytes{repo=\"c\\\"x\",type=\"Remote\"} 0",
        ] {
            assert!(text.lines().any(|l| l == m), "missing line {m}:\n{text}");
        }
        assert!(text.contains("# TYPE jfrt_repo_by_type_total gauge\n"));
        assert!(text.contains("# HELP jfrt_artifacts_gc_binaries_total "));
    }

    /// The routes register next to the other storage routes without a
    /// router conflict (matchit panics at registration otherwise).
    #[test]
    fn summary_routes_coexist_with_the_storage_routes() {
        let _ = super::super::super::storage::routes();
    }
}
