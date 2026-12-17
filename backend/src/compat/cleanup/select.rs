//! Package selection of a cleanup policy (REQ-AF-CLEANUP-006, 007, 022).
//!
//! A package policy cleans *package versions*. Each version is represented
//! by its lead artifact (generic: every file; npm: the `.tgz`; maven: the
//! pom, or the jar of a version without one; docker: the tag's
//! `manifest.json` or `list.manifest.json`, plus one `sha256:<digest>`
//! version per platform manifest a list references) and maps to the paths
//! a run deletes (the file, the maven version folder, the docker tag or
//! `sha256:` folder).
//!
//! The work is split in two: [`candidates`] loads every version of the
//! repositories in scope from the native tables (`artifacts`,
//! `compat_properties`, `download_statistics`, and the registry tables for
//! container repositories); [`select`] applies the policy's conditions,
//! all ANDed, as a pure function.

use std::collections::{BTreeMap, HashMap, HashSet};

use arsenal_store::StorePool;
use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::crud::hosts_packages;
use super::model::format_of;
use crate::compat::aql::parser::wildcard;
use crate::compat::error::ArtifactoryError;
use crate::compat::oci_storage::manifest_file;
use crate::models::repository::{RepositoryFormat, RepositoryType};

/// Properties of one path: key → values.
pub type Props = BTreeMap<String, Vec<String>>;

/// The `searchCriteria` of a package policy, as selection reads it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Criteria {
    pub package_types: Vec<String>,
    pub repos: Vec<String>,
    pub excluded_repos: Vec<String>,
    pub include_all_projects: bool,
    pub included_projects: Vec<String>,
    pub included_packages: Vec<String>,
    pub excluded_packages: Vec<String>,
    pub included_versions: Vec<String>,
    pub excluded_versions: Vec<String>,
    /// `0` (or absent) means no condition.
    pub created_before_days: i64,
    pub last_downloaded_before_days: i64,
    pub keep_last_n: i64,
    pub included_properties: Props,
    pub excluded_properties: Props,
}

fn strings(c: &Map<String, Value>, key: &str) -> Vec<String> {
    c.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn props(c: &Map<String, Value>, key: &str) -> Props {
    let mut out = Props::new();
    if let Some(obj) = c.get(key).and_then(Value::as_object) {
        for (k, v) in obj {
            let vals = match v {
                Value::Array(a) => a
                    .iter()
                    .filter_map(|x| match x {
                        Value::String(s) => Some(s.clone()),
                        Value::Null => None,
                        other => Some(other.to_string()),
                    })
                    .collect(),
                Value::String(s) => vec![s.clone()],
                _ => Vec::new(),
            };
            out.insert(k.clone(), vals);
        }
    }
    out
}

/// Days of a time condition: `<prefix>InDays`, else 30 × `<prefix>InMonths`.
pub(super) fn days(c: &Map<String, Value>, prefix: &str) -> i64 {
    let d = c
        .get(&format!("{prefix}InDays"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if d > 0 {
        return d;
    }
    c.get(&format!("{prefix}InMonths"))
        .and_then(Value::as_i64)
        .map(|m| m * 30)
        .unwrap_or(0)
        .max(0)
}

impl Criteria {
    /// Read the criteria of a stored policy document.
    pub fn from_policy(doc: &Value) -> Self {
        let empty = Map::new();
        let c = doc
            .get("searchCriteria")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let mut included_versions = strings(c, "includedPackageVersions");
        if included_versions.is_empty() {
            included_versions.push("**".into());
        }
        let mut included_packages = strings(c, "includedPackages");
        if included_packages.is_empty() {
            included_packages.push("**".into());
        }
        Criteria {
            package_types: strings(c, "packageTypes"),
            repos: strings(c, "repos"),
            excluded_repos: strings(c, "excludedRepos"),
            include_all_projects: c
                .get("includeAllProjects")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            included_projects: strings(c, "includedProjects"),
            included_packages,
            excluded_packages: strings(c, "excludedPackages"),
            included_versions,
            excluded_versions: strings(c, "excludedPackageVersions"),
            created_before_days: days(c, "createdBefore"),
            last_downloaded_before_days: days(c, "lastDownloadedBefore"),
            keep_last_n: c
                .get("keepLastNVersions")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0),
            included_properties: props(c, "includedProperties"),
            excluded_properties: props(c, "excludedProperties"),
        }
    }

    /// The fork formats the policy's package types target.
    fn formats(&self) -> Vec<RepositoryFormat> {
        self.package_types
            .iter()
            .filter_map(|t| format_of(t))
            .collect()
    }
}

/// A repository, as scope resolution needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoRow {
    pub id: Uuid,
    pub key: String,
    pub format: RepositoryFormat,
    pub repo_type: RepositoryType,
    pub project: Option<String>,
}

/// Whether a repository of `repo` format holds packages of `policy` format.
/// Docker policies also cover the other container formats the registry
/// serves (`oci`, `podman`, ...), but not Helm OCI, which has its own type.
fn format_matches(policy: &RepositoryFormat, repo: &RepositoryFormat) -> bool {
    if policy == repo {
        return true;
    }
    *policy == RepositoryFormat::Docker
        && *repo != RepositoryFormat::HelmOci
        && repo.handler_key() == "oci"
}

/// The repositories a policy covers: local/federated, of a matching format,
/// named by `repos` (wildcards expanded), not named by `excludedRepos`, in
/// an included project (or any, with `includeAllProjects`).
pub fn repos_in_scope<'a>(c: &Criteria, all: &'a [RepoRow]) -> Vec<&'a RepoRow> {
    let formats = c.formats();
    all.iter()
        .filter(|r| hosts_packages(r.repo_type.clone()))
        .filter(|r| formats.iter().any(|f| format_matches(f, &r.format)))
        .filter(|r| c.repos.iter().any(|p| wildcard(p, &r.key)))
        .filter(|r| !c.excluded_repos.iter().any(|p| wildcard(p, &r.key)))
        .filter(|r| {
            c.include_all_projects
                || r.project
                    .as_ref()
                    .is_some_and(|p| c.included_projects.iter().any(|i| i == p))
        })
        .collect()
}

/// One package version a policy can clean.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub repo_key: String,
    pub package: String,
    pub version: String,
    /// Repository-relative path of the lead artifact (the report lists
    /// `<repo>/<lead_path>`).
    pub lead_path: String,
    /// Repository-relative paths (files or folders) a run deletes.
    pub delete_paths: Vec<String>,
    pub created: DateTime<Utc>,
    pub last_downloaded: Option<DateTime<Utc>>,
    /// Properties of the lead artifact.
    pub properties: Props,
    pub size: i64,
}

impl Candidate {
    /// `<repo>/<lead path>`, the path a report lists.
    pub fn full_path(&self) -> String {
        format!("{}/{}", self.repo_key, self.lead_path)
    }
}

fn split_last(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, file)) => (dir, file),
        None => ("", path),
    }
}

/// Checksum and signature side files, never a package version on their own.
fn is_side_file(file: &str) -> bool {
    [".sha1", ".sha256", ".sha512", ".md5", ".asc"]
        .iter()
        .any(|s| file.ends_with(s))
        || file.starts_with("maven-metadata.xml")
}

/// How a stored file of a non-container repository maps onto a package
/// version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lead {
    pub package: String,
    pub version: String,
    /// Higher wins as the version's lead file.
    pub rank: u8,
    /// The path a run deletes for this file's version.
    pub delete_path: String,
}

/// The package version a file belongs to, `None` when the file is not part
/// of any version (metadata, checksums). `name`/`version` are the native
/// `artifacts` columns.
pub fn lead_of(
    format: &RepositoryFormat,
    path: &str,
    name: &str,
    version: Option<&str>,
) -> Option<Lead> {
    use RepositoryFormat as F;
    let (dir, file) = split_last(path);
    match format {
        F::Generic => Some(Lead {
            package: if dir.is_empty() {
                file.to_string()
            } else {
                dir.to_string()
            },
            version: file.to_string(),
            rank: 1,
            delete_path: path.to_string(),
        }),
        F::Maven | F::Gradle | F::Sbt => {
            if is_side_file(file) {
                return None;
            }
            let (pkg_dir, ver) = split_last(dir);
            if pkg_dir.is_empty() || ver.is_empty() {
                return None;
            }
            let rank = if file.ends_with(".pom") {
                3
            } else if file.ends_with(".jar") {
                2
            } else {
                1
            };
            Some(Lead {
                package: pkg_dir.to_string(),
                version: ver.to_string(),
                rank,
                delete_path: dir.to_string(),
            })
        }
        F::Npm => {
            if !file.ends_with(".tgz") {
                return None;
            }
            let package = match dir.split_once("/-") {
                Some((p, _)) if !p.is_empty() => p.to_string(),
                _ if !name.is_empty() => name.to_string(),
                _ => dir.to_string(),
            };
            let version = version
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let stem = file.trim_end_matches(".tgz");
                    let base = package.rsplit('/').next().unwrap_or(&package);
                    stem.strip_prefix(&format!("{base}-"))
                        .unwrap_or(stem)
                        .to_string()
                });
            Some(Lead {
                package,
                version,
                rank: 1,
                delete_path: path.to_string(),
            })
        }
        _ => {
            if is_side_file(file) {
                return None;
            }
            let package = if name.is_empty() { file } else { name };
            Some(Lead {
                package: package.to_string(),
                version: version
                    .filter(|v| !v.is_empty())
                    .unwrap_or(file)
                    .to_string(),
                rank: 1,
                delete_path: path.to_string(),
            })
        }
    }
}

/// One stored file of a non-container repository.
#[derive(Debug, Clone)]
pub struct FileRow {
    pub path: String,
    pub name: String,
    pub version: Option<String>,
    pub size: i64,
    pub created: DateTime<Utc>,
    pub last_downloaded: Option<DateTime<Utc>>,
}

/// Group the files of one repository into package versions.
pub fn file_candidates(
    repo_key: &str,
    format: &RepositoryFormat,
    files: Vec<FileRow>,
    props: &HashMap<String, Props>,
) -> Vec<Candidate> {
    let mut groups: BTreeMap<(String, String), (u8, Candidate)> = BTreeMap::new();
    for f in files {
        let Some(lead) = lead_of(format, &f.path, &f.name, f.version.as_deref()) else {
            continue;
        };
        let key = (lead.package.clone(), lead.version.clone());
        match groups.get_mut(&key) {
            None => {
                groups.insert(
                    key,
                    (
                        lead.rank,
                        Candidate {
                            repo_key: repo_key.to_string(),
                            package: lead.package,
                            version: lead.version,
                            properties: props.get(&f.path).cloned().unwrap_or_default(),
                            lead_path: f.path,
                            delete_paths: vec![lead.delete_path],
                            created: f.created,
                            last_downloaded: f.last_downloaded,
                            size: f.size,
                        },
                    ),
                );
            }
            Some((rank, c)) => {
                c.size += f.size;
                c.created = c.created.min(f.created);
                c.last_downloaded = c.last_downloaded.max(f.last_downloaded);
                if !c.delete_paths.contains(&lead.delete_path) {
                    c.delete_paths.push(lead.delete_path);
                }
                if lead.rank > *rank {
                    *rank = lead.rank;
                    c.properties = props.get(&f.path).cloned().unwrap_or_default();
                    c.lead_path = f.path;
                }
            }
        }
    }
    groups.into_values().map(|(_, c)| c).collect()
}

/// One `oci_tags` row (a tag, or a manifest pushed by digest).
#[derive(Debug, Clone)]
pub struct TagEntry {
    pub image: String,
    pub tag: String,
    pub digest: String,
    pub content_type: String,
    pub created: DateTime<Utc>,
}

/// One child manifest of a stored manifest list.
#[derive(Debug, Clone)]
pub struct ChildEntry {
    pub parent_digest: String,
    pub child_digest: String,
    pub created: DateTime<Utc>,
}

/// The versions of one container repository: each tag (lead
/// `<image>/<tag>/manifest.json` or `list.manifest.json`) and each
/// platform manifest a tagged list references, as version
/// `sha256:<digest>` with lead `<image>/sha256:<digest>/manifest.json`
/// (REQ-AF-CLEANUP-022). A version deletes its folder.
pub fn docker_candidates(
    repo_key: &str,
    tags: Vec<TagEntry>,
    children: &[ChildEntry],
    props: &HashMap<String, Props>,
) -> Vec<Candidate> {
    let mut out: BTreeMap<(String, String), Candidate> = BTreeMap::new();
    let mut add = |image: &str, version: &str, file: &str, created: DateTime<Utc>| {
        out.entry((image.to_string(), version.to_string()))
            .or_insert_with(|| {
                let folder = format!("{image}/{version}");
                let lead = format!("{folder}/{file}");
                Candidate {
                    repo_key: repo_key.to_string(),
                    package: image.to_string(),
                    version: version.to_string(),
                    properties: props.get(&lead).cloned().unwrap_or_default(),
                    lead_path: lead,
                    delete_paths: vec![folder],
                    created,
                    last_downloaded: None,
                    size: 0,
                }
            });
    };
    for t in &tags {
        add(&t.image, &t.tag, manifest_file(&t.content_type), t.created);
    }
    for t in &tags {
        for ch in children.iter().filter(|c| c.parent_digest == t.digest) {
            add(&t.image, &ch.child_digest, manifest_file(""), ch.created);
        }
    }
    out.into_values().collect()
}

/// Whether `artifact` carries `key` with one of `values` (an empty list, or
/// a `*` entry, asks for the key alone).
fn has_property(artifact: &Props, key: &str, values: &[String]) -> bool {
    let Some(have) = artifact.get(key) else {
        return false;
    };
    if values.is_empty() || values.iter().any(|v| v == "*" || v == "**") {
        return true;
    }
    values
        .iter()
        .any(|want| have.iter().any(|h| wildcard(want, h)))
}

fn any_match(patterns: &[String], text: &str) -> bool {
    patterns.iter().any(|p| wildcard(p, text))
}

/// Whether a candidate passes the name, version, time and property
/// conditions (everything except `keepLastNVersions`).
pub fn passes(c: &Criteria, now: DateTime<Utc>, cand: &Candidate) -> bool {
    if !any_match(&c.included_packages, &cand.package)
        || any_match(&c.excluded_packages, &cand.package)
        || !any_match(&c.included_versions, &cand.version)
        || any_match(&c.excluded_versions, &cand.version)
    {
        return false;
    }
    if c.created_before_days > 0 && cand.created >= now - Duration::days(c.created_before_days) {
        return false;
    }
    if c.last_downloaded_before_days > 0 {
        let last = cand.last_downloaded.unwrap_or(cand.created);
        if last >= now - Duration::days(c.last_downloaded_before_days) {
            return false;
        }
    }
    if !c
        .included_properties
        .iter()
        .all(|(k, v)| has_property(&cand.properties, k, v))
    {
        return false;
    }
    !c.excluded_properties
        .iter()
        .any(|(k, v)| has_property(&cand.properties, k, v))
}

/// The versions a policy cleans: the newest `keepLastNVersions` of each
/// package (by created time) are kept, and every other condition must hold.
pub fn select(c: &Criteria, now: DateTime<Utc>, cands: Vec<Candidate>) -> Vec<Candidate> {
    let mut kept: std::collections::HashSet<(String, String, String)> = Default::default();
    if c.keep_last_n > 0 {
        let mut by_pkg: BTreeMap<(String, String), Vec<&Candidate>> = BTreeMap::new();
        for cand in &cands {
            by_pkg
                .entry((cand.repo_key.clone(), cand.package.clone()))
                .or_default()
                .push(cand);
        }
        for list in by_pkg.values_mut() {
            list.sort_by(|a, b| b.created.cmp(&a.created).then(b.version.cmp(&a.version)));
            for cand in list.iter().take(c.keep_last_n as usize) {
                kept.insert((
                    cand.repo_key.clone(),
                    cand.package.clone(),
                    cand.version.clone(),
                ));
            }
        }
    }
    cands
        .into_iter()
        .filter(|cand| {
            !kept.contains(&(
                cand.repo_key.clone(),
                cand.package.clone(),
                cand.version.clone(),
            ))
        })
        .filter(|cand| passes(c, now, cand))
        .collect()
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    tracing::error!("compat cleanup selection: {e}");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

/// Every repository with its project key.
pub(super) async fn all_repos(db: &StorePool) -> Result<Vec<RepoRow>, ArtifactoryError> {
    let rows: Vec<(
        Uuid,
        String,
        RepositoryFormat,
        RepositoryType,
        Option<String>,
    )> = arsenal_store::query_as(
        "SELECT r.id, r.key, r.format, r.repo_type, p.key \
             FROM repositories r LEFT JOIN projects p ON p.id = r.project_id",
    )
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .map(|(id, key, format, repo_type, project)| RepoRow {
            id,
            key,
            format,
            repo_type,
            project,
        })
        .collect())
}

/// The compat properties of every path of a repository.
async fn repo_props(
    db: &StorePool,
    repo_id: Uuid,
) -> Result<HashMap<String, Props>, ArtifactoryError> {
    let rows: Vec<(String, String, String)> = arsenal_store::query_as(
        "SELECT path, key, value FROM compat_properties WHERE repository_id = $1 \
         ORDER BY path, key, value",
    )
    .bind(repo_id)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let mut out: HashMap<String, Props> = HashMap::new();
    for (path, key, value) in rows {
        out.entry(path)
            .or_default()
            .entry(key)
            .or_default()
            .push(value);
    }
    Ok(out)
}

/// `path, name, version, size_bytes, created_at, last download`.
type FileTuple = (
    String,
    String,
    Option<String>,
    i64,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

async fn file_rows(db: &StorePool, repo_id: Uuid) -> Result<Vec<FileRow>, ArtifactoryError> {
    let rows: Vec<FileTuple> = arsenal_store::query_as(
        "SELECT a.path, a.name, a.version, a.size_bytes, a.created_at, \
                (SELECT MAX(ds.downloaded_at) FROM download_statistics ds \
                  WHERE ds.artifact_id = a.id) \
         FROM artifacts a WHERE a.repository_id = $1 AND a.is_deleted = false",
    )
    .bind(repo_id)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .map(|(path, name, version, size, created, last)| FileRow {
            path,
            name,
            version,
            size,
            created,
            last_downloaded: last,
        })
        .collect())
}

async fn docker_rows(
    db: &StorePool,
    repo_id: Uuid,
) -> Result<(Vec<TagEntry>, Vec<ChildEntry>), ArtifactoryError> {
    let tags: Vec<(String, String, String, String, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT name, tag, manifest_digest, manifest_content_type, updated_at \
         FROM oci_tags WHERE repository_id = $1",
    )
    .bind(repo_id)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let children: Vec<(String, String, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT r.parent_digest, r.child_digest, COALESCE(m.created_at, r.created_at) \
         FROM oci_manifest_refs r LEFT JOIN oci_manifests m \
           ON m.repository_id = r.repository_id AND m.digest = r.child_digest \
         WHERE r.repository_id = $1",
    )
    .bind(repo_id)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok((
        tags.into_iter()
            .map(|(image, tag, digest, content_type, created)| TagEntry {
                image,
                tag,
                digest,
                content_type,
                created,
            })
            .collect(),
        children
            .into_iter()
            .map(|(parent_digest, child_digest, created)| ChildEntry {
                parent_digest,
                child_digest,
                created,
            })
            .collect(),
    ))
}

/// The ids of the repositories no cleanup policy may touch (finding 6 of
/// the wave review): the release bundle repositories (their files are the
/// signed content of bundle versions) and the policy reports repository.
async fn system_repo_ids(db: &StorePool) -> Result<HashSet<Uuid>, ArtifactoryError> {
    let ids: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT r.id FROM repositories r          LEFT JOIN compat_repo_config c ON c.repository_id = r.id          WHERE c.package_type = $1 OR r.key = $2",
    )
    .bind(crate::compat::lifecycle::repo::BUNDLE_PACKAGE_TYPE)
    .bind(super::reports::REPORTS_REPO)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(ids.into_iter().collect())
}

/// `all` without the repositories of `system`.
pub fn cleanable(all: Vec<RepoRow>, system: &HashSet<Uuid>) -> Vec<RepoRow> {
    all.into_iter()
        .filter(|r| !system.contains(&r.id))
        .collect()
}

/// Every package version of the repositories a policy covers.
pub async fn candidates(db: &StorePool, c: &Criteria) -> Result<Vec<Candidate>, ArtifactoryError> {
    let all = cleanable(all_repos(db).await?, &system_repo_ids(db).await?);
    let mut out = Vec::new();
    for repo in repos_in_scope(c, &all) {
        out.extend(repo_candidates(db, repo).await?);
    }
    Ok(out)
}

/// Every package version of one repository.
async fn repo_candidates(
    db: &StorePool,
    repo: &RepoRow,
) -> Result<Vec<Candidate>, ArtifactoryError> {
    let props = repo_props(db, repo.id).await?;
    if repo.format.handler_key() == "oci" {
        let (tags, children) = docker_rows(db, repo.id).await?;
        Ok(docker_candidates(&repo.key, tags, &children, &props))
    } else {
        let files = file_rows(db, repo.id).await?;
        Ok(file_candidates(&repo.key, &repo.format, files, &props))
    }
}

/// Every package version of the repository `key`; empty when it does not
/// exist.
pub async fn candidates_of_repo(
    db: &StorePool,
    key: &str,
) -> Result<Vec<Candidate>, ArtifactoryError> {
    let all = all_repos(db).await?;
    match all.iter().find(|r| r.key == key) {
        Some(repo) => repo_candidates(db, repo).await,
        None => Ok(Vec::new()),
    }
}

/// The package versions a policy cleans now.
pub async fn matching(db: &StorePool, policy: &Value) -> Result<Vec<Candidate>, ArtifactoryError> {
    let c = Criteria::from_policy(policy);
    let cands = candidates(db, &c).await?;
    Ok(select(&c, Utc::now(), cands))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_repositories_are_never_cleanable() {
        let row = |key: &str| RepoRow {
            id: Uuid::new_v4(),
            key: key.into(),
            format: RepositoryFormat::Generic,
            repo_type: RepositoryType::Local,
            project: None,
        };
        let (a, rb, rep) = (row("a"), row("release-bundles-v2"), row("reports"));
        let system: HashSet<Uuid> = [rb.id, rep.id].into_iter().collect();
        let left = cleanable(vec![a.clone(), rb, rep], &system);
        assert_eq!(left, vec![a]);
    }
    use serde_json::json;

    fn t(days_ago: i64) -> DateTime<Utc> {
        Utc::now() - Duration::days(days_ago)
    }

    fn crit(sc: Value) -> Criteria {
        Criteria::from_policy(&json!({ "searchCriteria": sc }))
    }

    fn cand(pkg: &str, ver: &str, created: DateTime<Utc>, props: &[(&str, &str)]) -> Candidate {
        let mut p = Props::new();
        for (k, v) in props {
            p.entry(k.to_string()).or_default().push(v.to_string());
        }
        Candidate {
            repo_key: "r".into(),
            package: pkg.into(),
            version: ver.into(),
            lead_path: format!("{pkg}/{ver}"),
            delete_paths: vec![format!("{pkg}/{ver}")],
            created,
            last_downloaded: None,
            properties: p,
            size: 1,
        }
    }

    fn repo(key: &str, format: RepositoryFormat, t: RepositoryType, p: Option<&str>) -> RepoRow {
        RepoRow {
            id: Uuid::new_v4(),
            key: key.into(),
            format,
            repo_type: t,
            project: p.map(str::to_string),
        }
    }

    #[test]
    fn criteria_reads_the_policy_document() {
        let c = crit(json!({
            "packageTypes": ["npm"], "repos": ["a-*"], "excludedRepos": ["a-x"],
            "includeAllProjects": true, "createdBeforeInMonths": 2,
            "lastDownloadedBeforeInDays": 10, "keepLastNVersions": 3,
            "includedProperties": {"k": ["v"]}, "excludedProperties": {"x": []}
        }));
        assert_eq!(c.package_types, vec!["npm"]);
        assert_eq!(c.created_before_days, 60);
        assert_eq!(c.last_downloaded_before_days, 10);
        assert_eq!(c.keep_last_n, 3);
        assert_eq!(c.included_packages, vec!["**"]);
        assert_eq!(c.included_versions, vec!["**"]);
        assert_eq!(c.included_properties["k"], vec!["v"]);
        assert!(c.excluded_properties["x"].is_empty());
        assert!(c.include_all_projects);
    }

    #[test]
    fn scope_expands_wildcards_and_honours_exclusions_types_and_projects() {
        use RepositoryFormat as F;
        use RepositoryType as T;
        let all = vec![
            repo("a-1", F::Npm, T::Local, None),
            repo("a-x", F::Npm, T::Local, None),
            repo("a-rem", F::Npm, T::Remote, None),
            repo("a-mvn", F::Maven, T::Local, None),
            repo("a-p", F::Npm, T::Local, Some("proj")),
            repo("b-1", F::Npm, T::Local, None),
        ];
        let c = crit(
            json!({"packageTypes":["npm"],"repos":["a-*"],"excludedRepos":["a-x"],
                            "includeAllProjects":true}),
        );
        let keys: Vec<_> = repos_in_scope(&c, &all)
            .iter()
            .map(|r| r.key.clone())
            .collect();
        assert_eq!(keys, vec!["a-1", "a-p"]);
        let c = crit(json!({"packageTypes":["npm"],"repos":["**"],"includedProjects":["proj"]}));
        let keys: Vec<_> = repos_in_scope(&c, &all)
            .iter()
            .map(|r| r.key.clone())
            .collect();
        assert_eq!(keys, vec!["a-p"]);
    }

    #[test]
    fn docker_policy_covers_container_repos_but_not_helm_oci() {
        use RepositoryFormat as F;
        assert!(format_matches(&F::Docker, &F::Docker));
        assert!(!format_matches(&F::Docker, &F::HelmOci));
        assert!(!format_matches(&F::Docker, &F::Npm));
        assert!(!format_matches(&F::Npm, &F::Docker));
    }

    #[test]
    fn lead_artifacts_per_format() {
        use RepositoryFormat as F;
        let g = lead_of(&F::Generic, "a/del.txt", "del.txt", None).unwrap();
        assert_eq!((g.package.as_str(), g.version.as_str()), ("a", "del.txt"));
        assert_eq!(g.delete_path, "a/del.txt");
        let n = lead_of(&F::Npm, "@s/pkg/-/pkg-1.2.0.tgz", "", None).unwrap();
        assert_eq!(
            (n.package.as_str(), n.version.as_str()),
            ("@s/pkg", "1.2.0")
        );
        assert!(lead_of(&F::Npm, "pkg/package.json", "pkg", None).is_none());
        let m = lead_of(&F::Maven, "org/ex/lib/1.0/lib-1.0.pom", "lib", Some("1.0")).unwrap();
        assert_eq!(
            (m.package.as_str(), m.version.as_str()),
            ("org/ex/lib", "1.0")
        );
        assert_eq!(m.delete_path, "org/ex/lib/1.0");
        assert_eq!(m.rank, 3);
        assert!(lead_of(&F::Maven, "org/ex/lib/1.0/lib-1.0.pom.sha1", "", None).is_none());
        assert!(lead_of(&F::Maven, "org/ex/lib/maven-metadata.xml", "", None).is_none());
        let p = lead_of(&F::Pypi, "x/x-1.0.tar.gz", "x", Some("1.0")).unwrap();
        assert_eq!((p.package.as_str(), p.version.as_str()), ("x", "1.0"));
    }

    fn file(path: &str, created: DateTime<Utc>) -> FileRow {
        FileRow {
            path: path.into(),
            name: String::new(),
            version: None,
            size: 10,
            created,
            last_downloaded: None,
        }
    }

    #[test]
    fn maven_files_group_into_one_version_led_by_the_pom() {
        let mut props = HashMap::new();
        props.insert(
            "g/a/1/a-1.pom".to_string(),
            Props::from([("k".to_string(), vec!["v".to_string()])]),
        );
        let files = vec![
            file("g/a/1/a-1.jar", t(5)),
            file("g/a/1/a-1.pom", t(3)),
            file("g/a/1/a-1.pom.sha1", t(3)),
            file("g/a/2/a-2.jar", t(1)),
        ];
        let c = file_candidates("r", &RepositoryFormat::Maven, files, &props);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].lead_path, "g/a/1/a-1.pom");
        assert_eq!(c[0].delete_paths, vec!["g/a/1"]);
        assert_eq!(c[0].size, 20);
        assert_eq!(c[0].properties["k"], vec!["v"]);
        assert!(c[0].created < t(4));
        assert_eq!(c[1].lead_path, "g/a/2/a-2.jar");
    }

    #[test]
    fn generic_files_are_each_a_version() {
        let files = vec![file("a/del.txt", t(1)), file("b/keep.txt", t(1))];
        let c = file_candidates("r", &RepositoryFormat::Generic, files, &HashMap::new());
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].full_path(), "r/a/del.txt");
    }

    #[test]
    fn property_conditions_and_excluded_wins() {
        let now = Utc::now();
        let del = cand("a", "del.txt", t(1), &[("afcmark", "del")]);
        let keep = cand("b", "keep.txt", t(1), &[]);
        let c = crit(json!({"includedProperties":{"afcmark":["del"]}}));
        let got = select(&c, now, vec![del.clone(), keep.clone()]);
        assert_eq!(got, vec![del.clone()]);
        // REQ-AF-CLEANUP-007: excludedProperties wins
        let both = cand(
            "a",
            "f.txt",
            t(1),
            &[("afcmark", "del"), ("afckeep", "yes")],
        );
        let c = crit(json!({"includedProperties":{"afcmark":["del"]},
                            "excludedProperties":{"afckeep":["yes"]}}));
        assert!(select(&c, now, vec![both.clone()]).is_empty());
        // and conditions AND: properties match, age does not
        let c = crit(json!({"includedProperties":{"afcmark":["del"]},"createdBeforeInDays":3650}));
        assert!(select(&c, now, vec![both]).is_empty());
        // a value outside the list does not match
        let c = crit(json!({"includedProperties":{"afcmark":["other"]}}));
        assert!(select(&c, now, vec![del]).is_empty());
    }

    #[test]
    fn time_conditions() {
        let now = Utc::now();
        let old = cand("p", "1", t(40), &[]);
        let new = cand("p", "2", t(5), &[]);
        let c = crit(json!({"createdBeforeInDays":30}));
        assert_eq!(
            select(&c, now, vec![old.clone(), new.clone()]),
            vec![old.clone()]
        );
        // never downloaded counts as created
        let c = crit(json!({"lastDownloadedBeforeInDays":30}));
        assert_eq!(select(&c, now, vec![old.clone(), new]), vec![old.clone()]);
        let mut fresh = old.clone();
        fresh.last_downloaded = Some(t(1));
        assert!(select(&c, now, vec![fresh]).is_empty());
        // 0 is no condition
        let c = crit(json!({"createdBeforeInDays":0}));
        assert_eq!(select(&c, now, vec![old.clone()]).len(), 1);
    }

    #[test]
    fn package_and_version_globs() {
        let now = Utc::now();
        let a = cand("foo", "1.0", t(1), &[]);
        let b = cand("bar", "2.0-SNAPSHOT", t(1), &[]);
        let c = crit(json!({"includedPackages":["**"],"excludedPackages":["foo"]}));
        assert_eq!(select(&c, now, vec![a.clone(), b.clone()]), vec![b.clone()]);
        let c = crit(json!({"includedPackageVersions":["*SNAPSHOT"]}));
        assert_eq!(select(&c, now, vec![a.clone(), b.clone()]), vec![b.clone()]);
        let c = crit(json!({"excludedPackageVersions":["*SNAPSHOT"]}));
        assert_eq!(select(&c, now, vec![a.clone(), b]), vec![a]);
    }

    #[test]
    fn keep_last_n_keeps_the_newest_per_package() {
        let now = Utc::now();
        let v = |p: &str, n: &str, d| cand(p, n, t(d), &[]);
        let c = crit(json!({"keepLastNVersions":2}));
        let got = select(
            &c,
            now,
            vec![
                v("a", "1", 3),
                v("a", "2", 2),
                v("a", "3", 1),
                v("b", "1", 9),
            ],
        );
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].package.as_str(), got[0].version.as_str()),
            ("a", "1")
        );
    }

    fn digest(c: char) -> String {
        format!("sha256:{}", c.to_string().repeat(64))
    }

    const LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
    const MAN: &str = "application/vnd.docker.distribution.manifest.v2+json";

    /// REQ-AF-CLEANUP-022: tags v1/v2 are two-platform lists, v3 a single
    /// manifest; keep-last-1 selects the two lists and their four platform
    /// manifests, and keeps v3.
    #[test]
    fn docker_lists_count_platform_manifests_as_versions() {
        let tag = |tag: &str, d: String, ct: &str, ago: i64| TagEntry {
            image: "img".into(),
            tag: tag.into(),
            digest: d,
            content_type: ct.into(),
            created: Utc::now() - Duration::seconds(ago),
        };
        let child = |p: String, c: String, ago: i64| ChildEntry {
            parent_digest: p,
            child_digest: c,
            created: Utc::now() - Duration::seconds(ago),
        };
        let tags = vec![
            tag("v1", digest('1'), LIST, 50),
            tag("v2", digest('2'), LIST, 30),
            tag("v3", digest('3'), MAN, 10),
            // a platform manifest pushed by digest also has a tag row
            tag(&digest('a'), digest('a'), MAN, 60),
        ];
        let children = vec![
            child(digest('1'), digest('a'), 60),
            child(digest('1'), digest('b'), 55),
            child(digest('2'), digest('c'), 40),
            child(digest('2'), digest('d'), 35),
        ];
        let all = docker_candidates("r", tags, &children, &HashMap::new());
        assert_eq!(all.len(), 7, "{all:#?}");
        let c =
            crit(json!({"packageTypes":["docker"],"keepLastNVersions":1,"createdBeforeInDays":0}));
        let got = select(&c, Utc::now(), all);
        let mut paths: Vec<_> = got.iter().map(Candidate::full_path).collect();
        paths.sort();
        assert_eq!(paths.len(), 6);
        assert!(paths.contains(&"r/img/v1/list.manifest.json".to_string()));
        assert!(paths.contains(&"r/img/v2/list.manifest.json".to_string()));
        assert!(paths.contains(&format!("r/img/{}/manifest.json", digest('d'))));
        assert!(!paths.iter().any(|p| p.contains("/v3/")));
        let v1 = got.iter().find(|c| c.version == "v1").unwrap();
        assert_eq!(v1.delete_paths, vec!["img/v1"]);
    }
}
