//! UI reads of one bundle version and one bundle name under `$RB/internal/`
//! (task 6.1, REQ-LIFECYCLE-045): `details`, `version_details`, `content`,
//! `content_filters/{package_types,sources}`, `graph`, `packages`,
//! `package_versions`, `build/keys` and `dependencies` per version;
//! `versions`, `records_by_env` and `permissions` per name; and the
//! read-only `retention/records/<n>` candidate list with its filters and
//! paging (task 6.3, REQ-LIFECYCLE-054).
//!
//! The bodies are built by pure functions from [`VersionRow`], [`UiFile`]
//! and the promotion records; the handlers only load them.

use std::collections::BTreeMap;

use arsenal_store::{driver::Record, FromRow, Row, StorePool};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::create::{bundle_file_path, iso};
use super::model::decode_segment;
use super::query::{self, VersionRow};
use super::read::{order_versions, version_entry, ReadQuery, DEFAULT_PROJECT, LATEST};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::{lifecycles, promotion};
use crate::error::AppError;

/// The label of the versions no promotion placed in a stage.
pub const UNASSIGNED: &str = "Unassigned";
/// Default page size of `internal/versions/<n>`.
pub const VERSIONS_DEFAULT_LIMIT: usize = 25;

type Answer = Result<Value, ArtifactoryError>;

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// The UI routes under one prefix.
pub fn routes(prefix: &str) -> Router<SharedState> {
    let i = format!("{prefix}/internal");
    Router::new()
        .route(&format!("{i}/details/{{name}}/{{version}}"), get(details))
        .route(
            &format!("{i}/version_details/{{name}}/{{version}}"),
            get(version_details),
        )
        .route(&format!("{i}/content/{{name}}/{{version}}"), get(content))
        .route(
            &format!("{i}/content_filters/package_types/{{name}}/{{version}}"),
            get(package_types),
        )
        .route(
            &format!("{i}/content_filters/sources/{{name}}/{{version}}"),
            get(sources),
        )
        .route(&format!("{i}/graph/{{name}}/{{version}}"), get(graph))
        .route(&format!("{i}/packages/{{name}}/{{version}}"), get(packages))
        .route(
            &format!("{i}/package_versions/{{name}}/{{version}}"),
            get(package_versions),
        )
        .route(
            &format!("{i}/build/keys/{{name}}/{{version}}"),
            get(build_keys),
        )
        .route(
            &format!("{prefix}/dependencies/{{name}}/{{version}}"),
            get(dependencies),
        )
        .route(&format!("{i}/versions/{{name}}"), get(versions))
        .route(&format!("{i}/records_by_env/{{name}}"), get(records_by_env))
        .route(&format!("{i}/permissions/{{name}}"), get(permissions))
        .route(
            &format!("{prefix}/retention/records/{{name}}"),
            post(retention_records),
        )
}

// ---------------------------------------------------------------------------
// Model

/// One file of a version with what the UI reads show of it.
#[derive(Debug, Clone, PartialEq)]
pub struct UiFile {
    pub source_repository_key: String,
    pub source_path: String,
    pub sha256: String,
    pub size: i64,
    pub package_type: String,
    pub package_name: Option<String>,
    pub package_version: Option<String>,
    pub build_refs: Value,
    pub has_evidence: bool,
}

impl FromRow<'_, Record> for UiFile {
    fn from_row(row: &Record) -> arsenal_store::Result<Self> {
        Ok(Self {
            source_repository_key: row.try_get("source_repository_key")?,
            source_path: row.try_get("source_path")?,
            sha256: row.try_get("sha256")?,
            size: row.try_get("size_bytes")?,
            package_type: row.try_get("package_type")?,
            package_name: row.try_get("package_name")?,
            package_version: row.try_get("package_version")?,
            build_refs: row.try_get("build_refs")?,
            has_evidence: row.try_get("has_evidence")?,
        })
    }
}

/// The signing facts of a version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signing {
    pub key_name: Option<String>,
    pub sha256: Option<String>,
}

/// One version with everything the per-version reads need.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub row: VersionRow,
    pub files: Vec<UiFile>,
    pub signing: Signing,
    pub promotions: Vec<promotion::RecordRow>,
}

fn project_key(row: &VersionRow) -> &str {
    row.project_key
        .as_deref()
        .filter(|p| !p.is_empty())
        .unwrap_or(DEFAULT_PROJECT)
}

fn total_size(files: &[UiFile]) -> i64 {
    files.iter().map(|f| f.size).sum()
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `<bundle repo>/<n>/<v>/artifacts/<type>/<path>` of one file.
pub fn download_path(row: &VersionRow, f: &UiFile) -> String {
    format!(
        "{}/{}",
        row.repository_key,
        bundle_file_path(&row.name, &row.version, &f.package_type, &f.source_path)
    )
}

/// The distinct values of `key` over `files`, in first-seen order.
fn distinct<'a>(files: &'a [UiFile], key: impl Fn(&'a UiFile) -> &'a str) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for f in files {
        let v = key(f);
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// The newest change of a version: its newest promotion, else its creation.
fn last_update_millis(l: &Loaded) -> i64 {
    l.promotions
        .iter()
        .map(|p| p.created_millis)
        .max()
        .unwrap_or(l.row.created_millis)
        .max(l.row.created_millis)
}

// ---------------------------------------------------------------------------
// Pure bodies (per version)

/// `internal/details/<n>/<v>`.
pub fn details_body(l: &Loaded) -> Value {
    let r = &l.row;
    json!({
        "release_bundle_name": r.name,
        "release_bundle_version": r.version,
        "repository_key": r.repository_key,
        "project_key": project_key(r),
        "status": r.status,
        "release_status": r.release_status,
        "current_stage": r.current_stage,
        "draft": r.draft,
        "tag": r.tag,
        "artifacts_count": l.files.len(),
        "releasables_count": l.files.len(),
        "total_size": total_size(&l.files),
        "signing_key_name": l.signing.key_name,
        "release_bundle_sha256": l.signing.sha256,
        "created_by": r.created_by,
        "created": iso(r.created_millis),
        "created_millis": r.created_millis,
    })
}

/// `internal/version_details/<n>/<v>`.
pub fn version_details_body(l: &Loaded) -> Value {
    let r = &l.row;
    json!({
        "release_bundle_name": r.name,
        "release_bundle_version": r.version,
        "status": r.status,
        "release_status": r.release_status,
        "draft": r.draft,
        "created": iso(r.created_millis),
        "created_by": r.created_by,
        "last_update": iso(last_update_millis(l)),
        "total_bytes": total_size(&l.files),
        "artifacts_count": l.files.len(),
    })
}

/// `internal/content/<n>/<v>`.
pub fn content_body(l: &Loaded) -> Value {
    let list: Vec<Value> = l
        .files
        .iter()
        .map(|f| {
            json!({
                "name": f.package_name.clone().unwrap_or_else(|| file_name(&f.source_path).to_string()),
                "version": f.package_version,
                "package_type": f.package_type,
                "download_path": download_path(&l.row, f),
                "sha256": f.sha256,
                "size": f.size,
                "has_evidence": f.has_evidence,
                "source": {
                    "repository_key": f.source_repository_key,
                    "path": f.source_path,
                },
            })
        })
        .collect();
    json!({ "releasables": list, "total": l.files.len() })
}

/// `internal/content_filters/package_types/<n>/<v>`.
pub fn package_types_body(files: &[UiFile]) -> Value {
    json!({ "package_types": distinct(files, |f| f.package_type.as_str()) })
}

/// `internal/content_filters/sources/<n>/<v>`.
pub fn sources_body(files: &[UiFile]) -> Value {
    json!({ "sources": distinct(files, |f| f.source_repository_key.as_str()) })
}

/// `internal/graph/<n>/<v>`: the version as root, one node per source
/// repository and the version's evidence.
pub fn graph_body(l: &Loaded, evidence: &[Value]) -> Value {
    let nodes: Vec<Value> = distinct(&l.files, |f| f.source_repository_key.as_str())
        .into_iter()
        .map(|repo| {
            let types = distinct(&l.files, |f| f.package_type.as_str())
                .into_iter()
                .filter(|t| {
                    l.files
                        .iter()
                        .any(|f| f.source_repository_key == repo && f.package_type == *t)
                })
                .collect::<Vec<_>>();
            json!({
                "type": "repository",
                "repository": repo,
                "package_types": types,
                "artifacts_count": l.files.iter().filter(|f| f.source_repository_key == repo).count(),
            })
        })
        .collect();
    json!({
        "root": {
            "type": "releasebundles",
            "name": l.row.name,
            "version": l.row.version,
            "repository_key": l.row.repository_key,
            "nodes": nodes,
            "evidence": evidence,
        },
    })
}

fn count_by_type<'a>(files: impl Iterator<Item = &'a UiFile>) -> Vec<Value> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for f in files {
        *counts.entry(f.package_type.as_str()).or_default() += 1;
    }
    counts
        .into_iter()
        .map(|(t, n)| json!({ "package_type": t, "count": n }))
        .collect()
}

/// `internal/packages/<n>/<v>`: package files (those with a package name)
/// and all files, counted per package type.
pub fn packages_body(files: &[UiFile]) -> Value {
    json!({
        "package_groups": count_by_type(files.iter().filter(|f| f.package_name.is_some())),
        "artifact_groups": count_by_type(files.iter()),
    })
}

/// `internal/package_versions/<n>/<v>?package_type=`.
pub fn package_versions_body(l: &Loaded, package_type: Option<&str>) -> Answer {
    let t = package_type
        .filter(|t| !t.is_empty())
        .ok_or_else(|| ArtifactoryError::bad_request("package_type is required"))?;
    let items: Vec<Value> = l
        .files
        .iter()
        .filter(|f| f.package_type == t)
        .map(|f| {
            json!({
                "name": f.package_name.clone().unwrap_or_else(|| file_name(&f.source_path).to_string()),
                "version": f.package_version,
                "path": download_path(&l.row, f),
            })
        })
        .collect();
    Ok(json!({ "package_items": items, "total": items.len() }))
}

/// The builds the version's files came from, once each, as
/// `{repo_key,name,number,started,timestamp}`.
pub fn build_keys_body(l: &Loaded) -> Value {
    let mut out: Vec<Value> = Vec::new();
    for f in &l.files {
        for b in f.build_refs.as_array().into_iter().flatten() {
            let key = json!({
                "repo_key": b.get("repo_key").cloned().unwrap_or_else(|| json!("artifactory-build-info")),
                "name": b["name"],
                "number": b["number"],
                "started": b["started"],
                "timestamp": b["timestamp"],
            });
            if !out.contains(&key) {
                out.push(key);
            }
        }
    }
    Value::Array(out)
}

/// `dependencies/<n>/<v>`.
pub fn dependencies_body(l: &Loaded) -> Value {
    json!({
        "release_bundle_name": l.row.name,
        "release_bundle_version": l.row.version,
        "release_bundle_sha256": l.signing.sha256,
        "build_dependencies": build_keys_body(l),
    })
}

/// One evidence row of a version as `graph` lists it.
pub fn evidence_entry(e: &crate::compat::lifecycle::evidence::model::EvidenceRow) -> Value {
    json!({
        "id": e.id,
        "name": e.name,
        "predicate_type": e.predicate_type,
        "predicate_slug": crate::compat::lifecycle::evidence::model::predicate_slug(&e.predicate_type),
        "path": format!("{}/{}", e.subject_repository_key, e.subject_path),
        "created_by": e.created_by,
        "created_at": e.created_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    })
}

// ---------------------------------------------------------------------------
// Pure bodies (per name)

/// One entry of `internal/versions/<n>`.
pub fn versions_entry(row: &VersionRow, promotions: &[promotion::RecordRow]) -> Value {
    let mut v = version_entry(row);
    let mut stages: Vec<&str> = Vec::new();
    for p in promotions.iter().rev() {
        if !stages.contains(&p.environment.as_str()) {
            stages.push(&p.environment);
        }
    }
    let latest = promotions.first().map_or_else(
        || {
            json!({
                "type": "CREATE",
                "status": row.status,
                "created_by": row.created_by,
                "created_millis": row.created_millis,
            })
        },
        |p| {
            json!({
                "type": "PROMOTION",
                "status": p.status,
                "environment": p.environment,
                "created_by": p.created_by,
                "created_millis": p.created_millis,
            })
        },
    );
    v["release_bundle_status"] = json!(row.status);
    v["stages"] = json!(stages);
    v["environments"] = json!(stages);
    v["distribution_targets"] = json!([]);
    v["latest_event"] = latest;
    v
}

/// `internal/versions/<n>`: a page of [`versions_entry`].
pub fn versions_body(entries: Vec<Value>, q: &ReadQuery) -> Value {
    let limit = q.limit_or(VERSIONS_DEFAULT_LIMIT);
    let total = entries.len();
    let list: Vec<Value> = entries.into_iter().skip(q.offset).take(limit).collect();
    json!({ "release_bundles": list, "total": total, "limit": limit, "offset": q.offset })
}

/// `internal/records_by_env/<n>`: `Unassigned` first, then each lifecycle
/// stage in order; a version sits under its current stage. A stage outside
/// the lifecycle (since removed from it) is appended after.
pub fn records_by_env_body(rows: &[VersionRow], stages: &[String]) -> Value {
    let mut labels: Vec<String> = std::iter::once(UNASSIGNED.to_string())
        .chain(stages.iter().cloned())
        .collect();
    for r in rows {
        if let Some(s) = r.current_stage.as_deref().filter(|s| !s.is_empty()) {
            if !labels.iter().any(|l| l == s) {
                labels.push(s.to_string());
            }
        }
    }
    let envs: Vec<Value> = labels
        .iter()
        .map(|label| {
            let versions: Vec<Value> = rows
                .iter()
                .filter(|r| {
                    let stage = r.current_stage.as_deref().filter(|s| !s.is_empty());
                    stage.unwrap_or(UNASSIGNED) == label
                })
                .map(version_entry)
                .collect();
            json!({ "label": label, "total": versions.len(), "versions": versions })
        })
        .collect();
    json!({ "environments": envs })
}

/// `internal/permissions/<n>`: what the caller may do with the bundle, as
/// the handlers of those actions decide it: `write` on the bundle
/// repository creates, promotes and annotates, `delete` deletes;
/// distribution is an admin act.
pub fn permissions_body(user: &AuthExtension, may_write: bool, may_delete: bool) -> Value {
    json!({
        "create": may_write,
        "promote": may_write,
        "distribute": user.is_admin,
        "delete": may_delete,
        "annotate": may_write,
    })
}

/// The version statuses `promotion_statuses[]` may name.
const RETENTION_STATUSES: [&str; 6] = [
    "STARTED",
    "PROCESSING",
    "COMPLETED",
    "FAILED",
    "DELETING",
    "DRAFT",
];

/// The body of `retention/records/<n>`.
#[derive(Debug, Default, PartialEq)]
pub struct RetentionFilter {
    /// Versions created strictly before this instant (millis).
    pub created_before: i64,
    /// Version statuses to keep (upper case); empty keeps every status.
    pub statuses: Vec<String>,
    /// Versions promoted (successfully) into any of these stages are left out.
    pub exclude_envs: Vec<String>,
}

fn string_list(v: &Value, key: &str) -> Result<Vec<String>, ArtifactoryError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|i| {
                i.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| ArtifactoryError::bad_request(format!("Invalid {key} value")))
            })
            .collect(),
        Some(_) => Err(ArtifactoryError::bad_request(format!(
            "{key} must be a list"
        ))),
    }
}

/// Parses the body of `retention/records/<n>`: `created_before` (millis) is
/// required under its snake_case name, `promotion_statuses[]` must name known
/// statuses, `exclude_promoted_environments[]` is free.
pub fn parse_retention(body: &[u8]) -> Result<RetentionFilter, ArtifactoryError> {
    let v: Value = serde_json::from_slice(if body.is_empty() { b"{}" } else { body })
        .map_err(|_| ArtifactoryError::bad_request("Failed to parse the sent JSON"))?;
    let created_before = v
        .get("created_before")
        .and_then(Value::as_i64)
        .ok_or_else(|| ArtifactoryError::bad_request("{created_before} cannot be null"))?;
    let statuses = string_list(&v, "promotion_statuses")?
        .into_iter()
        .map(|s| {
            let up = s.to_ascii_uppercase();
            if RETENTION_STATUSES.contains(&up.as_str()) {
                Ok(up)
            } else {
                Err(ArtifactoryError::bad_request(format!(
                    "Invalid promotion status: {s}"
                )))
            }
        })
        .collect::<Result<_, _>>()?;
    Ok(RetentionFilter {
        created_before,
        statuses,
        exclude_envs: string_list(&v, "exclude_promoted_environments")?,
    })
}

/// Checks the query of `retention/records/<n>` and answers the page size:
/// `limit` defaults to 10 and must be positive, `order_by` is only `created`.
pub fn retention_limit(q: &ReadQuery) -> Result<usize, ArtifactoryError> {
    if let Some(o) = q.order_by.as_deref().filter(|o| *o != "created") {
        return Err(ArtifactoryError::bad_request(format!(
            "Invalid order_by value: {o}, only created is supported"
        )));
    }
    match q.limit {
        Some(0) => Err(ArtifactoryError::bad_request(
            "limit must be a positive number",
        )),
        l => Ok(l.unwrap_or(10)),
    }
}

/// Whether version `r` (with promotion records `p`) is a retention candidate.
fn retention_match(f: &RetentionFilter, r: &VersionRow, p: &[promotion::RecordRow]) -> bool {
    r.created_millis < f.created_before
        && (f.statuses.is_empty() || f.statuses.iter().any(|s| s.eq_ignore_ascii_case(&r.status)))
        && !p.iter().any(|p| {
            p.status.eq_ignore_ascii_case("COMPLETED")
                && f.exclude_envs.iter().any(|e| e == &p.environment)
        })
}

/// `retention/records/<n>`: the versions matching `f` (listed, never
/// deleted), by creation time (newest first unless `order_asc`).
pub fn retention_body(
    name: &str,
    rows: &[VersionRow],
    promotions: &[Vec<promotion::RecordRow>],
    f: &RetentionFilter,
    q: &ReadQuery,
    limit: usize,
) -> Value {
    let mut hits: Vec<_> = rows
        .iter()
        .zip(promotions)
        .filter(|(r, p)| retention_match(f, r, p))
        .collect();
    hits.sort_by(|(a, _), (b, _)| {
        let o = a
            .created_millis
            .cmp(&b.created_millis)
            .then_with(|| a.version.cmp(&b.version));
        if q.order_asc {
            o
        } else {
            o.reverse()
        }
    });
    let total = hits.len();
    let page: Vec<Value> = hits
        .into_iter()
        .skip(q.offset)
        .take(limit)
        .map(|(r, p)| {
            json!({
                "release_bundle_version": r.version,
                "status": r.status,
                "service_id": "lifecycle",
                "created_by": r.created_by,
                "created_millis": r.created_millis,
                "promotions": p.iter().map(|p| json!({
                    "environment": p.environment,
                    "status": p.status,
                    "created_millis": p.created_millis,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "release_bundle_name": name,
        "release_bundles": page,
        "total": total,
        "limit": limit,
        "offset": q.offset,
    })
}

// ---------------------------------------------------------------------------
// Loading

/// The files of version `bundle_id` with whether evidence is attached to
/// the source file or to its bundle copy.
pub async fn ui_files(db: &StorePool, row: &VersionRow) -> Result<Vec<UiFile>, AppError> {
    let prefix = format!("{}/{}/artifacts/", row.name, row.version);
    arsenal_store::query_as(
        "SELECT a.source_repository_key, a.source_path, a.sha256, a.size_bytes, a.package_type, \
         a.package_name, a.package_version, a.build_refs, \
         EXISTS (SELECT 1 FROM compat_lc_evidence e \
                 WHERE (e.subject_repository_key = a.source_repository_key \
                        AND e.subject_path = a.source_path) \
                    OR (e.subject_repository_key = $2 \
                        AND e.subject_path = $3 || a.package_type || '/' || a.source_path)) \
           AS has_evidence \
         FROM compat_lc_bundle_artifacts a WHERE a.bundle_id = $1 \
         ORDER BY a.position, a.source_repository_key, a.source_path",
    )
    .bind(row.id)
    .bind(&row.repository_key)
    .bind(prefix)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

async fn signing(db: &StorePool, bundle_id: Uuid) -> Result<Signing, AppError> {
    let (key_name, sha256): (Option<String>, Option<String>) = arsenal_store::query_as(
        "SELECT signing_key_name, release_bundle_sha256 FROM compat_lc_bundles WHERE id = $1",
    )
    .bind(bundle_id)
    .fetch_one(db)
    .await
    .map_err(db_err)?;
    Ok(Signing { key_name, sha256 })
}

fn not_found(repo_key: &str, name: &str, version: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!(
        "Release bundle {name}/{version} not found in {repo_key}"
    ))
}

async fn load(
    state: &SharedState,
    name: &str,
    version: &str,
    uri: &Uri,
) -> Result<(Loaded, ReadQuery), ArtifactoryError> {
    let q = ReadQuery::parse(uri.query());
    let (repo_key, version) = (q.repo_key(), decode_segment(version));
    let row = if version == LATEST {
        query::versions(&state.db, &repo_key, name)
            .await?
            .into_iter()
            .next()
    } else {
        query::version(&state.db, &repo_key, name, &version).await?
    }
    .ok_or_else(|| not_found(&repo_key, name, &version))?;
    let files = ui_files(&state.db, &row).await?;
    let signing = signing(&state.db, row.id).await?;
    let promotions = promotion::records(&state.db, row.id).await?;
    Ok((
        Loaded {
            row,
            files,
            signing,
            promotions,
        },
        q,
    ))
}

fn respond(answer: Answer) -> Response {
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// One per-version read: load the version, build the body.
async fn per_version(
    state: &SharedState,
    (name, version): (String, String),
    uri: &Uri,
    body: impl FnOnce(&Loaded, &ReadQuery) -> Answer,
) -> Response {
    respond(match load(state, &name, &version, uri).await {
        Ok((l, q)) => body(&l, &q),
        Err(e) => Err(e),
    })
}

// ---------------------------------------------------------------------------
// Handlers

type NameVersion = Path<(String, String)>;

async fn details(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    per_version(&s, p, &uri, |l, _| Ok(details_body(l))).await
}

async fn version_details(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    per_version(&s, p, &uri, |l, _| Ok(version_details_body(l))).await
}

async fn content(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    per_version(&s, p, &uri, |l, _| Ok(content_body(l))).await
}

async fn package_types(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    per_version(&s, p, &uri, |l, _| Ok(package_types_body(&l.files))).await
}

async fn sources(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    per_version(&s, p, &uri, |l, _| Ok(sources_body(&l.files))).await
}

async fn packages(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    per_version(&s, p, &uri, |l, _| Ok(packages_body(&l.files))).await
}

async fn package_versions(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    let t = url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == "package_type")
        .map(|(_, v)| v.into_owned());
    per_version(&s, p, &uri, |l, _| package_versions_body(l, t.as_deref())).await
}

async fn build_keys(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    per_version(&s, p, &uri, |l, _| Ok(build_keys_body(l))).await
}

async fn dependencies(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(p): NameVersion,
    uri: Uri,
) -> Response {
    per_version(&s, p, &uri, |l, _| Ok(dependencies_body(l))).await
}

async fn graph(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path((name, version)): NameVersion,
    uri: Uri,
) -> Response {
    let answer = async {
        let (l, _) = load(&s, &name, &version, &uri).await?;
        let evidence: Vec<Value> = bundle_evidence(&s.db, l.row.id)
            .await?
            .iter()
            .map(evidence_entry)
            .collect();
        Ok(graph_body(&l, &evidence))
    };
    respond(answer.await)
}

/// The evidence rows of version `bundle_id`, oldest first.
async fn bundle_evidence(
    db: &StorePool,
    bundle_id: Uuid,
) -> Result<Vec<crate::compat::lifecycle::evidence::model::EvidenceRow>, AppError> {
    arsenal_store::query_as(
        "SELECT e.id, e.subject_repository_key, e.subject_path, e.subject_sha256, \
         e.name, e.predicate_type, e.selector, e.created_by, e.created_at, \
         b.name AS bundle_name, b.version AS bundle_version \
         FROM compat_lc_evidence e JOIN compat_lc_bundles b ON b.id = e.bundle_id \
         WHERE e.bundle_id = $1 AND b.deleted_at IS NULL ORDER BY e.created_at, e.id",
    )
    .bind(bundle_id)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The live versions of `name` with their promotion records, newest first.
async fn with_promotions(
    db: &StorePool,
    repo_key: &str,
    name: &str,
) -> Result<(Vec<VersionRow>, Vec<Vec<promotion::RecordRow>>), AppError> {
    let rows = query::versions(db, repo_key, name).await?;
    let mut promotions = Vec::with_capacity(rows.len());
    for r in &rows {
        promotions.push(promotion::records(db, r.id).await?);
    }
    Ok((rows, promotions))
}

async fn versions(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let answer = async {
        let rows = order_versions(query::versions(&s.db, &q.repo_key(), &name).await?, &q);
        let mut entries = Vec::with_capacity(rows.len());
        for r in &rows {
            entries.push(versions_entry(r, &promotion::records(&s.db, r.id).await?));
        }
        Ok::<_, ArtifactoryError>(versions_body(entries, &q))
    };
    respond(answer.await)
}

async fn records_by_env(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let answer = async {
        let rows = query::versions(&s.db, &q.repo_key(), &name).await?;
        let stages: Vec<String> = lifecycles::load(&s.db, q.project.as_deref())
            .await
            .map_err(|e| {
                let msg = e
                    .entries
                    .first()
                    .map(|m| m.message.clone())
                    .unwrap_or_default();
                ArtifactoryError::new(e.status, msg)
            })?
            .into_iter()
            .map(|st| st.name)
            .collect();
        Ok(records_by_env_body(&rows, &stages))
    };
    respond(answer.await)
}

async fn permissions(
    State(s): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(_name): Path<String>,
    uri: Uri,
) -> Response {
    let project = ReadQuery::parse(uri.query()).project;
    let may = |action: &'static str| {
        let (s, user, project) = (&s, &user, project.as_deref());
        async move {
            crate::compat::lifecycle::authz::require_bundles(s, user, project, action)
                .await
                .is_ok()
        }
    };
    let (may_write, may_delete) = (may("write").await, may("delete").await);
    Json(permissions_body(&user, may_write, may_delete)).into_response()
}

async fn retention_records(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(name): Path<String>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let answer = async {
        let filter = parse_retention(&body)?;
        let limit = retention_limit(&q)?;
        let (rows, promotions) = with_promotions(&s.db, &q.repo_key(), &name).await?;
        Ok(retention_body(
            &name,
            &rows,
            &promotions,
            &filter,
            &q,
            limit,
        ))
    };
    respond(answer.await)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn row(version: &str, millis: i64, stage: Option<&str>) -> VersionRow {
        VersionRow {
            id: Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "rb".into(),
            version: version.into(),
            status: "COMPLETED".into(),
            release_status: "PRE_RELEASE".into(),
            current_stage: stage.map(Into::into),
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: millis,
        }
    }

    fn file(repo: &str, path: &str, t: &str, size: i64, pkg: Option<&str>) -> UiFile {
        UiFile {
            source_repository_key: repo.into(),
            source_path: path.into(),
            sha256: "ab".repeat(32),
            size,
            package_type: t.into(),
            package_name: pkg.map(Into::into),
            package_version: pkg.map(|_| "1.0".into()),
            build_refs: json!([]),
            has_evidence: false,
        }
    }

    fn promo(env: &str, millis: i64) -> promotion::RecordRow {
        promotion::RecordRow {
            environment: env.into(),
            source_environment: None,
            status: "COMPLETED".into(),
            included_repository_keys: vec![],
            excluded_repository_keys: vec![],
            created_by: "admin".into(),
            created_millis: millis,
        }
    }

    fn loaded() -> Loaded {
        Loaded {
            row: row("1", 1_000, None),
            files: vec![
                file("src", "a/f.txt", "generic", 3, None),
                file("npm-src", "p/-/p-1.0.tgz", "npm", 4, Some("p")),
            ],
            signing: Signing {
                key_name: Some("default-lifecycle-key".into()),
                sha256: Some("cd".repeat(32)),
            },
            promotions: vec![],
        }
    }

    #[test]
    fn details_count_size_and_signing() {
        let b = details_body(&loaded());
        assert_eq!(b["release_bundle_name"], "rb");
        assert_eq!(b["artifacts_count"], 2);
        assert_eq!(b["releasables_count"], 2);
        assert_eq!(b["total_size"], 7);
        assert_eq!(b["signing_key_name"], "default-lifecycle-key");
        assert_eq!(b["project_key"], "default");
        assert_eq!(b["created_by"], "admin");
    }

    #[test]
    fn version_details_last_update_follows_promotions() {
        let mut l = loaded();
        let b = version_details_body(&l);
        assert_eq!(b["total_bytes"], 7);
        assert_eq!(b["draft"], false);
        assert_eq!(b["created"], b["last_update"]);
        l.promotions = vec![promo("DEV", 5_000)];
        assert_eq!(version_details_body(&l)["last_update"], iso(5_000));
    }

    #[test]
    fn content_lists_download_paths_and_sources() {
        let b = content_body(&loaded());
        assert_eq!(b["total"], 2);
        assert_eq!(
            b["releasables"][0]["download_path"],
            "release-bundles-v2/rb/1/artifacts/generic/a/f.txt"
        );
        assert_eq!(b["releasables"][0]["name"], "f.txt");
        assert_eq!(b["releasables"][1]["name"], "p");
        assert_eq!(b["releasables"][0]["source"]["repository_key"], "src");
        assert_eq!(b["releasables"][0]["has_evidence"], false);
    }

    #[test]
    fn filters_are_distinct() {
        let mut l = loaded();
        l.files.push(file("src", "b.txt", "generic", 1, None));
        assert_eq!(
            package_types_body(&l.files),
            json!({"package_types": ["generic", "npm"]})
        );
        assert_eq!(
            sources_body(&l.files),
            json!({"sources": ["src", "npm-src"]})
        );
    }

    #[test]
    fn graph_has_a_node_per_source_repo() {
        let b = graph_body(&loaded(), &[]);
        assert_eq!(b["root"]["type"], "releasebundles");
        assert_eq!(b["root"]["nodes"][0]["repository"], "src");
        assert_eq!(b["root"]["nodes"][1]["package_types"], json!(["npm"]));
        assert_eq!(b["root"]["evidence"], json!([]));
    }

    #[test]
    fn packages_group_by_type() {
        let b = packages_body(&loaded().files);
        assert_eq!(
            b["artifact_groups"],
            json!([{"package_type":"generic","count":1},{"package_type":"npm","count":1}])
        );
        assert_eq!(
            b["package_groups"],
            json!([{"package_type":"npm","count":1}])
        );
    }

    #[test]
    fn package_versions_need_a_type() {
        let l = loaded();
        assert_eq!(
            package_versions_body(&l, None).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert!(package_versions_body(&l, Some("")).is_err());
        let b = package_versions_body(&l, Some("generic")).unwrap();
        assert_eq!(b["package_items"][0]["name"], "f.txt");
        assert_eq!(
            b["package_items"][0]["path"],
            "release-bundles-v2/rb/1/artifacts/generic/a/f.txt"
        );
        assert_eq!(b["total"], 1);
    }

    #[test]
    fn build_keys_are_deduplicated() {
        let mut l = loaded();
        let r = json!({"name":"b","number":"1","started":"2024-01-01T00:00:00.000Z","timestamp":1});
        l.files[0].build_refs = json!([r.clone()]);
        l.files[1].build_refs = json!([r]);
        let keys = build_keys_body(&l);
        assert_eq!(keys.as_array().unwrap().len(), 1);
        assert_eq!(keys[0]["repo_key"], "artifactory-build-info");
        let d = dependencies_body(&l);
        assert_eq!(d["build_dependencies"], keys);
        assert_eq!(d["release_bundle_sha256"], "cd".repeat(32));
        assert_eq!(build_keys_body(&loaded()), json!([]));
    }

    #[test]
    fn versions_entries_carry_stages_and_latest_event() {
        let r = row("1", 1, Some("PROD"));
        let e = versions_entry(&r, &[]);
        assert_eq!(e["latest_event"]["type"], "CREATE");
        assert_eq!(e["latest_event"]["status"], "COMPLETED");
        assert_eq!(e["distribution_targets"], json!([]));
        let e = versions_entry(&r, &[promo("PROD", 3), promo("DEV", 2), promo("DEV", 1)]);
        assert_eq!(e["stages"], json!(["DEV", "PROD"]));
        assert_eq!(e["latest_event"]["environment"], "PROD");
        let page = versions_body(vec![e.clone(), e], &ReadQuery::parse(Some("limit=1")));
        assert_eq!(page["total"], 2);
        assert_eq!(page["release_bundles"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn records_by_env_groups_by_stage() {
        let rows = [
            row("1", 1, None),
            row("2", 2, Some("DEV")),
            row("3", 3, Some("QA")),
        ];
        let b = records_by_env_body(&rows, &["DEV".into(), "PROD".into()]);
        let labels: Vec<&str> = b["environments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["label"].as_str().unwrap())
            .collect();
        assert_eq!(labels, ["Unassigned", "DEV", "PROD", "QA"]);
        assert_eq!(
            b["environments"][0]["versions"][0]["release_bundle_version"],
            "1"
        );
        assert_eq!(
            b["environments"][1]["versions"][0]["release_bundle_version"],
            "2"
        );
        assert_eq!(b["environments"][2]["total"], 0);
    }

    #[test]
    fn permissions_report_the_decisions() {
        let mut u = AuthExtension::default();
        let none = permissions_body(&u, false, false);
        assert!(["create", "promote", "distribute", "delete", "annotate"]
            .iter()
            .all(|k| none[k] == false));
        let writer = permissions_body(&u, true, false);
        assert_eq!(writer["create"], true);
        assert_eq!(writer["promote"], true);
        assert_eq!(writer["annotate"], true);
        assert_eq!(writer["delete"], false);
        u.is_admin = true;
        let b = permissions_body(&u, true, true);
        assert!(["create", "promote", "distribute", "delete", "annotate"]
            .iter()
            .all(|k| b[k] == true));
    }

    #[test]
    fn retention_requires_created_before_and_lists_older_versions() {
        assert!(parse_retention(b"").is_err());
        assert!(parse_retention(b"{").is_err());
        assert_eq!(
            parse_retention(b"{\"createdBefore\":1}")
                .unwrap_err()
                .messages[0],
            "{created_before} cannot be null"
        );
        let f = parse_retention(b"{\"created_before\":15}").unwrap();
        assert_eq!(f.created_before, 15);
        let rows = [row("2", 20, None), row("1", 10, None)];
        let promos = [vec![], vec![promo("DEV", 15)]];
        let q = ReadQuery::parse(None);
        let b = retention_body("rb", &rows, &promos, &f, &q, 10);
        assert_eq!(b["total"], 1);
        assert_eq!(b["limit"], 10);
        assert_eq!(b["release_bundles"][0]["release_bundle_version"], "1");
        assert_eq!(
            b["release_bundles"][0]["promotions"][0]["environment"],
            "DEV"
        );
        let none = RetentionFilter::default();
        assert_eq!(
            retention_body("rb", &rows, &promos, &none, &q, 10)["total"],
            0
        );
    }

    #[test]
    fn retention_body_filters_validate() {
        let f = parse_retention(
            b"{\"created_before\":1,\"promotion_statuses\":[\"completed\"],\
              \"exclude_promoted_environments\":[\"PROD\"]}",
        )
        .unwrap();
        assert_eq!(f.statuses, ["COMPLETED"]);
        assert_eq!(f.exclude_envs, ["PROD"]);
        assert!(
            parse_retention(b"{\"created_before\":1,\"promotion_statuses\":[\"bogus\"]}").is_err()
        );
        assert!(parse_retention(b"{\"created_before\":1,\"promotion_statuses\":\"x\"}").is_err());
        assert!(
            parse_retention(b"{\"created_before\":1,\"exclude_promoted_environments\":[1]}")
                .is_err()
        );
        assert_eq!(retention_limit(&ReadQuery::parse(None)).unwrap(), 10);
        assert_eq!(
            retention_limit(&ReadQuery::parse(Some("limit=3&order_by=created"))).unwrap(),
            3
        );
        let e = retention_limit(&ReadQuery::parse(Some("limit=0"))).unwrap_err();
        assert!(e.messages[0].contains("must be a positive number"));
        assert!(retention_limit(&ReadQuery::parse(Some("order_by=version"))).is_err());
    }

    #[test]
    fn retention_body_filters_and_orders() {
        let mut failed = row("3", 30, None);
        failed.status = "FAILED".into();
        let rows = [failed, row("2", 20, None), row("1", 10, None)];
        let promos = [vec![], vec![promo("PROD", 25)], vec![promo("DEV", 15)]];
        let f = RetentionFilter {
            created_before: 100,
            statuses: vec!["COMPLETED".into()],
            exclude_envs: vec!["PROD".into()],
        };
        let q = ReadQuery::parse(None);
        let b = retention_body("rb", &rows, &promos, &f, &q, 10);
        assert_eq!(b["total"], 1);
        assert_eq!(b["release_bundles"][0]["release_bundle_version"], "1");
        let all = RetentionFilter {
            created_before: 100,
            ..Default::default()
        };
        let desc = retention_body("rb", &rows, &promos, &all, &q, 2);
        assert_eq!(desc["total"], 3);
        assert_eq!(desc["release_bundles"].as_array().unwrap().len(), 2);
        assert_eq!(desc["release_bundles"][0]["release_bundle_version"], "3");
        let asc = ReadQuery::parse(Some("order_asc=true&offset=1"));
        let b = retention_body("rb", &rows, &promos, &all, &asc, 10);
        assert_eq!(b["offset"], 1);
        assert_eq!(b["release_bundles"][0]["release_bundle_version"], "2");
    }

    #[test]
    fn routes_build() {
        let _: Router<SharedState> = routes("/lifecycle/api/v2/release_bundle");
    }

    #[tokio::test]
    async fn ui_files_flag_evidence_on_source_or_copy() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let repo = format!("lcui-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let id: Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_lc_bundles (repository_key, name, version, created_by, \
             created_millis, signing_key_name, release_bundle_sha256) \
             VALUES ($1, 'rb', '1', 'admin', 1, 'k', 's') RETURNING id",
        )
        .bind(&repo)
        .fetch_one(&db)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO compat_lc_bundle_artifacts (bundle_id, position, source_repository_key, \
             source_path, sha256, size_bytes, storage_key) \
             VALUES ($1, 0, 'src', 'a.txt', 'x', 2, 'k'), ($1, 1, 'src', 'b.txt', 'y', 3, 'k')",
        )
        .bind(id)
        .execute(&db)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO compat_lc_evidence (id, subject_repository_key, subject_path, name, \
             predicate_type, dsse, created_by) \
             VALUES ($1, $2, 'rb/1/artifacts/generic/b.txt', 'e', 't', '{}', 'admin')",
        )
        .bind(format!("ev-{repo}"))
        .bind(&repo)
        .execute(&db)
        .await
        .unwrap();
        let r = query::version(&db, &repo, "rb", "1")
            .await
            .unwrap()
            .unwrap();
        let files = ui_files(&db, &r).await.unwrap();
        let flags: Vec<bool> = files.iter().map(|f| f.has_evidence).collect();
        assert_eq!(flags, [false, true]);
        let s = signing(&db, id).await.unwrap();
        assert_eq!(s.key_name.as_deref(), Some("k"));
        assert!(bundle_evidence(&db, id).await.unwrap().is_empty());

        arsenal_store::query("DELETE FROM compat_lc_evidence WHERE id = $1")
            .bind(format!("ev-{repo}"))
            .execute(&db)
            .await
            .unwrap();
        arsenal_store::query("DELETE FROM compat_lc_bundles WHERE repository_key = $1")
            .bind(&repo)
            .execute(&db)
            .await
            .unwrap();
    }
}
