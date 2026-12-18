//! Conda repositories under `/repository/<r>/` as Nexus serves them (N7.5,
//! REQ-NEXUS-FMT-B-031, 032, 043, 067..069).
//!
//! Every conda path is answered here; the native `/conda` mount is not used.
//!
//! - `PUT <subdir>/<name>-<version>-<build>.(tar.bz2|conda)` (hosted) stores
//!   the package with its `info/index.json` (write policy applies) → `201`.
//!   Another file name → `404`; a `.conda` that is no zip → `400` text. An
//!   upload below a deeper path is acknowledged with `201` and not kept.
//! - `<subdir>/repodata.json` (`.bz2`) and `channeldata.json` are rendered
//!   from the rows; `index.html` pages list the channel; `rss.xml` and
//!   `repodata2.json` → `404`. `DELETE <subdir>/<file>` → `204`/`404`.
//! - A proxy passes every path of the upstream through the proxy cache
//!   (negative cache, stale-if-error; an uncached package with the upstream
//!   failing → `503`).
//! - A group merges its members' repodata (first member per file wins) and
//!   serves a package from the first member that has it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::Path;

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::browse_html::{self, Entry};
use super::nuget::repo_base;
use super::nuget_hosted::{store_bytes, StoredFile};

const FORMAT: &str = "conda";
const JSON: &str = "application/json";
const BZIP2: &str = "application/x-bzip2";
const ZIP: &str = "application/zip";
const HTML: &str = "text/html";
/// The largest package an upload reads.
const MAX_PACKAGE: usize = 1 << 30;
/// The largest upstream metadata document read.
const MAX_METADATA: usize = 256 << 20;
/// How deep groups of groups are followed.
const MAX_DEPTH: usize = 8;

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
    pub base_url: &'a str,
}

/// A package file name `<name>-<version>-<build>.<ext>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFile {
    pub file: String,
    pub name: String,
    pub version: String,
    pub build: String,
    /// `.conda` (v2) rather than `.tar.bz2`.
    pub v2: bool,
}

/// A conda path below the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CondaPath {
    /// `index.html` or the root itself.
    RootIndex,
    /// `channeldata.json`.
    Channeldata,
    /// `<subdir>/index.html` or `<subdir>/`.
    SubdirIndex(String),
    /// `<subdir>/repodata.json`, `bz2` for `.json.bz2`.
    Repodata { subdir: String, bz2: bool },
    /// `<subdir>/<package file>`.
    Package { subdir: String, pkg: PackageFile },
    /// Any other path (`rss.xml`, deeper paths, other files).
    Other(String),
}

fn subdir_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Parses a package file name, `None` when it is not one.
pub fn package_file(file: &str) -> Option<PackageFile> {
    let (stem, v2) = match file.strip_suffix(".tar.bz2") {
        Some(s) => (s, false),
        None => (file.strip_suffix(".conda")?, true),
    };
    let mut parts = stem.rsplitn(3, '-');
    let build = parts.next()?;
    let version = parts.next()?;
    let name = parts.next()?;
    if [name, version, build].iter().any(|p| p.is_empty()) || file.contains('/') {
        return None;
    }
    Some(PackageFile {
        file: file.to_string(),
        name: name.to_string(),
        version: version.to_string(),
        build: build.to_string(),
        v2,
    })
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(path: &str) -> CondaPath {
    let trimmed = path.trim_start_matches('/');
    let segs: Vec<&str> = trimmed.split('/').collect();
    match segs.as_slice() {
        [""] | ["index.html"] => CondaPath::RootIndex,
        ["channeldata.json"] => CondaPath::Channeldata,
        [s, f] if subdir_ok(s) => match *f {
            "" | "index.html" => CondaPath::SubdirIndex(s.to_string()),
            "repodata.json" => CondaPath::Repodata {
                subdir: s.to_string(),
                bz2: false,
            },
            "repodata.json.bz2" => CondaPath::Repodata {
                subdir: s.to_string(),
                bz2: true,
            },
            _ => match package_file(f) {
                Some(pkg) => CondaPath::Package {
                    subdir: s.to_string(),
                    pkg,
                },
                None => CondaPath::Other(trimmed.to_string()),
            },
        },
        _ => CondaPath::Other(trimmed.to_string()),
    }
}

/// Whether `path` names a package file below a deeper channel path
/// (`<a>/<b>/.../<file>`), which an upload acknowledges without keeping.
fn deeper_package(path: &str) -> bool {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    segs.len() > 2
        && segs[..segs.len() - 1].iter().all(|s| subdir_ok(s))
        && segs.last().and_then(|f| package_file(f)).is_some()
}

/// The media type the leading bytes of `body` show.
pub fn sniff(body: &[u8]) -> &'static str {
    if body.starts_with(b"PK\x03\x04") || body.starts_with(b"PK\x05\x06") {
        ZIP
    } else if body.starts_with(b"BZh") {
        BZIP2
    } else if body.starts_with(&[0x1f, 0x8b]) {
        "application/x-gzip"
    } else if body.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        "application/zstd"
    } else if std::str::from_utf8(&body[..body.len().min(512)]).is_ok() && !body.is_empty() {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

/// The `400` text of a `.conda` upload whose content is no zip.
pub fn not_zip_text(found: &str, file: &str) -> String {
    format!(
        "Invalid Conda .conda package content type: expected application/zip but got {found} for {file}"
    )
}

fn is_index(p: &Path) -> bool {
    p == Path::new("info/index.json") || p == Path::new("./info/index.json")
}

/// The `info/index.json` of a package, `None` when it cannot be read.
pub fn index_json(body: &[u8], v2: bool) -> Option<Value> {
    use crate::util::bounded_archive as ba;
    let raw = if v2 {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(body)).ok()?;
        ba::check_zip_entry_count(&zip).ok()?;
        let name = zip
            .file_names()
            .filter_map(Result::ok)
            .find(|n| n.starts_with("info-") && n.ends_with(".tar.zst"))?
            .to_string();
        let entry = zip.by_name(&name).ok()?;
        let mut inner = Vec::new();
        entry
            .take(MAX_METADATA as u64)
            .read_to_end(&mut inner)
            .ok()?;
        ba::read_metadata_from_tar_zst(&inner[..], is_index).ok()??
    } else {
        ba::read_metadata_from_tar_bz2(body, is_index).ok()??
    };
    serde_json::from_slice(&raw).ok()
}

/// The repodata entry of a stored package.
pub fn package_entry(
    pkg: &PackageFile,
    subdir: &str,
    index: Option<&Value>,
    md5: &str,
    sha256: &str,
    size: i64,
    timestamp: i64,
) -> Value {
    let mut entry = Map::new();
    if let Some(Value::Object(index)) = index {
        for (k, v) in index {
            entry.insert(k.clone(), v.clone());
        }
    }
    let defaults = [
        ("name", json!(pkg.name)),
        ("version", json!(pkg.version)),
        ("build", json!(pkg.build)),
        ("build_number", json!(0)),
        ("depends", json!([])),
    ];
    for (k, v) in defaults {
        entry.entry(k.to_string()).or_insert(v);
    }
    entry.insert("subdir".into(), json!(subdir));
    entry.insert("md5".into(), json!(md5));
    entry.insert("sha256".into(), json!(sha256));
    entry.insert("size".into(), json!(size));
    entry.insert("timestamp".into(), json!(timestamp));
    Value::Object(entry)
}

/// A `repodata.json` of `subdir` holding `packages` and `conda` (v2).
pub fn repodata(subdir: &str, packages: Map<String, Value>, conda: Map<String, Value>) -> Value {
    json!({
        "info": {"subdir": subdir},
        "packages": packages,
        "packages.conda": conda,
        "removed": [],
        "repodata_version": 1,
    })
}

/// Merges member repodata documents: the first member per file wins.
pub fn merge_repodata(subdir: &str, docs: &[Value]) -> Value {
    let mut packages = Map::new();
    let mut conda = Map::new();
    for doc in docs {
        for (key, out) in [("packages", &mut packages), ("packages.conda", &mut conda)] {
            if let Some(Value::Object(m)) = doc.get(key) {
                for (f, e) in m {
                    out.entry(f.clone()).or_insert_with(|| e.clone());
                }
            }
        }
    }
    repodata(subdir, packages, conda)
}

/// Orders conda versions by their dot/dash/underscore separated parts,
/// numeric parts numerically.
pub fn cmp_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |s: &str| -> Vec<String> { s.split(['.', '-', '_']).map(str::to_string).collect() };
    let (x, y) = (split(a), split(b));
    for (p, q) in x.iter().zip(y.iter()) {
        let ord = match (p.parse::<u64>(), q.parse::<u64>()) {
            (Ok(m), Ok(n)) => m.cmp(&n),
            _ => p.cmp(q),
        };
        if ord.is_ne() {
            return ord;
        }
    }
    x.len().cmp(&y.len())
}

/// `channeldata.json` from `(subdir, entry)` pairs: per package the
/// license and the highest version.
pub fn channeldata(entries: &[(String, Value)]) -> Value {
    let mut packages: BTreeMap<String, (String, Value)> = BTreeMap::new();
    let mut subdirs = BTreeSet::new();
    for (subdir, e) in entries {
        subdirs.insert(subdir.clone());
        let (Some(name), Some(version)) = (
            e.get("name").and_then(Value::as_str),
            e.get("version").and_then(Value::as_str),
        ) else {
            continue;
        };
        let license = e.get("license").cloned().unwrap_or(Value::Null);
        let newer = packages
            .get(name)
            .is_none_or(|(v, _)| cmp_versions(version, v).is_gt());
        if newer {
            packages.insert(name.to_string(), (version.to_string(), license));
        }
    }
    let packages: Map<String, Value> = packages
        .into_iter()
        .map(|(n, (v, l))| (n, json!({"license": l, "version": v})))
        .collect();
    json!({
        "channeldata_version": 1,
        "packages": packages,
        "subdirs": subdirs.into_iter().collect::<Vec<_>>(),
    })
}

fn bzip2_of(data: &[u8]) -> Vec<u8> {
    let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
    if enc.write_all(data).is_err() {
        return Vec::new();
    }
    enc.finish().unwrap_or_default()
}

// ---------------------------------------------------------------- answers ----

fn bytes_answer(status: StatusCode, body: Vec<u8>, ct: &str, head: bool) -> Response {
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(ct) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp
}

fn doc_answer(doc: &Value, bz2: bool, head: bool) -> Response {
    let text = crate::compat::nexus::json::to_pretty_string(doc).into_bytes();
    if bz2 {
        bytes_answer(StatusCode::OK, bzip2_of(&text), BZIP2, head)
    } else {
        bytes_answer(StatusCode::OK, text, JSON, head)
    }
}

fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp
}

fn not_found() -> Response {
    NexusError::html(StatusCode::NOT_FOUND).into_response()
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

fn package_type(pkg: &PackageFile) -> &'static str {
    if pkg.v2 {
        ZIP
    } else {
        BZIP2
    }
}

/// Answers every conda request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Response {
    let head = *method == Method::HEAD;
    let route = parse(path);
    match (method.clone(), ctx.repo.kind) {
        (Method::PUT, NexusType::Hosted) => match route {
            CondaPath::Package { subdir, pkg } => upload(ctx, &subdir, &pkg, request).await,
            CondaPath::Other(p) if deeper_package(&p) => empty(StatusCode::CREATED),
            _ => not_found(),
        },
        (Method::DELETE, NexusType::Hosted) => match route {
            CondaPath::Package { subdir, pkg } => delete(ctx, &subdir, &pkg).await,
            _ => not_found(),
        },
        (Method::GET | Method::HEAD, NexusType::Proxy) => proxy_read(ctx, &route, path, head).await,
        (Method::GET | Method::HEAD, _) => read(ctx, &route, head).await,
        _ => not_found(),
    }
}

/// A read on a hosted repository or a group.
async fn read(ctx: &Ctx<'_>, route: &CondaPath, head: bool) -> Response {
    let result = match route {
        CondaPath::Repodata { subdir, bz2 } => {
            match repodata_of(ctx.state, ctx.repo, subdir, 0).await {
                Ok(Some(doc)) => Ok(doc_answer(&doc, *bz2, head)),
                Ok(None) => Ok(not_found()),
                Err(r) => Err(r),
            }
        }
        CondaPath::Channeldata => match channel_entries(ctx.state, ctx.repo, 0).await {
            Ok(list) if !list.is_empty() || ctx.repo.kind == NexusType::Hosted => {
                Ok(doc_answer(&channeldata(&list), false, head))
            }
            Ok(_) => Ok(not_found()),
            Err(r) => Err(r),
        },
        CondaPath::Package { subdir, pkg } => {
            match package(ctx.state, ctx.repo, subdir, pkg, head, 0).await {
                Ok(Some(resp)) => Ok(resp),
                Ok(None) => Ok(not_found()),
                Err(r) => Err(r),
            }
        }
        CondaPath::RootIndex | CondaPath::SubdirIndex(_) if ctx.repo.kind == NexusType::Hosted => {
            browse(ctx, route, head).await
        }
        _ => Ok(not_found()),
    };
    result.unwrap_or_else(|r| r)
}

// ----------------------------------------------------------------- hosted ----

async fn upload(ctx: &Ctx<'_>, subdir: &str, pkg: &PackageFile, request: Request) -> Response {
    let Some(user) = ctx.principal.user() else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let user_id = user.user_id;
    #[allow(clippy::disallowed_methods)]
    let body: Bytes = match axum::body::to_bytes(request.into_body(), MAX_PACKAGE).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    if pkg.v2 {
        let found = sniff(&body);
        if found != ZIP {
            return NexusError::plain(StatusCode::BAD_REQUEST, not_zip_text(found, &pkg.file))
                .into_response();
        }
    }
    let path = format!("{subdir}/{}", pkg.file);
    let existed = match row(&ctx.state.db, ctx.repo.repo.id, &path).await {
        Ok(r) => r.is_some(),
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        FORMAT,
        &ctx.repo.repo.key,
        &path,
        existed,
    ) {
        return refusal;
    }
    let v2 = pkg.v2;
    let scan = body.clone();
    let index = tokio::task::spawn_blocking(move || index_json(&scan, v2))
        .await
        .ok()
        .flatten();
    let md5 = super::rubygems_meta::md5_hex(&body);
    let version = format!("{}-{}", pkg.version, pkg.build);
    let stored = StoredFile {
        path: &path,
        name: &pkg.name,
        version: Some(&version),
        content_type: package_type(pkg),
    };
    let id = match store_bytes(ctx.state, ctx.repo, FORMAT, user_id, &stored, body).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let metadata = json!({"subdir": subdir, "index": index, "md5": md5});
    let saved = async {
        arsenal_store::query("UPDATE artifacts SET checksum_md5 = $2 WHERE id = $1")
            .bind(id)
            .bind(&md5)
            .execute(&ctx.state.db)
            .await?;
        arsenal_store::query(
            "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
             VALUES ($1, 'conda', $2) \
             ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
        )
        .bind(id)
        .bind(&metadata)
        .execute(&ctx.state.db)
        .await
    }
    .await;
    match saved {
        Ok(_) => empty(StatusCode::CREATED),
        Err(e) => db_error(e),
    }
}

async fn delete(ctx: &Ctx<'_>, subdir: &str, pkg: &PackageFile) -> Response {
    let Some(user) = ctx.principal.user().cloned().map(NexusUser) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let path = format!("{subdir}/{}", pkg.file);
    let id = match row(&ctx.state.db, ctx.repo.repo.id, &path).await {
        Ok(Some(r)) => r.id,
        Ok(None) => return not_found(),
        Err(e) => return db_error(e),
    };
    if let Err(resp) = super::assets::delete_rows(ctx.state, ctx.repo, &user, &[id]).await {
        return resp;
    }
    empty(StatusCode::NO_CONTENT)
}

#[derive(arsenal_store::FromRow)]
struct Row {
    id: Uuid,
    size_bytes: i64,
    storage_key: String,
}

async fn row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<Row>> {
    arsenal_store::query_as(
        "SELECT id, size_bytes, storage_key FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
}

#[derive(arsenal_store::FromRow)]
struct PackageRow {
    path: String,
    size_bytes: i64,
    checksum_sha256: String,
    checksum_md5: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
    metadata: Option<Value>,
}

/// The live package rows of a hosted repository (of `subdir` only, if given).
async fn package_rows(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    subdir: Option<&str>,
) -> arsenal_store::Result<Vec<PackageRow>> {
    arsenal_store::query_as(
        "SELECT a.path, a.size_bytes, a.checksum_sha256, a.checksum_md5, a.created_at, am.metadata \
         FROM artifacts a LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false \
           AND ($2::text IS NULL OR split_part(a.path, '/', 1) = $2) \
         ORDER BY a.path",
    )
    .bind(repository_id)
    .bind(subdir)
    .fetch_all(db)
    .await
}

/// `(subdir, package file, repodata entry)` of a stored row.
fn entry_of(r: &PackageRow) -> Option<(String, PackageFile, Value)> {
    let (subdir, file) = r.path.split_once('/')?;
    let pkg = package_file(file)?;
    let index = r.metadata.as_ref().and_then(|m| m.get("index"));
    let md5 = r
        .checksum_md5
        .clone()
        .or_else(|| {
            r.metadata
                .as_ref()
                .and_then(|m| m.get("md5"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    let entry = package_entry(
        &pkg,
        subdir,
        index,
        &md5,
        &r.checksum_sha256,
        r.size_bytes,
        r.created_at.timestamp_millis(),
    );
    Some((subdir.to_string(), pkg, entry))
}

fn hosted_repodata(subdir: &str, rows: &[PackageRow]) -> Value {
    let mut packages = Map::new();
    let mut conda = Map::new();
    for (_, pkg, entry) in rows.iter().filter_map(entry_of) {
        let out = if pkg.v2 { &mut conda } else { &mut packages };
        out.insert(pkg.file, entry);
    }
    repodata(subdir, packages, conda)
}

async fn hosted_package(
    state: &SharedState,
    repo: &Resolved,
    subdir: &str,
    pkg: &PackageFile,
    head: bool,
) -> Result<Option<Response>, Response> {
    let path = format!("{subdir}/{}", pkg.file);
    let Some(row) = row(&state.db, repo.repo.id, &path)
        .await
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    let body = if head {
        Body::empty()
    } else {
        let storage = state
            .storage_for_repo(&repo.repo.storage_location())
            .map_err(|e| NexusError::from(e).into_response())?;
        let stream = storage
            .get_stream(&row.storage_key)
            .await
            .map_err(|e| NexusError::from(e).into_response())?;
        Body::from_stream(stream)
    };
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(package_type(pkg)),
    );
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    Ok(Some(resp))
}

/// The browse page of the channel root or a subdir.
async fn browse(ctx: &Ctx<'_>, route: &CondaPath, head: bool) -> Result<Response, Response> {
    let subdir = match route {
        CondaPath::SubdirIndex(s) => Some(s.as_str()),
        _ => None,
    };
    let rows = package_rows(&ctx.state.db, ctx.repo.repo.id, subdir)
        .await
        .map_err(db_error)?;
    let mut entries: Vec<Entry> = Vec::new();
    match subdir {
        None => {
            let dirs: BTreeSet<&str> = rows
                .iter()
                .filter_map(|r| r.path.split_once('/').map(|(d, _)| d))
                .collect();
            entries.extend(dirs.into_iter().map(|d| Entry {
                segment: d.to_string(),
                folder: true,
                size: None,
                modified: None,
            }));
        }
        Some(_) => {
            entries.extend(rows.iter().filter_map(|r| {
                let (_, file) = r.path.split_once('/')?;
                Some(Entry {
                    segment: file.to_string(),
                    folder: false,
                    size: Some(r.size_bytes),
                    modified: Some(r.created_at),
                })
            }));
        }
    }
    let repo_url = repo_base(ctx.base_url, &ctx.repo.repo.key);
    let page = browse_html::render(&repo_url, subdir.unwrap_or(""), &entries);
    Ok(bytes_answer(
        StatusCode::OK,
        page.into_bytes(),
        &format!("{HTML}; charset=UTF-8"),
        head,
    ))
}

// ------------------------------------------------------------------ proxy ----

fn proxy_parts(state: &SharedState, repo: &Resolved) -> Result<(), Response> {
    if state.proxy_service.is_none() || repo.repo.upstream_url.is_none() {
        return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
    }
    Ok(())
}

fn proxy_failure(resp: Response) -> Result<Option<Bytes>, Response> {
    let status = resp.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if super::proxy::is_upstream_failure(status) {
        return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
    }
    Err(resp)
}

/// An upstream metadata document at `path` through the proxy cache.
async fn proxy_bytes(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
) -> Result<Option<Bytes>, Response> {
    proxy_parts(state, repo)?;
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) else {
        return Ok(None);
    };
    match crate::api::handlers::proxy_helpers::proxy_fetch_capped(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        path,
        MAX_METADATA,
    )
    .await
    {
        Ok((bytes, _)) => Ok(Some(bytes)),
        Err(resp) => proxy_failure(resp),
    }
}

async fn proxy_package(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
    ct: &'static str,
    head: bool,
) -> Result<Option<Response>, Response> {
    proxy_parts(state, repo)?;
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) else {
        return Ok(None);
    };
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        path,
        path,
        crate::models::repository::RepositoryFormat::Generic,
        head,
    )
    .await;
    match fetched {
        Ok(result) => {
            let resp = crate::api::handlers::proxy_helpers::stream_fetch_result(result, ct, None)
                .unwrap_or_else(|r| r);
            let (mut parts, body) = resp.into_parts();
            parts
                .headers
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
            Ok(Some(Response::from_parts(parts, body)))
        }
        Err(resp) => proxy_failure(resp).map(|_| None),
    }
}

/// A read on a proxy: every path passes the upstream through.
async fn proxy_read(ctx: &Ctx<'_>, route: &CondaPath, path: &str, head: bool) -> Response {
    let path = path.trim_start_matches('/');
    let result = match route {
        CondaPath::Package { pkg, .. } => {
            proxy_package(ctx.state, ctx.repo, path, package_type(pkg), head).await
        }
        _ => {
            let ct = match route {
                CondaPath::Repodata { bz2: true, .. } => BZIP2,
                CondaPath::Repodata { .. } | CondaPath::Channeldata => JSON,
                CondaPath::RootIndex | CondaPath::SubdirIndex(_) => HTML,
                _ => "application/octet-stream",
            };
            proxy_bytes(ctx.state, ctx.repo, path)
                .await
                .map(|b| b.map(|b| bytes_answer(StatusCode::OK, b.to_vec(), ct, head)))
        }
    };
    match result {
        Ok(Some(resp)) => resp,
        Ok(None) => not_found(),
        Err(resp) => resp,
    }
}

// ------------------------------------------------------------- every type ----

async fn member_repos(state: &SharedState, repo: &Resolved) -> Vec<Resolved> {
    let mut out = Vec::new();
    for m in repo.members() {
        if let Ok(Some(r)) = handlers::find(state, m).await {
            if r.format == FORMAT && r.online() {
                out.push(r);
            }
        }
    }
    out
}

/// The repodata document of `subdir` on `repo`, `None` when it has none.
fn repodata_of<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    subdir: &'a str,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<Value>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => {
                let rows = package_rows(&state.db, repo.repo.id, Some(subdir))
                    .await
                    .map_err(db_error)?;
                if rows.is_empty() && !crate::services::conda_identity::is_known_subdir(subdir) {
                    return Ok(None);
                }
                Ok(Some(hosted_repodata(subdir, &rows)))
            }
            NexusType::Proxy => Ok(proxy_bytes(state, repo, &format!("{subdir}/repodata.json"))
                .await?
                .and_then(|b| serde_json::from_slice(&b).ok())),
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut docs = Vec::new();
                for member in member_repos(state, repo).await {
                    if let Ok(Some(d)) = repodata_of(state, &member, subdir, depth + 1).await {
                        docs.push(d);
                    }
                }
                Ok((!docs.is_empty()).then(|| merge_repodata(subdir, &docs)))
            }
        }
    })
}

/// `(subdir, repodata entry)` of every package `repo` knows of.
fn channel_entries<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Vec<(String, Value)>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => {
                let rows = package_rows(&state.db, repo.repo.id, None)
                    .await
                    .map_err(db_error)?;
                Ok(rows
                    .iter()
                    .filter_map(entry_of)
                    .map(|(s, _, e)| (s, e))
                    .collect())
            }
            NexusType::Proxy => {
                let doc: Option<Value> = proxy_bytes(state, repo, "channeldata.json")
                    .await?
                    .and_then(|b| serde_json::from_slice(&b).ok());
                let Some(doc) = doc else {
                    return Ok(Vec::new());
                };
                let subdir = doc
                    .get("subdirs")
                    .and_then(|s| s.get(0))
                    .and_then(Value::as_str)
                    .unwrap_or("noarch")
                    .to_string();
                Ok(doc
                    .get("packages")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .map(|(n, p)| {
                        let mut e = p.clone();
                        e["name"] = json!(n);
                        (subdir.clone(), e)
                    })
                    .collect())
            }
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(Vec::new());
                }
                let mut out = Vec::new();
                for member in member_repos(state, repo).await {
                    if let Ok(list) = channel_entries(state, &member, depth + 1).await {
                        out.extend(list);
                    }
                }
                Ok(out)
            }
        }
    })
}

/// The package file on `repo`, `None` when it has none.
fn package<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    subdir: &'a str,
    pkg: &'a PackageFile,
    head: bool,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<Response>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_package(state, repo, subdir, pkg, head).await,
            NexusType::Proxy => {
                let path = format!("{subdir}/{}", pkg.file);
                proxy_package(state, repo, &path, package_type(pkg), head).await
            }
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for member in member_repos(state, repo).await {
                    if let Ok(Some(resp)) =
                        package(state, &member, subdir, pkg, head, depth + 1).await
                    {
                        return Ok(Some(resp));
                    }
                }
                Ok(None)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_files_are_parsed() {
        let p = package_file("fbconda-1.0-0.tar.bz2").unwrap();
        assert_eq!(
            (p.name.as_str(), p.version.as_str(), p.build.as_str()),
            ("fbconda", "1.0", "0")
        );
        assert!(!p.v2);
        let p = package_file("my-pkg-2.0-py_1.conda").unwrap();
        assert_eq!(
            (p.name.as_str(), p.version.as_str(), p.build.as_str()),
            ("my-pkg", "2.0", "py_1")
        );
        assert!(p.v2);
        assert_eq!(package_file("bad.tar.bz2"), None);
        assert_eq!(package_file("a-1.tar.bz2"), None);
        assert_eq!(package_file("fbconda-1.0-0.zip"), None);
        assert_eq!(package_file("-1.0-0.tar.bz2"), None);
    }

    #[test]
    fn paths_are_parsed() {
        assert_eq!(parse("/"), CondaPath::RootIndex);
        assert_eq!(parse("/index.html"), CondaPath::RootIndex);
        assert_eq!(parse("/channeldata.json"), CondaPath::Channeldata);
        assert_eq!(
            parse("/noarch/index.html"),
            CondaPath::SubdirIndex("noarch".into())
        );
        assert_eq!(
            parse("/noarch/repodata.json"),
            CondaPath::Repodata {
                subdir: "noarch".into(),
                bz2: false
            }
        );
        assert_eq!(
            parse("/linux-64/repodata.json.bz2"),
            CondaPath::Repodata {
                subdir: "linux-64".into(),
                bz2: true
            }
        );
        assert!(matches!(
            parse("/noarch/x-1-0.tar.bz2"),
            CondaPath::Package { .. }
        ));
        assert_eq!(parse("/rss.xml"), CondaPath::Other("rss.xml".into()));
        assert_eq!(
            parse("/noarch/repodata2.json"),
            CondaPath::Other("noarch/repodata2.json".into())
        );
        assert_eq!(
            parse("/main/noarch/repodata.json"),
            CondaPath::Other("main/noarch/repodata.json".into())
        );
    }

    #[test]
    fn deeper_uploads_are_recognised() {
        assert!(deeper_package("/main/noarch/fbx-1.0-0.tar.bz2"));
        assert!(!deeper_package("/noarch/fbx-1.0-0.tar.bz2"));
        assert!(!deeper_package("/main/noarch/bad.tar.bz2"));
    }

    #[test]
    fn content_is_sniffed() {
        assert_eq!(sniff(b"PK\x03\x04rest"), ZIP);
        assert_eq!(sniff(b"BZh91AY"), BZIP2);
        assert_eq!(sniff(&[0x1f, 0x8b, 0]), "application/x-gzip");
        assert_eq!(sniff(b"hello"), "text/plain");
        assert_eq!(sniff(&[0xff, 0xfe, 0x00, 0x80]), "application/octet-stream");
        assert_eq!(
            not_zip_text(BZIP2, "a-1-0.conda"),
            "Invalid Conda .conda package content type: expected application/zip but got application/x-bzip2 for a-1-0.conda"
        );
    }

    fn tar_bz2(index: &str) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(index.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        builder
            .append_data(&mut h, "info/index.json", index.as_bytes())
            .unwrap();
        let tar = builder.into_inner().unwrap();
        bzip2_of(&tar)
    }

    #[test]
    fn index_json_is_read_from_tar_bz2() {
        let body = tar_bz2(r#"{"name":"x","version":"1.0","license":"MIT"}"#);
        let idx = index_json(&body, false).unwrap();
        assert_eq!(idx["license"], "MIT");
        assert_eq!(index_json(b"junk", false), None);
        assert_eq!(index_json(b"junk", true), None);
    }

    #[test]
    fn entries_and_repodata() {
        let pkg = package_file("x-1.0-0.tar.bz2").unwrap();
        let idx = json!({"name":"x","version":"1.0","build":"0","build_number":0,
                         "depends":["python"],"license":"MIT","subdir":"noarch"});
        let e = package_entry(&pkg, "noarch", Some(&idx), "m", "s", 10, 5);
        assert_eq!(e["md5"], "m");
        assert_eq!(e["sha256"], "s");
        assert_eq!(e["size"], 10);
        assert_eq!(e["timestamp"], 5);
        assert_eq!(e["depends"], json!(["python"]));
        let bare = package_entry(&pkg, "noarch", None, "m", "s", 10, 5);
        assert_eq!(bare["name"], "x");
        assert_eq!(bare["build_number"], 0);

        let mut a = Map::new();
        a.insert("x-1.0-0.tar.bz2".into(), json!({"from":"a"}));
        let mut b = Map::new();
        b.insert("x-1.0-0.tar.bz2".into(), json!({"from":"b"}));
        b.insert("y-1.0-0.tar.bz2".into(), json!({"from":"b"}));
        let merged = merge_repodata(
            "noarch",
            &[
                repodata("noarch", a, Map::new()),
                repodata("noarch", b, Map::new()),
            ],
        );
        assert_eq!(merged["packages"]["x-1.0-0.tar.bz2"]["from"], "a");
        assert_eq!(merged["packages"]["y-1.0-0.tar.bz2"]["from"], "b");
        assert_eq!(merged["info"], json!({"subdir":"noarch"}));
        assert_eq!(merged["packages.conda"], json!({}));
        assert_eq!(merged["removed"], json!([]));
        assert_eq!(merged["repodata_version"], 1);
    }

    #[test]
    fn channeldata_names_the_highest_version() {
        let list = vec![
            (
                "noarch".to_string(),
                json!({"name":"x","version":"1.0","license":"MIT"}),
            ),
            (
                "linux-64".to_string(),
                json!({"name":"x","version":"1.10","license":"BSD"}),
            ),
            (
                "noarch".to_string(),
                json!({"name":"x","version":"1.2","license":"GPL"}),
            ),
        ];
        let doc = channeldata(&list);
        assert_eq!(doc["channeldata_version"], 1);
        assert_eq!(
            doc["packages"]["x"],
            json!({"license":"BSD","version":"1.10"})
        );
        assert_eq!(doc["subdirs"], json!(["linux-64", "noarch"]));
    }

    #[test]
    fn bzip2_round_trips() {
        let packed = bzip2_of(b"{}");
        let mut out = String::new();
        bzip2::read::BzDecoder::new(&packed[..])
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "{}");
    }
}
