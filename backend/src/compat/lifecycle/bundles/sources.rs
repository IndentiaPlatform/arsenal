//! Source resolvers of `POST $RB` (phase 3 of `compat/PLAN-lifecycle.md`).
//!
//! Each `source_type` resolves to the `repo/path` list of the files the
//! version bundles; [`super::create`] then loads, checks and copies them.
//!
//! - `artifacts`: `source.artifacts[].path` (task 2.2).
//! - `aql`: `source.aql`, an `items.find(...)` query evaluated by the
//!   compat AQL engine over the live files of the local repositories the
//!   caller can read; folders never become bundle entries (task 3.1,
//!   REQ-LIFECYCLE-007).
//! - `packages`: `source.packages[{package_name, package_version,
//!   package_type, repository_key}]`, the live files of that package version
//!   in the readable local repositories (task 3.3, REQ-LIFECYCLE-009). The
//!   bundle entries keep the repository's package type.
//! - `builds`: `source.builds[{build_name, build_number}]`, the published
//!   build-info's module artifacts located by checksum in the readable local
//!   repositories; an unknown build answers `404` and an artifact found
//!   nowhere `422` (task 3.2, REQ-LIFECYCLE-008, 040). Each resolved file
//!   records the build that brought it (`build_refs`, read by task 6.2).
//! - `release_bundles`: `source.release_bundles[{release_bundle_name,
//!   release_bundle_version[, project_key, repository_key]}]`, the union of
//!   the referenced live versions' files (their source paths); an unknown
//!   version answers `404` (task 3.4, REQ-LIFECYCLE-010).
//!
//! A `sources[]` body resolves every entry in order and takes the union,
//! deduplicated by `repo/path` (REQ-LIFECYCLE-011). `filters` then drops
//! the files its globs exclude (or do not include); an empty result answers
//! `404` (REQ-LIFECYCLE-012).

use std::collections::{BTreeMap, HashMap};

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::create::artifact_paths;
use super::model::{Filters, SourcePart, ValidCreate};
use super::query;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::aql::eval::{self, Item};
use crate::compat::aql::parser::{self, Query};
use crate::compat::builds::{self, ArtifactRef};
use crate::compat::error::ArtifactoryError;
use crate::models::repository::RepositoryVisibility;

/// Upper bound of the files one AQL source reads.
const AQL_FILE_CAP: i64 = 500_000;

/// The `501` of a source type a later task implements.
pub fn not_yet(source_type: &str) -> ArtifactoryError {
    ArtifactoryError::new(
        StatusCode::NOT_IMPLEMENTED,
        format!("Not implemented: release bundle source_type {source_type}"),
    )
}

/// The parsed `source.aql` query.
pub fn aql_query(source: &Value) -> Result<Query, ArtifactoryError> {
    let text = source
        .get("aql")
        .and_then(Value::as_str)
        .filter(|q| !q.trim().is_empty())
        .ok_or_else(|| ArtifactoryError::bad_request("source.aql must hold an AQL query"))?;
    let query = parser::parse(text).map_err(ArtifactoryError::bad_request)?;
    // The AQL parser also knows the build domains (core wave); a bundle
    // takes files only.
    if query.domain != crate::compat::aql::domains::Domain::Items {
        return Err(ArtifactoryError::bad_request(
            "source.aql must be an items.find() query",
        ));
    }
    Ok(query)
}

/// The `repo/path` of every file `query` selects from `items`, in item
/// order. The query's implicit `type:file` applies, and folders are dropped
/// even when the query asks for them; sort, offset and limit are ignored
/// (a bundle takes every hit).
pub fn aql_paths(query: &Query, items: &[Item]) -> Vec<String> {
    let criteria = eval::effective(&query.criteria);
    let mut out: Vec<String> = Vec::new();
    for item in items.iter().filter(|i| !i.folder) {
        if eval::matches(&criteria, item, &[]) {
            let full = if item.path == "." {
                format!("{}/{}", item.repo, item.name)
            } else {
                format!("{}/{}/{}", item.repo, item.path, item.name)
            };
            if !out.contains(&full) {
                out.push(full);
            }
        }
    }
    out
}

/// Whether `user` may read repository `id` of `visibility` (`public`,
/// `internal`, `private`): the native per-repository read rule.
///
/// `allowed_repo_ids` is a token's repository restriction, not a
/// permission (`AccessScope::Admin` for every basic-auth or unrestricted
/// token), so it cannot decide a read on its own (review 2026-12-06,
/// finding 2).
pub async fn may_read_repo(
    state: &SharedState,
    user: &AuthExtension,
    id: Uuid,
    visibility: &str,
) -> bool {
    let visibility =
        RepositoryVisibility::from_db_str(visibility).unwrap_or(RepositoryVisibility::Private);
    crate::compat::lifecycle::authz::may(state, user, id, visibility, "read").await
}

/// The local, non-bundle repositories `user` may read, id to key (`~`
/// keys excluded).
async fn readable_sources(
    state: &SharedState,
    user: &AuthExtension,
) -> Result<HashMap<Uuid, String>, ArtifactoryError> {
    let repos: Vec<(Uuid, String, String)> = arsenal_store::query_as(
        "SELECT r.id, r.key, r.visibility::text FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.repo_type::text = 'local' \
           AND COALESCE(c.package_type, '') <> 'releasebundles'",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut out = HashMap::new();
    for (id, key, vis) in repos {
        if !key.starts_with('~') && may_read_repo(state, user, id, &vis).await {
            out.insert(id, key);
        }
    }
    Ok(out)
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    crate::error::AppError::Database(e.to_string()).into()
}

/// Live files (with their properties) of the local repositories `user` can
/// read whose key `query` may match.
async fn aql_items(
    state: &SharedState,
    user: &AuthExtension,
    query: &Query,
) -> Result<Vec<Item>, ArtifactoryError> {
    let keys: HashMap<Uuid, String> = readable_sources(state, user)
        .await?
        .into_iter()
        .filter(|(_, key)| eval::repo_may_match(&query.criteria, key))
        .collect();
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = keys.keys().copied().collect();
    let prop_rows: Vec<(Uuid, String, String, String)> = arsenal_store::query_as(
        "SELECT repository_id, path, key, value FROM compat_properties \
         WHERE repository_id = ANY($1) ORDER BY repository_id, path, key, value",
    )
    .bind(&ids)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut props: BTreeMap<(Uuid, String), Vec<(String, String)>> = BTreeMap::new();
    for (id, path, k, v) in prop_rows {
        let path = path.trim_matches('/').to_string();
        props.entry((id, path)).or_default().push((k, v));
    }
    type Row = (
        Uuid,
        String,
        i64,
        Option<String>,
        String,
        DateTime<Utc>,
        DateTime<Utc>,
    );
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT repository_id, path, size_bytes, checksum_sha1::text, \
                checksum_sha256::text, created_at, updated_at \
         FROM artifacts WHERE repository_id = ANY($1) AND is_deleted = false \
         ORDER BY repository_id, path LIMIT $2",
    )
    .bind(&ids)
    .bind(AQL_FILE_CAP)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut items = Vec::with_capacity(rows.len());
    for (id, full, size, sha1, sha256, created, modified) in rows {
        let Some(repo) = keys.get(&id) else { continue };
        let full = full.trim_matches('/').to_string();
        let (path, name) = eval::split_path(&full);
        items.push(Item {
            properties: props.remove(&(id, full)).unwrap_or_default(),
            repo: repo.clone(),
            path,
            name,
            folder: false,
            size,
            created,
            modified,
            md5: None,
            sha1: sha1.map(|s| s.trim().to_string()),
            sha256: Some(sha256.trim().to_string()),
            ext: Default::default(),
        });
    }
    items.sort_by(|a, b| (&a.repo, &a.path, &a.name).cmp(&(&b.repo, &b.path, &b.name)));
    Ok(items)
}

/// One `source.builds[]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildSpec {
    pub name: String,
    /// `None`: the latest published number (newest `started`).
    pub number: Option<String>,
}

/// The `source.builds[]` entries (`400` when absent or malformed).
pub fn build_specs(source: &Value) -> Result<Vec<BuildSpec>, ArtifactoryError> {
    let list = source
        .get("builds")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| {
            ArtifactoryError::bad_request("source.builds must list at least one build")
        })?;
    let text = |v: Option<&Value>| match v {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    };
    list.iter()
        .map(|b| {
            let name = text(b.get("build_name"))
                .ok_or_else(|| ArtifactoryError::bad_request("build_name is required"))?;
            Ok(BuildSpec {
                name,
                number: text(b.get("build_number")),
            })
        })
        .collect()
}

/// A stored file that may be a build artifact: `(repo key, path)`.
pub type Candidate = (String, String);

/// The best location of build artifact `a` among the files sharing its
/// checksum: its recorded `originalDeploymentRepo` + `path`, then any
/// repository at the same path, then the first by repository key and path.
pub fn pick_location(a: &ArtifactRef, candidates: &[Candidate]) -> Option<Candidate> {
    let same_path = |c: &&Candidate| a.path.as_deref() == Some(c.1.as_str());
    candidates
        .iter()
        .find(|c| same_path(c) && a.repo.as_deref() == Some(c.0.as_str()))
        .or_else(|| candidates.iter().find(same_path))
        .or_else(|| candidates.iter().min())
        .cloned()
}

/// The `build_refs` entry of a file a build brought.
pub fn build_ref(name: &str, number: &str, started: DateTime<Utc>) -> Value {
    serde_json::json!({
        "name": name,
        "number": number,
        "started": builds::iso(started),
        "timestamp": started.timestamp_millis(),
    })
}

fn unresolvable(name: &str, number: &str, a: &ArtifactRef) -> ArtifactoryError {
    ArtifactoryError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        format!(
            "Build {name}/{number}: artifact {} was not found in any repository",
            a.path.as_deref().unwrap_or(&a.name)
        ),
    )
}

/// The published build-info of `spec`: `(number, started, body)`.
async fn load_build(
    state: &SharedState,
    spec: &BuildSpec,
) -> Result<(String, DateTime<Utc>, Value), ArtifactoryError> {
    let row: Option<(String, DateTime<Utc>, Value)> = arsenal_store::query_as(
        "SELECT number, started, body FROM compat_build_info \
         WHERE name = $1 AND ($2::text IS NULL OR number = $2) \
         ORDER BY started DESC, created_at DESC LIMIT 1",
    )
    .bind(&spec.name)
    .bind(&spec.number)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?;
    row.ok_or_else(|| {
        ArtifactoryError::not_found(format!(
            "Build not found, name: {}, number: {}",
            spec.name,
            spec.number.as_deref().unwrap_or("LATEST")
        ))
    })
}

/// Live files of readable local repositories whose content is `a`'s.
pub async fn candidates(
    state: &SharedState,
    user: &AuthExtension,
    a: &ArtifactRef,
) -> Result<Vec<Candidate>, ArtifactoryError> {
    if a.sha1.is_none() && a.sha256.is_none() {
        return Ok(Vec::new());
    }
    let readable: Vec<Uuid> = readable_sources(state, user).await?.into_keys().collect();
    let rows: Vec<(Uuid, String, String, String)> = arsenal_store::query_as(
        "SELECT r.id, r.key, r.visibility::text, a.path FROM artifacts a \
         JOIN repositories r ON r.id = a.repository_id \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE a.is_deleted = false AND r.repo_type::text = 'local' \
           AND COALESCE(c.package_type, '') <> 'releasebundles' \
           AND (a.checksum_sha256 = $1 OR a.checksum_sha1::text = $2) \
           AND r.id = ANY($3) \
         ORDER BY r.key, a.path LIMIT 1000",
    )
    .bind(a.sha256.as_deref().unwrap_or(""))
    .bind(a.sha1.as_deref().unwrap_or(""))
    .bind(&readable)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .map(|(_, key, _, path)| (key, path.trim_matches('/').to_string()))
        .collect())
}

/// The files of `source.builds[]`, in build and module order.
async fn build_files(
    state: &SharedState,
    user: &AuthExtension,
    source: &Value,
    out: &mut Resolved,
) -> Result<(), ArtifactoryError> {
    for spec in build_specs(source)? {
        let (number, started, body) = load_build(state, &spec).await?;
        let reference = build_ref(&spec.name, &number, started);
        for a in builds::artifacts(&body) {
            let found = candidates(state, user, &a).await?;
            let (repo, path) =
                pick_location(&a, &found).ok_or_else(|| unresolvable(&spec.name, &number, &a))?;
            out.push(format!("{repo}/{path}"), Some(reference.clone()));
        }
    }
    Ok(())
}

/// One `source.packages[]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSpec {
    pub name: String,
    pub version: String,
    /// `None`: any package type.
    pub package_type: Option<String>,
    /// `None`: every readable local repository.
    pub repository_key: Option<String>,
}

/// The `source.packages[]` entries (`400` when absent or malformed).
pub fn package_specs(source: &Value) -> Result<Vec<PackageSpec>, ArtifactoryError> {
    let list = source
        .get("packages")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| {
            ArtifactoryError::bad_request("source.packages must list at least one package")
        })?;
    let text = |p: &Value, k: &str| {
        p.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    list.iter()
        .map(|p| {
            let need = |k: &str| {
                text(p, k).ok_or_else(|| ArtifactoryError::bad_request(format!("{k} is required")))
            };
            Ok(PackageSpec {
                name: need("package_name")?,
                version: need("package_version")?,
                package_type: text(p, "package_type").map(|t| t.to_ascii_lowercase()),
                repository_key: text(p, "repository_key"),
            })
        })
        .collect()
}

/// Whether the stored file `path` (with the artifact row's `name` and
/// `version`) belongs to package version `spec`. npm tarballs also match by
/// their path coordinates; every type matches on the row's name and
/// version.
pub fn is_package_file(spec: &PackageSpec, path: &str, name: &str, version: Option<&str>) -> bool {
    if name == spec.name && version == Some(spec.version.as_str()) {
        return true;
    }
    crate::compat::npm::tarball_coords(path)
        .is_some_and(|(n, v)| n == spec.name && v == spec.version)
}

/// The live files of package version `spec` in readable local repositories.
async fn package_files(
    state: &SharedState,
    user: &AuthExtension,
    spec: &PackageSpec,
) -> Result<Vec<String>, ArtifactoryError> {
    type Row = (Uuid, String, String, String, String, String, Option<String>);
    // Readable repositories are filtered inside the query, so the row limit
    // never drops readable files in favour of unreadable ones.
    let readable: Vec<Uuid> = readable_sources(state, user).await?.into_keys().collect();
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT r.id, r.key, r.visibility::text, COALESCE(c.package_type, r.format::text),                 a.path, a.name, a.version          FROM artifacts a JOIN repositories r ON r.id = a.repository_id          LEFT JOIN compat_repo_config c ON c.repository_id = r.id          WHERE a.is_deleted = false AND r.repo_type::text = 'local'            AND COALESCE(c.package_type, '') <> 'releasebundles'            AND ($1::text IS NULL OR r.key = $1)            AND (a.version = $2 OR a.path LIKE '%' || $3 || '%' ESCAPE '\\')            AND r.id = ANY($4)          ORDER BY r.key, a.path LIMIT 10000",
    )
    .bind(&spec.repository_key)
    .bind(&spec.version)
    .bind(crate::api::handlers::escape_like_literal(&spec.version))
    .bind(&readable)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .filter(|(_, _, _, ptype, path, name, version)| {
            spec.package_type
                .as_deref()
                .is_none_or(|t| t.eq_ignore_ascii_case(ptype))
                && is_package_file(spec, path.trim_matches('/'), name, version.as_deref())
        })
        .map(|(_, key, _, _, path, _, _)| format!("{key}/{}", path.trim_matches('/')))
        .collect())
}

/// The resolved `repo/path` list of a source and, per path, the builds that
/// brought it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Resolved {
    pub paths: Vec<String>,
    pub build_refs: HashMap<String, Vec<Value>>,
}

impl Resolved {
    /// Add `full` once, merging its build reference.
    pub fn push(&mut self, full: String, build: Option<Value>) {
        if let Some(b) = build {
            let refs = self.build_refs.entry(full.clone()).or_default();
            if !refs.contains(&b) {
                refs.push(b);
            }
        }
        if !self.paths.contains(&full) {
            self.paths.push(full);
        }
    }

    /// Drop the paths `filters` rejects (REQ-LIFECYCLE-012).
    pub fn apply(&mut self, filters: &Filters) {
        self.paths.retain(|full| {
            let (repo, path) = full.split_once('/').unwrap_or((full.as_str(), ""));
            filters.keeps(repo, path)
        });
        let paths = &self.paths;
        self.build_refs.retain(|k, _| paths.contains(k));
    }

    /// The `build_refs` column value of `full`.
    pub fn refs_of(&self, full: &str) -> Value {
        Value::Array(self.build_refs.get(full).cloned().unwrap_or_default())
    }
}

/// One `source.release_bundles[]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleSpec {
    pub name: String,
    pub version: String,
    /// The bundle repository: `repository_key`, else the one of
    /// `project_key`, else the default.
    pub repository_key: String,
}

/// The `source.release_bundles[]` entries (`400` when absent or malformed).
pub fn bundle_specs(source: &Value) -> Result<Vec<BundleSpec>, ArtifactoryError> {
    let list = source
        .get("release_bundles")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| {
            ArtifactoryError::bad_request(
                "source.release_bundles must list at least one release bundle",
            )
        })?;
    let text = |b: &Value, k: &str| match b.get(k) {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    };
    list.iter()
        .map(|b| {
            let need = |k: &str| {
                text(b, k).ok_or_else(|| ArtifactoryError::bad_request(format!("{k} is required")))
            };
            let repository_key = text(b, "repository_key").unwrap_or_else(|| {
                crate::compat::lifecycle::repo::bundle_repo_key(text(b, "project_key").as_deref())
            });
            Ok(BundleSpec {
                name: need("release_bundle_name")?,
                version: need("release_bundle_version")?,
                repository_key,
            })
        })
        .collect()
}

/// The source `repo/path` of every file of the referenced versions.
async fn bundle_files(
    state: &SharedState,
    source: &Value,
    out: &mut Resolved,
) -> Result<(), ArtifactoryError> {
    for spec in bundle_specs(source)? {
        let row = query::version(&state.db, &spec.repository_key, &spec.name, &spec.version)
            .await?
            .ok_or_else(|| {
                ArtifactoryError::not_found(format!(
                    "Release bundle {}/{} not found in {}",
                    spec.name, spec.version, spec.repository_key
                ))
            })?;
        for f in query::files(&state.db, row.id).await? {
            out.push(
                format!("{}/{}", f.source_repository_key, f.source_path),
                None,
            );
        }
    }
    Ok(())
}

/// Add the files of one source to `out`.
async fn resolve_part(
    state: &SharedState,
    user: &AuthExtension,
    part: &SourcePart,
    out: &mut Resolved,
) -> Result<(), ArtifactoryError> {
    let source = &part.source;
    match part.source_type.as_str() {
        "artifacts" => artifact_paths(source)?
            .into_iter()
            .for_each(|p| out.push(p, None)),
        "aql" => {
            let query = aql_query(source)?;
            let items = aql_items(state, user, &query).await?;
            aql_paths(&query, &items)
                .into_iter()
                .for_each(|p| out.push(p, None));
        }
        "builds" => build_files(state, user, source, out).await?,
        "packages" => {
            for spec in package_specs(source)? {
                for p in package_files(state, user, &spec).await? {
                    out.push(p, None);
                }
            }
        }
        "release_bundles" => bundle_files(state, source, out).await?,
        other => return Err(not_yet(other)),
    }
    Ok(())
}

/// The `repo/path` list of `create`'s sources (their union, deduplicated);
/// an empty result answers `404`.
pub async fn resolve_paths(
    state: &SharedState,
    user: &AuthExtension,
    create: &ValidCreate,
) -> Result<Resolved, ArtifactoryError> {
    let mut out = Resolved::default();
    for part in &create.parts {
        resolve_part(state, user, part, &mut out).await?;
    }
    out.apply(&create.filters);
    if out.paths.is_empty() {
        return Err(ArtifactoryError::not_found(
            "No artifacts found for the release bundle sources",
        ));
    }
    Ok(out)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(repo: &str, full: &str) -> Item {
        let (path, name) = eval::split_path(full);
        Item {
            repo: repo.into(),
            path,
            name,
            folder: false,
            size: 1,
            created: DateTime::<Utc>::default(),
            modified: DateTime::<Utc>::default(),
            md5: None,
            sha1: None,
            sha256: Some("a".repeat(64)),
            ext: Default::default(),
            properties: vec![("k".into(), "v".into())],
        }
    }

    fn q(text: &str) -> Query {
        aql_query(&json!({ "aql": text })).unwrap()
    }

    #[test]
    fn aql_source_must_be_a_query() {
        for bad in [json!({}), json!({"aql": " "}), json!({"aql": 3})] {
            assert_eq!(aql_query(&bad).unwrap_err().status, StatusCode::BAD_REQUEST);
        }
        let e = aql_query(&json!({"aql": "builds.find()"})).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn aql_selects_exactly_the_matching_files() {
        let mut folder = item("r", "in");
        folder.folder = true;
        let items = vec![
            item("r", "in/x.txt"),
            item("r", "out/y.txt"),
            item("s", "in/z.txt"),
            item("r", "top.txt"),
            folder,
        ];
        let hits = aql_paths(&q(r#"items.find({"repo":"r","path":"in"})"#), &items);
        assert_eq!(hits, vec!["r/in/x.txt"]);
        let hits = aql_paths(&q(r#"items.find({"repo":"r","path":"."})"#), &items);
        assert_eq!(hits, vec!["r/top.txt"]);
        let hits = aql_paths(
            &q(r#"items.find({"@k":"v","name":{"$match":"*.txt"}})"#),
            &items,
        );
        assert_eq!(hits.len(), 4);
        let hits = aql_paths(&q(r#"items.find({"type":"any","repo":"r"})"#), &items);
        assert_eq!(hits.len(), 3, "folders are never bundled");
        assert!(aql_paths(&q(r#"items.find({"repo":"none"})"#), &items).is_empty());
    }

    #[test]
    fn duplicate_items_are_listed_once() {
        let items = vec![item("r", "a.txt"), item("r", "a.txt")];
        assert_eq!(aql_paths(&q(r#"items.find({})"#), &items), vec!["r/a.txt"]);
    }

    #[test]
    fn unimplemented_source_types_answer_501() {
        let e = not_yet("release_bundles");
        assert_eq!(e.status, StatusCode::NOT_IMPLEMENTED);
        assert!(e.body()["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("release_bundles"));
    }

    fn pkg(name: &str, version: &str) -> PackageSpec {
        PackageSpec {
            name: name.into(),
            version: version.into(),
            package_type: None,
            repository_key: None,
        }
    }

    #[test]
    fn package_specs_need_name_and_version() {
        let specs = package_specs(&json!({"packages": [
            {"package_name": "p", "package_version": "1.0.0", "package_type": "NPM", "repository_key": "r"},
            {"package_name": "q", "package_version": "2"}
        ]}))
        .unwrap();
        assert_eq!(
            specs[0],
            PackageSpec {
                name: "p".into(),
                version: "1.0.0".into(),
                package_type: Some("npm".into()),
                repository_key: Some("r".into()),
            }
        );
        assert_eq!(specs[1], pkg("q", "2"));
        for bad in [
            json!({}),
            json!({"packages": []}),
            json!({"packages": [{"package_name": "p"}]}),
            json!({"packages": [{"package_version": "1", "package_name": " "}]}),
        ] {
            assert_eq!(
                package_specs(&bad).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn package_files_match_by_row_or_npm_coordinates() {
        let p = pkg("pk", "1.0.0");
        assert!(is_package_file(
            &p,
            "pk/-/pk-1.0.0.tgz",
            "pk",
            Some("1.0.0")
        ));
        assert!(is_package_file(&p, "pk/-/pk-1.0.0.tgz", "x", None));
        assert!(is_package_file(
            &p,
            "pk/1.0.0/pk-1.0.0.tgz",
            "pk-1.0.0.tgz",
            None
        ));
        assert!(!is_package_file(
            &p,
            "pk/-/pk-1.0.1.tgz",
            "pk",
            Some("1.0.1")
        ));
        assert!(!is_package_file(
            &p,
            "other/-/other-1.0.0.tgz",
            "other",
            Some("1.0.0")
        ));
        let scoped = pkg("@s/n", "2.0.0");
        assert!(is_package_file(&scoped, "@s/n/-/@s/n-2.0.0.tgz", "n", None));
    }

    #[test]
    fn build_specs_need_a_name() {
        let specs = build_specs(&json!({"builds": [
            {"build_name": "b", "build_number": "7"},
            {"build_name": "c", "build_number": 3},
            {"build_name": "d"}
        ]}))
        .unwrap();
        assert_eq!(
            specs[0],
            BuildSpec {
                name: "b".into(),
                number: Some("7".into())
            }
        );
        assert_eq!(specs[1].number.as_deref(), Some("3"));
        assert_eq!(specs[2].number, None);
        for bad in [
            json!({}),
            json!({"builds": []}),
            json!({"builds": [{"build_number": "1"}]}),
        ] {
            assert_eq!(
                build_specs(&bad).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
    }

    fn aref(repo: Option<&str>, path: &str) -> ArtifactRef {
        ArtifactRef {
            module: None,
            name: path.rsplit('/').next().unwrap().into(),
            path: Some(path.into()),
            repo: repo.map(str::to_string),
            sha1: None,
            sha256: Some("a".repeat(64)),
        }
    }

    #[test]
    fn build_artifacts_prefer_their_recorded_location() {
        let c = |r: &str, p: &str| (r.to_string(), p.to_string());
        let found = vec![c("a", "x/f"), c("b", "bin/app"), c("c", "bin/app")];
        assert_eq!(
            pick_location(&aref(Some("c"), "bin/app"), &found),
            Some(c("c", "bin/app"))
        );
        assert_eq!(
            pick_location(&aref(None, "bin/app"), &found),
            Some(c("b", "bin/app"))
        );
        assert_eq!(
            pick_location(&aref(None, "elsewhere"), &found),
            Some(c("a", "x/f"))
        );
        assert_eq!(pick_location(&aref(None, "bin/app"), &[]), None);
    }

    #[test]
    fn unresolvable_build_artifacts_answer_422() {
        let e = unresolvable("b", "1", &aref(None, "ghost.bin"));
        assert_eq!(e.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(e.body()["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("ghost.bin"));
    }

    #[test]
    fn resolved_paths_are_unique_and_merge_build_refs() {
        let t = DateTime::<Utc>::from_timestamp_millis(1_700_000_000_123).unwrap();
        let r1 = build_ref("b", "1", t);
        assert_eq!(r1["timestamp"], 1_700_000_000_123i64);
        assert_eq!(r1["started"], "2023-11-14T22:13:20.123+0000");
        let r2 = build_ref("c", "2", t);
        let mut out = Resolved::default();
        out.push("r/a".into(), Some(r1.clone()));
        out.push("r/a".into(), Some(r1.clone()));
        out.push("r/a".into(), Some(r2.clone()));
        out.push("r/b".into(), None);
        assert_eq!(out.paths, vec!["r/a", "r/b"]);
        assert_eq!(out.refs_of("r/a"), json!([r1, r2]));
        assert_eq!(out.refs_of("r/b"), json!([]));
    }

    #[test]
    fn bundle_specs_default_the_repository() {
        let specs = bundle_specs(&json!({"release_bundles": [
            {"release_bundle_name": "a", "release_bundle_version": "1"},
            {"release_bundle_name": "b", "release_bundle_version": 2, "project_key": "p"},
            {"release_bundle_name": "c", "release_bundle_version": "3",
             "project_key": "p", "repository_key": "custom"}
        ]}))
        .unwrap();
        assert_eq!(
            specs[0],
            BundleSpec {
                name: "a".into(),
                version: "1".into(),
                repository_key: crate::compat::lifecycle::repo::bundle_repo_key(None),
            }
        );
        assert_eq!(specs[1].version, "2");
        assert_eq!(
            specs[1].repository_key,
            crate::compat::lifecycle::repo::bundle_repo_key(Some("p"))
        );
        assert_eq!(specs[2].repository_key, "custom");
        for bad in [
            json!({}),
            json!({"release_bundles": []}),
            json!({"release_bundles": [{"release_bundle_name": "a"}]}),
            json!({"release_bundles": [{"release_bundle_version": "1"}]}),
        ] {
            assert_eq!(
                bundle_specs(&bad).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn filters_prune_paths_and_their_build_refs() {
        let mut r = Resolved::default();
        r.push("r/a/keep.txt".into(), Some(json!({"name": "b"})));
        r.push("r/a/drop.png".into(), Some(json!({"name": "b"})));
        let f = Filters {
            excluded: vec!["**/*.png".into()],
            ..Filters::default()
        };
        r.apply(&f);
        assert_eq!(r.paths, vec!["r/a/keep.txt"]);
        assert!(!r.build_refs.contains_key("r/a/drop.png"));
        r.apply(&Filters {
            excluded: vec!["**".into()],
            ..Filters::default()
        });
        assert!(r.paths.is_empty());
    }
}
