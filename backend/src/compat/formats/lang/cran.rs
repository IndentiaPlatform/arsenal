//! CRAN (plan L11): the R API `$AF/api/cran/<key>/...` and the indexing of
//! source packages deployed into a local repository.
//!
//! A source tarball stored at Artifactory's layout
//! `src/contrib/<pkg>_<ver>.tar.gz` (a path deploy, or `POST sources`, which
//! deploys there) is indexed from its own `DESCRIPTION` ([`CranHooks`]): the
//! row gets the package name, version and native `cran` metadata. Only the
//! newest version of a package stays in `src/contrib/`; the older ones move
//! to `src/contrib/Archive/<pkg>/<ver>/`. Then `src/contrib/PACKAGES` and
//! `PACKAGES.gz` are rewritten as generated files. A tarball anywhere else
//! stays a plain file.
//!
//! For hosted repositories this module also serves `src/contrib/...` reads
//! and deploys through the content path (so the API and the repository
//! agree), answers `GET move-archives`, and `POST sources`. Remotes and
//! virtuals are native.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::io::Read;

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;

use super::{content_uri, deploy_bytes, readable, stored, upload_bytes};

/// The largest source package `POST sources` accepts.
const MAX_PACKAGE: usize = 512 << 20;

/// The largest `DESCRIPTION` read from a tarball.
const MAX_DESCRIPTION: u64 = 1 << 20;

/// The source folder of a CRAN repository.
const CONTRIB: &str = "src/contrib";

/// The `DESCRIPTION` fields `PACKAGES` carries, in CRAN's order.
const INDEX_FIELDS: &[&str] = &[
    "Package",
    "Version",
    "Priority",
    "Depends",
    "Imports",
    "LinkingTo",
    "Suggests",
    "Enhances",
    "License",
    "License_is_FOSS",
    "License_restricts_use",
    "OS_type",
    "Archs",
    "NeedsCompilation",
];

/// A CRAN API operation this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `POST|PUT sources`: deploy a source package at its layout.
    Sources,
    /// `GET move-archives`: archive every superseded version.
    MoveArchives,
    /// `GET|HEAD|PUT src/contrib/<rest>`: the stored item.
    Contrib(String),
    /// `POST binaries?distribution=<d>&rVersion=<rv>`: deploy a binary
    /// package at `bin/<d>/contrib/<rv>/`.
    Binaries,
}

/// The folder of the binary packages of a distribution and R version.
pub fn binary_dir(distribution: &str, r_version: &str) -> Option<String> {
    let ok = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    };
    (ok(distribution) && ok(r_version)).then(|| format!("bin/{distribution}/contrib/{r_version}"))
}

/// `bin/<d>/contrib/<rv>/<pkg>_<ver>.tgz` → `(folder, pkg, ver)`; `None` for
/// any other path.
pub fn binary_layout(path: &str) -> Option<(&str, &str, &str)> {
    let path = path.trim_start_matches('/');
    let (dir, file) = path.rsplit_once('/')?;
    let parts: Vec<&str> = dir.split('/').collect();
    let ["bin", distribution, "contrib", r_version] = parts.as_slice() else {
        return None;
    };
    binary_dir(distribution, r_version)?;
    let (name, version) = file.strip_suffix(".tgz")?.split_once('_')?;
    (valid_name(name) && valid_version(version)).then_some((dir, name, version))
}

/// A query parameter, percent-decoded.
fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    query?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == name).then(|| {
            urlencoding::decode(v)
                .map(|s| s.into_owned())
                .unwrap_or_default()
        })
    })
}

/// The operation of `<method> <rest>`, `None` for what the native handler
/// serves unchanged.
pub fn parse(method: &Method, rest: &str) -> Option<Op> {
    let trimmed = rest.trim_matches('/');
    match (method, trimmed) {
        (&Method::POST | &Method::PUT, "sources") => Some(Op::Sources),
        (&Method::POST | &Method::PUT, "binaries") => Some(Op::Binaries),
        (&Method::GET | &Method::HEAD | &Method::POST, "move-archives") => Some(Op::MoveArchives),
        (&Method::GET | &Method::HEAD | &Method::PUT, r) => r
            .strip_prefix("src/contrib/")
            .filter(|p| !p.is_empty() && !p.split('/').any(|s| s.is_empty() || s == ".."))
            .map(|p| Op::Contrib(format!("{CONTRIB}/{p}"))),
        _ => None,
    }
}

/// A CRAN package name: letters, digits and `.`, starting with a letter,
/// not ending in `.`.
pub fn valid_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && !name.ends_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
}

/// A CRAN version: at least two non-negative integers separated by `.` or
/// `-`.
pub fn valid_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split(['.', '-']).collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Compare two CRAN versions numerically, component by component.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let nums = |v: &str| -> Vec<u64> {
        v.split(['.', '-'])
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    nums(a).cmp(&nums(b))
}

/// `src/contrib/<pkg>_<ver>.tar.gz` → `(pkg, ver)`; `None` for any other
/// path (subfolders, `Archive/`, other names).
pub fn layout(path: &str) -> Option<(&str, &str)> {
    let file = path
        .trim_start_matches('/')
        .strip_prefix(CONTRIB)?
        .strip_prefix('/')?;
    let (name, version) = file.strip_suffix(".tar.gz")?.split_once('_')?;
    (!file.contains('/') && valid_name(name) && valid_version(version)).then_some((name, version))
}

/// Where version `ver` of `pkg` is stored while it is current.
pub fn package_path(name: &str, version: &str) -> String {
    format!("{CONTRIB}/{name}_{version}.tar.gz")
}

/// Where a superseded version is archived.
pub fn archive_path(name: &str, version: &str) -> String {
    format!("{CONTRIB}/Archive/{name}/{version}/{name}_{version}.tar.gz")
}

/// Parse a Debian-control-style `DESCRIPTION`: continuation lines are
/// folded into their field with single spaces.
pub fn parse_description(text: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.trim().is_empty() {
            if !fields.is_empty() {
                break;
            }
            continue;
        }
        if line.starts_with([' ', '\t']) {
            if let Some(v) = current.as_ref().and_then(|k| fields.get_mut(k)) {
                let v: &mut String = v;
                if !v.is_empty() {
                    v.push(' ');
                }
                v.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim().to_string();
            fields.insert(k.clone(), v.trim().to_string());
            current = Some(k);
        }
    }
    fields
}

/// The `DESCRIPTION` of a source tarball (`<pkg>/DESCRIPTION`).
pub fn description_of(bytes: &[u8]) -> Option<BTreeMap<String, String>> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    for entry in archive.entries().ok()? {
        let entry = entry.ok()?;
        let path = entry.path().ok()?.to_string_lossy().into_owned();
        let parts: Vec<&str> = path
            .trim_start_matches("./")
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() == 2 && parts[1] == "DESCRIPTION" {
            let mut text = String::new();
            entry.take(MAX_DESCRIPTION).read_to_string(&mut text).ok()?;
            let fields = parse_description(&text);
            return (fields.contains_key("Package") && fields.contains_key("Version"))
                .then_some(fields);
        }
    }
    None
}

async fn parsed(bytes: &Bytes) -> Option<BTreeMap<String, String>> {
    let bytes = bytes.clone();
    tokio::task::spawn_blocking(move || description_of(&bytes))
        .await
        .ok()
        .flatten()
}

/// One current package of the index.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub description: BTreeMap<String, String>,
    pub md5: String,
}

/// `src/contrib/PACKAGES`: one DCF record per current package.
pub fn packages_doc(entries: &[Entry]) -> String {
    let mut out = String::new();
    for e in entries {
        for field in INDEX_FIELDS {
            if let Some(v) = e.description.get(*field).filter(|v| !v.is_empty()) {
                out.push_str(&format!("{field}: {v}\n"));
            }
        }
        if !e.md5.is_empty() {
            out.push_str(&format!("MD5sum: {}\n", e.md5));
        }
        out.push('\n');
    }
    out
}

fn gzip(data: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).map_err(|e| e.to_string())?;
    enc.finish().map_err(|e| e.to_string())
}

fn md5_hex(data: &[u8]) -> String {
    use md5::{Digest, Md5};
    hex::encode(Md5::digest(data))
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

// ------------------------------------------------------------------ serve ----

/// Answer a CRAN request this module owns; `Err` hands it to the native
/// handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(op) = parse(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "cran" && hosted(&r.rclass))
    else {
        return Err(Box::new(request));
    };
    Ok(match op {
        Op::Contrib(path) => stored(request, &content_uri(key, &path)).await,
        Op::Sources => sources(&repo, request).await,
        Op::Binaries => binaries(&repo, request).await,
        Op::MoveArchives => {
            if let Err(resp) = readable(request.headers(), key).await {
                return Ok(resp);
            }
            match archive_all(state, &repo).await {
                Ok(()) => (StatusCode::OK, "Archives moved").into_response(),
                Err(e) => {
                    tracing::warn!(error = %e, key, "CRAN archives not moved");
                    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response()
                }
            }
        }
    })
}

/// `POST sources`: deploy the tarball at `src/contrib/<pkg>_<ver>.tar.gz`
/// with the caller's credentials; the deploy hook indexes it.
async fn sources(repo: &FmtRepo, request: Request) -> Response {
    let headers = request.headers().clone();
    let bytes = match upload_bytes(request, None, MAX_PACKAGE).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(desc) = parsed(&bytes).await else {
        return ArtifactoryError::bad_request("The package has no valid DESCRIPTION")
            .into_response();
    };
    let (name, version) = (&desc["Package"], &desc["Version"]);
    if !valid_name(name) || !valid_version(version) {
        return ArtifactoryError::bad_request("Invalid package name or version").into_response();
    }
    let path = package_path(name, version);
    if let Err(resp) = deploy_bytes(&headers, &repo.key, &path, bytes).await {
        return resp;
    }
    (
        StatusCode::CREATED,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "repo": repo.key, "path": path }).to_string(),
    )
        .into_response()
}

/// `POST binaries`: deploy a binary package (its `DESCRIPTION` carries
/// `Built:`) at `bin/<d>/contrib/<rv>/<pkg>_<ver>.tgz`; the deploy hook
/// indexes that folder.
async fn binaries(repo: &FmtRepo, request: Request) -> Response {
    let query = request.uri().query().map(str::to_string);
    let Some(dir) = binary_dir(
        &query_param(query.as_deref(), "distribution").unwrap_or_default(),
        &query_param(query.as_deref(), "rVersion").unwrap_or_default(),
    ) else {
        return ArtifactoryError::bad_request(
            "The distribution and rVersion query parameters are required",
        )
        .into_response();
    };
    let headers = request.headers().clone();
    let bytes = match upload_bytes(request, None, MAX_PACKAGE).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let desc = match parsed(&bytes).await {
        Some(d) if d.contains_key("Built") => d,
        _ => {
            return ArtifactoryError::bad_request("Failed to extract CRAN metadata").into_response()
        }
    };
    let (name, version) = (&desc["Package"], &desc["Version"]);
    if !valid_name(name) || !valid_version(version) {
        return ArtifactoryError::bad_request("Invalid package name or version").into_response();
    }
    let path = format!("{dir}/{name}_{version}.tgz");
    if let Err(resp) = deploy_bytes(&headers, &repo.key, &path, bytes).await {
        return resp;
    }
    (
        StatusCode::CREATED,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "repo": repo.key, "path": path }).to_string(),
    )
        .into_response()
}

// ------------------------------------------------------------------ hooks ----

/// Index the binary package stored at `path` and rewrite the `PACKAGES` of
/// its folder. `Ok(false)` for anything that is not a binary package there.
async fn index_binary(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some((dir, file_name, _)) = binary_layout(path) else {
        return Ok(false);
    };
    if !hosted(&repo.rclass) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        tracing::debug!(key = %repo.key, path, "CRAN index: nothing stored at the path");
        return Ok(false);
    };
    let Some(desc) = parsed(&bytes).await else {
        tracing::debug!(key = %repo.key, path, len = bytes.len(), "CRAN index: no DESCRIPTION in the tarball");
        return Ok(false);
    };
    let (name, version) = (desc["Package"].clone(), desc["Version"].clone());
    if name != file_name {
        tracing::debug!(key = %repo.key, path, package = %name, "CRAN index: Package differs from the file name");
        return Ok(false);
    }
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&name)
    .bind(&version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let metadata = json!({
        "name": name,
        "version": version,
        "filename": store::file_name(path),
        "is_binary": true,
        "depends": desc.get("Depends"),
        "description": desc,
        "md5": md5_hex(&bytes),
    });
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'cran', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET format = 'cran', metadata = $2",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    write_binary_index(state, repo, dir).await?;
    Ok(true)
}

/// Rewrite `PACKAGES` and `PACKAGES.gz` of the binary folder `dir`.
async fn write_binary_index(state: &SharedState, repo: &FmtRepo, dir: &str) -> Result<(), String> {
    let rows: Vec<(String, String, Option<String>, Value)> = arsenal_store::query_as(
        "SELECT a.path, a.name, a.version, m.metadata \
         FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND m.format = 'cran' \
           AND a.path LIKE $2 ESCAPE '\\' \
         ORDER BY lower(a.name), a.name, a.path",
    )
    .bind(repo.id)
    .bind(format!(
        "{}/%",
        crate::api::handlers::escape_like_literal(dir)
    ))
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let entries: Vec<Entry> = rows
        .into_iter()
        .filter(|(path, ..)| binary_layout(path).is_some_and(|(d, ..)| d == dir))
        .filter_map(|(_, name, version, meta)| Some(entry_of(name, version?, &meta)))
        .collect();
    write_packages(state, repo, dir, &entries).await
}

/// The index entry of an indexed package row.
fn entry_of(name: String, version: String, meta: &Value) -> Entry {
    let mut description: BTreeMap<String, String> = meta
        .get("description")
        .and_then(|d| serde_json::from_value(d.clone()).ok())
        .unwrap_or_default();
    description.insert("Package".into(), name);
    description.insert("Version".into(), version);
    Entry {
        description,
        md5: meta
            .get("md5")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    }
}

/// Write `<dir>/PACKAGES` and `<dir>/PACKAGES.gz` as generated files.
async fn write_packages(
    state: &SharedState,
    repo: &FmtRepo,
    dir: &str,
    entries: &[Entry],
) -> Result<(), String> {
    let doc = packages_doc(entries);
    let gz = gzip(doc.as_bytes())?;
    store::write(
        state,
        &repo.key,
        &format!("{dir}/PACKAGES"),
        Bytes::from(doc),
        "text/plain",
    )
    .await?;
    store::write(
        state,
        &repo.key,
        &format!("{dir}/PACKAGES.gz"),
        Bytes::from(gz),
        "application/x-gzip",
    )
    .await
}

/// Index the tarball stored at `path` from its `DESCRIPTION`, archive the
/// superseded versions and rewrite `PACKAGES`. `Ok(false)` for anything that
/// is not a source package at the layout.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some((file_name, _)) = layout(path) else {
        return Ok(false);
    };
    if !hosted(&repo.rclass) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        tracing::debug!(key = %repo.key, path, "CRAN index: nothing stored at the path");
        return Ok(false);
    };
    let Some(desc) = parsed(&bytes).await else {
        tracing::debug!(key = %repo.key, path, len = bytes.len(), "CRAN index: no DESCRIPTION in the tarball");
        return Ok(false);
    };
    let (name, version) = (desc["Package"].clone(), desc["Version"].clone());
    if name != file_name {
        tracing::debug!(key = %repo.key, path, package = %name, "CRAN index: Package differs from the file name");
        return Ok(false);
    }
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&name)
    .bind(&version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let metadata = json!({
        "name": name,
        "version": version,
        "filename": store::file_name(path),
        "is_binary": false,
        "depends": desc.get("Depends"),
        "description": desc,
        "md5": md5_hex(&bytes),
    });
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'cran', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET format = 'cran', metadata = $2",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    archive_superseded(state, repo, &name).await?;
    write_index(state, repo).await?;
    tracing::debug!(key = %repo.key, path, package = %name, version = %version, "CRAN index: PACKAGES rewritten");
    Ok(true)
}

/// The indexed current packages: `(path, name, version, metadata)` of each
/// row directly in `src/contrib/`.
async fn current(
    state: &SharedState,
    repo_id: Uuid,
    name: Option<&str>,
) -> Result<Vec<(String, String, String, Value)>, String> {
    let rows: Vec<(String, String, Option<String>, Value)> = arsenal_store::query_as(
        "SELECT a.path, a.name, a.version, m.metadata \
         FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND m.format = 'cran' \
           AND a.path LIKE 'src/contrib/%' AND ($2::text IS NULL OR a.name = $2) \
         ORDER BY lower(a.name), a.name, a.path",
    )
    .bind(repo_id)
    .bind(name)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter(|(path, ..)| layout(path).is_some())
        .filter_map(|(path, name, version, meta)| Some((path, name, version?, meta)))
        .collect())
}

/// The versions of a package to archive: all but the newest.
pub fn superseded(versions: &[String]) -> Vec<&str> {
    let Some(newest) = versions
        .iter()
        .max_by(|a, b| compare_versions(a, b).then_with(|| a.cmp(b)))
    else {
        return Vec::new();
    };
    versions
        .iter()
        .filter(|v| *v != newest)
        .map(String::as_str)
        .collect()
}

/// Move every version of `name` but the newest to `Archive/`.
async fn archive_superseded(state: &SharedState, repo: &FmtRepo, name: &str) -> Result<(), String> {
    let rows = current(state, repo.id, Some(name)).await?;
    let versions: Vec<String> = rows.iter().map(|(_, _, v, _)| v.clone()).collect();
    for old in superseded(&versions) {
        let Some((path, ..)) = rows.iter().find(|(_, _, v, _)| v == old) else {
            continue;
        };
        let Some(bytes) = store::read(state, &repo.key, path).await? else {
            continue;
        };
        store::put(
            state,
            &repo.key,
            &archive_path(name, old),
            bytes,
            "application/x-gzip",
        )
        .await?;
        store::remove(state, &repo.key, path).await?;
    }
    Ok(())
}

/// `move-archives`: archive the superseded versions of every package.
async fn archive_all(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let rows = current(state, repo.id, None).await?;
    let mut names: Vec<&str> = rows.iter().map(|(_, n, ..)| n.as_str()).collect();
    names.dedup();
    for name in names {
        archive_superseded(state, repo, name).await?;
    }
    write_index(state, repo).await
}

/// Rewrite `src/contrib/PACKAGES` and `PACKAGES.gz` from the current
/// packages.
async fn write_index(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let entries: Vec<Entry> = current(state, repo.id, None)
        .await?
        .into_iter()
        .map(|(_, name, version, meta)| entry_of(name, version, &meta))
        .collect();
    write_packages(state, repo, CONTRIB, &entries).await
}

/// Whether deleting `path` can change the index.
pub fn touches_index(path: &str) -> bool {
    let path = path.trim_matches('/');
    path.is_empty()
        || path == "src"
        || path == CONTRIB
        || (path.starts_with("src/contrib/") && layout(path).is_some())
}

/// Hooks of `cran` repositories.
pub struct CranHooks;

#[async_trait]
impl FormatHooks for CranHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if binary_layout(path).is_some() {
            if let Err(e) = index_binary(state, repo, path).await {
                tracing::warn!(error = %e, key = %repo.key, path, "CRAN binary not indexed");
            }
            return;
        }
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "CRAN package not indexed");
        }
    }

    async fn after_delete(&self, state: &SharedState, repo: &FmtRepo, path: &str) {
        if let Some((dir, ..)) = binary_layout(path).filter(|_| hosted(&repo.rclass)) {
            if let Err(e) = write_binary_index(state, repo, dir).await {
                tracing::warn!(error = %e, key = %repo.key, path, "CRAN binary index not rewritten");
            }
            return;
        }
        if !hosted(&repo.rclass) || !touches_index(path) {
            return;
        }
        if let Err(e) = write_index(state, repo).await {
            tracing::warn!(error = %e, key = %repo.key, path, "CRAN index not rewritten");
        }
    }

    /// Index every source package at the layout that has no CRAN metadata
    /// yet, then archive and rewrite the index.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        if !hosted(&repo.rclass) {
            return Ok(());
        }
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.path LIKE 'src/contrib/%.tar.gz' \
               AND a.is_deleted = false AND (m.artifact_id IS NULL OR m.format <> 'cran')",
        )
        .bind(repo.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for path in paths.iter().filter(|p| layout(p).is_some()) {
            index_stored(state, repo, path).await?;
        }
        archive_all(state, repo).await
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations() {
        assert_eq!(parse(&Method::POST, "sources"), Some(Op::Sources));
        assert_eq!(parse(&Method::PUT, "sources/"), Some(Op::Sources));
        assert_eq!(parse(&Method::GET, "sources"), None);
        assert_eq!(parse(&Method::GET, "move-archives"), Some(Op::MoveArchives));
        assert_eq!(
            parse(&Method::GET, "src/contrib/PACKAGES"),
            Some(Op::Contrib("src/contrib/PACKAGES".into()))
        );
        assert_eq!(
            parse(&Method::PUT, "src/contrib/a_1.0.tar.gz"),
            Some(Op::Contrib("src/contrib/a_1.0.tar.gz".into()))
        );
        assert_eq!(parse(&Method::GET, "src/contrib/../x"), None);
        assert_eq!(parse(&Method::GET, "src/contrib/"), None);
        assert_eq!(parse(&Method::DELETE, "src/contrib/x"), None);
        assert_eq!(
            parse(&Method::GET, "bin/windows/contrib/4.3/PACKAGES"),
            None
        );
    }

    #[test]
    fn names_and_versions() {
        assert!(valid_name("data.table"));
        assert!(valid_name("epcran1"));
        assert!(!valid_name("1ab"));
        assert!(!valid_name("ab."));
        assert!(!valid_name("a_b"));
        assert!(valid_version("0.1.0"));
        assert!(valid_version("1.2-3"));
        assert!(!valid_version("1"));
        assert!(!valid_version("1.a"));
        assert!(!valid_version("1..2"));
        assert_eq!(compare_versions("0.10.0", "0.9.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.2-3", "1.2.3"), Ordering::Equal);
        assert_eq!(compare_versions("1.2", "1.2.1"), Ordering::Less);
    }

    #[test]
    fn only_the_contrib_layout_is_indexed() {
        assert_eq!(layout("src/contrib/ep_0.1.0.tar.gz"), Some(("ep", "0.1.0")));
        assert_eq!(
            layout("/src/contrib/a.b_1.0-2.tar.gz"),
            Some(("a.b", "1.0-2"))
        );
        assert_eq!(layout("misc/ep_0.3.0.tar.gz"), None);
        assert_eq!(layout("src/contrib/Archive/ep/0.1.0/ep_0.1.0.tar.gz"), None);
        assert_eq!(layout("src/contrib/ep-0.1.0.tar.gz"), None);
        assert_eq!(layout("src/contrib/ep_0.1.0.zip"), None);
        assert_eq!(layout("src/contrib/PACKAGES"), None);
        assert_eq!(package_path("ep", "1.0"), "src/contrib/ep_1.0.tar.gz");
        assert_eq!(
            archive_path("ep", "0.1.0"),
            "src/contrib/Archive/ep/0.1.0/ep_0.1.0.tar.gz"
        );
    }

    #[test]
    fn descriptions_fold_continuation_lines() {
        let d = parse_description(
            "Package: ep\nVersion: 0.1.0\nImports: a,\n    b (>= 1.0)\nTitle: x\n\nIgnored: y\n",
        );
        assert_eq!(d["Package"], "ep");
        assert_eq!(d["Imports"], "a, b (>= 1.0)");
        assert!(!d.contains_key("Ignored"));
    }

    fn tarball(files: &[(&str, &str)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, body) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            builder.append_data(&mut h, path, body.as_bytes()).unwrap();
        }
        gzip(&builder.into_inner().unwrap()).unwrap()
    }

    #[test]
    fn the_description_comes_from_the_package_folder() {
        let t = tarball(&[
            ("ep/R/f.R", "f <- 1"),
            (
                "ep/DESCRIPTION",
                "Package: ep\nVersion: 0.2.0\nLicense: MIT\n",
            ),
        ]);
        let d = description_of(&t).unwrap();
        assert_eq!(d["Version"], "0.2.0");
        assert!(description_of(&tarball(&[(
            "ep/x/DESCRIPTION",
            "Package: a\nVersion: 1.0\n"
        )]))
        .is_none());
        assert!(description_of(&tarball(&[("ep/DESCRIPTION", "Title: x\n")])).is_none());
        assert!(description_of(b"not gzip").is_none());
    }

    #[test]
    fn packages_lists_index_fields_and_md5() {
        let mut description = BTreeMap::new();
        for (k, v) in [
            ("Package", "ep"),
            ("Version", "0.1.0"),
            ("Title", "x"),
            ("License", "MIT"),
            ("Imports", ""),
        ] {
            description.insert(k.to_string(), v.to_string());
        }
        let doc = packages_doc(&[Entry {
            description,
            md5: "abc".into(),
        }]);
        assert_eq!(
            doc,
            "Package: ep\nVersion: 0.1.0\nLicense: MIT\nMD5sum: abc\n\n"
        );
        assert_eq!(packages_doc(&[]), "");
    }

    #[test]
    fn only_the_newest_version_stays() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(superseded(&v(&["0.1.0", "0.2.0"])), vec!["0.1.0"]);
        assert_eq!(
            superseded(&v(&["0.10.0", "0.9.0", "0.2.0"])),
            vec!["0.9.0", "0.2.0"]
        );
        assert!(superseded(&v(&["1.0"])).is_empty());
        assert!(superseded(&[]).is_empty());
    }

    #[test]
    fn deletes_that_touch_the_index() {
        assert!(touches_index(""));
        assert!(touches_index("src/contrib"));
        assert!(touches_index("src/contrib/ep_0.1.0.tar.gz"));
        assert!(!touches_index("src/contrib/PACKAGES"));
        assert!(!touches_index("misc/ep_0.1.0.tar.gz"));
    }

    #[test]
    fn md5_and_gzip_helpers() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        let gz = gzip(b"hello").unwrap();
        let mut out = String::new();
        flate2::read::GzDecoder::new(&gz[..])
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "hello");
    }
}
