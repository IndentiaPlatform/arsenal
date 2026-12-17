//! R repositories under `/repository/<r>/` as Nexus serves them (N7.5,
//! REQ-NEXUS-FMT-B-033, 034, 070..073).
//!
//! Every R path is answered here; the native `/cran` mount is not used.
//!
//! - `PUT <dir>/<file>.(tar.gz|tgz|zip)` (hosted) stores the package with the
//!   fields of its `DESCRIPTION` (write policy applies) → `200`. Another
//!   extension → `400` text.
//! - `<dir>/PACKAGES` (`text/plain`) and `PACKAGES.gz` are rendered per
//!   directory from the rows; an empty directory → `404` text;
//!   `PACKAGES.rds` → `404` text.
//! - `DELETE` is not a route (`404`, empty); packages go with their component.
//! - A proxy passes every path of the upstream through the proxy cache.
//! - A group merges its members' `PACKAGES.gz` (first member per package and
//!   version wins), answers a plain `PACKAGES` with `404` and serves a package
//!   from the first member that has it.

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
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::nuget_hosted::{store_bytes, StoredFile};

const FORMAT: &str = "r";
const NATIVE: &str = "cran";
const GZIP: &str = "application/x-gzip";
const ZIP: &str = "application/zip";
const TEXT: &str = "text/plain";
/// The largest package an upload reads.
const MAX_PACKAGE: usize = 1 << 30;
/// The largest upstream metadata document read.
const MAX_METADATA: usize = 256 << 20;
/// How deep groups of groups are followed.
const MAX_DEPTH: usize = 8;
/// The `DESCRIPTION` fields a `PACKAGES` paragraph carries, in order.
pub const FIELDS: [&str; 8] = [
    "Package",
    "Version",
    "Depends",
    "Imports",
    "Suggests",
    "License",
    "NeedsCompilation",
    "LinkingTo",
];
/// The `404` text of metadata Nexus does not serve.
pub const UNSUPPORTED: &str = "This metadata type is not supported for now.";
/// The `400` text of an upload without an archive extension.
pub const BAD_EXTENSION: &str = "Provided extension is not .zip, .tar.gz or .tgz";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a crate::compat::nexus::auth::NexusPrincipal,
}

/// An R path below the repository (no leading `/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RPath {
    /// `<dir>/PACKAGES` (`gz` for `PACKAGES.gz`).
    Packages { dir: String, gz: bool },
    /// `<dir>/PACKAGES.rds`.
    Rds,
    /// `<dir>/<file>` with an archive extension.
    Archive { dir: String, file: String },
    /// Anything else.
    Other(String),
}

/// Whether `file` carries an archive extension Nexus accepts.
pub fn archive_ext(file: &str) -> bool {
    [".tar.gz", ".tgz", ".zip"]
        .iter()
        .any(|e| file.len() > e.len() && file.ends_with(e))
}

/// Parses `path` (decoded).
pub fn parse(path: &str) -> RPath {
    let trimmed = path.trim_start_matches('/');
    let (dir, file) = match trimmed.rsplit_once('/') {
        Some((d, f)) => (d, f),
        None => ("", trimmed),
    };
    match file {
        "PACKAGES" => RPath::Packages {
            dir: dir.to_string(),
            gz: false,
        },
        "PACKAGES.gz" => RPath::Packages {
            dir: dir.to_string(),
            gz: true,
        },
        "PACKAGES.rds" => RPath::Rds,
        f if archive_ext(f) && !dir.is_empty() => RPath::Archive {
            dir: dir.to_string(),
            file: f.to_string(),
        },
        _ => RPath::Other(trimmed.to_string()),
    }
}

/// `(name, version)` of a package file name `<name>_<version>.<ext>`.
pub fn file_coordinate(file: &str) -> Option<(String, String)> {
    let stem = [".tar.gz", ".tgz", ".zip"]
        .iter()
        .find_map(|e| file.strip_suffix(e))?;
    let (name, version) = stem.split_once('_')?;
    (!name.is_empty() && !version.is_empty()).then(|| (name.to_string(), version.to_string()))
}

/// Parses a Debian-control style document (`DESCRIPTION`, `PACKAGES`) into
/// paragraphs of `(field, value)`; continuation lines are joined by a space.
pub fn paragraphs(text: &str) -> Vec<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut cur: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if line.starts_with([' ', '\t']) {
            if let Some((_, v)) = cur.last_mut() {
                if !v.is_empty() {
                    v.push(' ');
                }
                v.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            cur.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The `PACKAGES` fields of a `DESCRIPTION`, as a JSON object.
pub fn description_fields(text: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in paragraphs(text).into_iter().next().unwrap_or_default() {
        if FIELDS.contains(&k.as_str()) {
            out.insert(k, json!(v));
        }
    }
    out
}

/// One `PACKAGES` paragraph (ends with a blank line).
pub fn paragraph(fields: &Map<String, Value>) -> String {
    let mut s = String::new();
    for f in FIELDS {
        if let Some(v) = fields.get(f).and_then(Value::as_str) {
            s.push_str(&format!("{f}: {v}\n"));
        }
    }
    s.push('\n');
    s
}

/// Merges member `PACKAGES` texts: the first paragraph per package and
/// version wins.
pub fn merge_packages(docs: &[String]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = String::new();
    for doc in docs {
        for p in paragraphs(doc) {
            let get = |f: &str| p.iter().find(|(k, _)| k == f).map(|(_, v)| v.clone());
            if !seen.insert((get("Package"), get("Version"))) {
                continue;
            }
            for (k, v) in &p {
                out.push_str(&format!("{k}: {v}\n"));
            }
            out.push('\n');
        }
    }
    out
}

fn is_description(p: &Path) -> bool {
    let parts: Vec<_> = p.components().collect();
    parts.len() == 2 && p.file_name().is_some_and(|f| f == "DESCRIPTION")
}

/// The `DESCRIPTION` text of a package archive, `None` when it cannot be read.
pub fn description(body: &[u8], zip: bool) -> Option<String> {
    use crate::util::bounded_archive as ba;
    let raw = if zip {
        ba::read_metadata_from_zip(std::io::Cursor::new(body), |n| is_description(Path::new(n)))
            .ok()??
    } else {
        ba::read_metadata_from_tar_gz(body, is_description).ok()??
    };
    String::from_utf8(raw).ok()
}

pub(super) fn gzip_of(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    if enc.write_all(data).is_err() {
        return Vec::new();
    }
    enc.finish().unwrap_or_default()
}

fn gunzip(data: &[u8]) -> Option<String> {
    let raw = crate::util::bounded_archive::decompress_gz_capped(
        data,
        MAX_METADATA as u64,
        "PACKAGES.gz",
    )
    .ok()?;
    String::from_utf8(raw).ok()
}

// ---------------------------------------------------------------- answers ----

pub(super) fn bytes_answer(status: StatusCode, body: Vec<u8>, ct: &str, head: bool) -> Response {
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

fn packages_answer(text: String, gz: bool, head: bool) -> Response {
    if gz {
        bytes_answer(StatusCode::OK, gzip_of(text.as_bytes()), GZIP, head)
    } else {
        bytes_answer(StatusCode::OK, text.into_bytes(), TEXT, head)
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

fn text(status: StatusCode, t: impl Into<String>) -> Response {
    NexusError::plain(status, t).into_response()
}

/// The `404` of a directory without packages.
pub fn undetermined(path: &str) -> String {
    format!(
        "Content type could not be determined: /{}",
        path.trim_start_matches('/')
    )
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

fn archive_type(file: &str) -> &'static str {
    if file.ends_with(".zip") {
        ZIP
    } else {
        GZIP
    }
}

/// Answers every R request of `ctx.repo`.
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
            RPath::Archive { dir, file } => upload(ctx, &dir, &file, request).await,
            RPath::Other(_) | RPath::Rds | RPath::Packages { .. } => {
                text(StatusCode::BAD_REQUEST, BAD_EXTENSION)
            }
        },
        (Method::DELETE, _) => empty(StatusCode::NOT_FOUND),
        (Method::GET | Method::HEAD, NexusType::Proxy) => proxy_read(ctx, &route, path, head).await,
        (Method::GET | Method::HEAD, _) => read(ctx, &route, path, head).await,
        _ => not_found(),
    }
}

/// A read on a hosted repository or a group.
async fn read(ctx: &Ctx<'_>, route: &RPath, path: &str, head: bool) -> Response {
    let group = ctx.repo.kind == NexusType::Group;
    let result = match route {
        RPath::Rds => Ok(text(StatusCode::NOT_FOUND, UNSUPPORTED)),
        RPath::Packages { gz: false, .. } if group => Ok(text(StatusCode::NOT_FOUND, UNSUPPORTED)),
        RPath::Packages { dir, gz } => match packages_of(ctx.state, ctx.repo, dir, 0).await {
            Ok(Some(t)) => Ok(packages_answer(t, *gz, head)),
            Ok(None) => Ok(text(StatusCode::NOT_FOUND, undetermined(path))),
            Err(r) => Err(r),
        },
        RPath::Archive { dir, file } => {
            match package(ctx.state, ctx.repo, &format!("{dir}/{file}"), head, 0).await {
                Ok(Some(resp)) => Ok(resp),
                Ok(None) => Ok(not_found()),
                Err(r) => Err(r),
            }
        }
        RPath::Other(_) => Ok(not_found()),
    };
    result.unwrap_or_else(|r| r)
}

// ----------------------------------------------------------------- hosted ----

async fn upload(ctx: &Ctx<'_>, dir: &str, file: &str, request: Request) -> Response {
    let Some(user) = ctx.principal.user() else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let user_id = user.user_id;
    #[allow(clippy::disallowed_methods)]
    let body: Bytes = match axum::body::to_bytes(request.into_body(), MAX_PACKAGE).await {
        Ok(b) => b,
        Err(_) => return text(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large"),
    };
    let path = format!("{dir}/{file}");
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
    let zip = file.ends_with(".zip");
    let scan = body.clone();
    let desc = tokio::task::spawn_blocking(move || description(&scan, zip))
        .await
        .ok()
        .flatten();
    let fields = desc.as_deref().map(description_fields).unwrap_or_default();
    let from_file = file_coordinate(file);
    let name = fields
        .get("Package")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| from_file.as_ref().map(|c| c.0.clone()))
        .unwrap_or_else(|| file.to_string());
    let version = fields
        .get("Version")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| from_file.as_ref().map(|c| c.1.clone()))
        .unwrap_or_default();
    let stored = StoredFile {
        path: &path,
        name: &name,
        version: Some(&version),
        content_type: archive_type(file),
    };
    let id = match store_bytes(ctx.state, ctx.repo, NATIVE, user_id, &stored, body).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let metadata = json!({"dir": dir, "fields": fields});
    let saved = arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'cran', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(id)
    .bind(&metadata)
    .execute(&ctx.state.db)
    .await;
    match saved {
        Ok(_) => empty(StatusCode::OK),
        Err(e) => db_error(e),
    }
}

#[derive(arsenal_store::FromRow)]
struct Row {
    size_bytes: i64,
    storage_key: String,
}

async fn row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<Row>> {
    arsenal_store::query_as(
        "SELECT size_bytes, storage_key FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
}

#[derive(arsenal_store::FromRow)]
struct PackageRow {
    name: String,
    version: Option<String>,
    metadata: Option<Value>,
}

/// The `PACKAGES` text of the hosted directory `dir`, `None` without packages.
async fn hosted_packages(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    dir: &str,
) -> arsenal_store::Result<Option<String>> {
    let rows: Vec<PackageRow> = arsenal_store::query_as(
        "SELECT a.name, a.version, am.metadata \
         FROM artifacts a LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false \
           AND a.path LIKE $2 ESCAPE '\\' AND position('/' in substr(a.path, $3)) = 0 \
         ORDER BY a.path",
    )
    .bind(repository_id)
    .bind(format!("{}/%", escape_like_literal(dir)))
    .bind(dir.len() as i32 + 2)
    .fetch_all(db)
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut out = String::new();
    for r in rows {
        let mut fields = r
            .metadata
            .as_ref()
            .and_then(|m| m.get("fields"))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        fields
            .entry("Package".to_string())
            .or_insert_with(|| json!(r.name));
        if let Some(v) = r.version {
            fields
                .entry("Version".to_string())
                .or_insert_with(|| json!(v));
        }
        out.push_str(&paragraph(&fields));
    }
    Ok(Some(out))
}

pub(super) use crate::api::handlers::escape_like_literal as like_escape;
use crate::api::handlers::escape_like_literal;

async fn hosted_package(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
    head: bool,
) -> Result<Option<Response>, Response> {
    hosted_file(state, repo, path, archive_type(path), head).await
}

/// The live hosted file at `path`, served as `ct`; `None` without one.
pub(super) async fn hosted_file(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
    ct: &'static str,
    head: bool,
) -> Result<Option<Response>, Response> {
    let Some(row) = row(&state.db, repo.repo.id, path).await.map_err(db_error)? else {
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
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    Ok(Some(resp))
}

// ------------------------------------------------------------------ proxy ----

pub(super) fn proxy_failure(resp: Response) -> Result<Option<Bytes>, Response> {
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
pub(super) async fn proxy_bytes(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
) -> Result<Option<Bytes>, Response> {
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) else {
        return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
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
    head: bool,
) -> Result<Option<Response>, Response> {
    proxy_file(state, repo, path, archive_type(path), head).await
}

/// The upstream file at `path` through the proxy cache (streamed, served as
/// `ct`); `None` when the upstream has none.
pub(super) async fn proxy_file(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
    ct: &'static str,
    head: bool,
) -> Result<Option<Response>, Response> {
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) else {
        return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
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
async fn proxy_read(ctx: &Ctx<'_>, route: &RPath, path: &str, head: bool) -> Response {
    let path = path.trim_start_matches('/');
    let result = match route {
        RPath::Archive { .. } => proxy_package(ctx.state, ctx.repo, path, head).await,
        _ => {
            let ct = match route {
                RPath::Packages { gz: true, .. } => GZIP,
                RPath::Packages { .. } => TEXT,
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
    members_of(state, repo, FORMAT).await
}

/// The online members of `repo` that are of `format`, in member order.
pub(super) async fn members_of(
    state: &SharedState,
    repo: &Resolved,
    format: &str,
) -> Vec<Resolved> {
    let mut out = Vec::new();
    for m in repo.members() {
        if let Ok(Some(r)) = handlers::find(state, m).await {
            if r.format == format && r.online() {
                out.push(r);
            }
        }
    }
    out
}

/// The `PACKAGES` text of `dir` on `repo`, `None` when it has none.
fn packages_of<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    dir: &'a str,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<String>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_packages(&state.db, repo.repo.id, dir)
                .await
                .map_err(db_error),
            NexusType::Proxy => {
                let gz = format!("{dir}/PACKAGES.gz");
                if let Some(t) = proxy_bytes(state, repo, &gz)
                    .await?
                    .and_then(|b| gunzip(&b))
                {
                    return Ok(Some(t));
                }
                Ok(proxy_bytes(state, repo, &format!("{dir}/PACKAGES"))
                    .await?
                    .and_then(|b| String::from_utf8(b.to_vec()).ok()))
            }
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut docs = Vec::new();
                for member in member_repos(state, repo).await {
                    if let Ok(Some(d)) = packages_of(state, &member, dir, depth + 1).await {
                        docs.push(d);
                    }
                }
                Ok((!docs.is_empty()).then(|| merge_packages(&docs)))
            }
        }
    })
}

/// The package file at `path` on `repo`, `None` when it has none.
fn package<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    path: &'a str,
    head: bool,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<Response>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_package(state, repo, path, head).await,
            NexusType::Proxy => proxy_package(state, repo, path, head).await,
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for member in member_repos(state, repo).await {
                    if let Ok(Some(resp)) = package(state, &member, path, head, depth + 1).await {
                        return Ok(Some(resp));
                    }
                }
                Ok(None)
            }
        }
    })
}

/// The component group of an R asset path: its directory.
pub fn component_group(path: &str) -> String {
    let p = path.trim_start_matches('/');
    p.rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: &str = "Package: fbr\nVersion: 1.0.0\nTitle: Probe\nDescription: ep probe\n  continued.\nLicense: MIT\nImports: stats\nDepends: R (>= 3.0)\nSuggests: testthat\nLinkingTo: Rcpp\nNeedsCompilation: no\n";

    #[test]
    fn paths_are_parsed() {
        assert_eq!(
            parse("/src/contrib/PACKAGES"),
            RPath::Packages {
                dir: "src/contrib".into(),
                gz: false
            }
        );
        assert_eq!(
            parse("/bin/other/PACKAGES.gz"),
            RPath::Packages {
                dir: "bin/other".into(),
                gz: true
            }
        );
        assert_eq!(parse("/src/contrib/PACKAGES.rds"), RPath::Rds);
        assert_eq!(
            parse("/src/contrib/fbr_1.0.0.tar.gz"),
            RPath::Archive {
                dir: "src/contrib".into(),
                file: "fbr_1.0.0.tar.gz".into()
            }
        );
        assert_eq!(
            parse("/src/contrib/sha256-ab"),
            RPath::Other("src/contrib/sha256-ab".into())
        );
        assert_eq!(parse("/x.tgz"), RPath::Other("x.tgz".into()));
        assert!(!archive_ext(".zip"));
        assert!(archive_ext("a.tgz"));
    }

    #[test]
    fn file_coordinates() {
        assert_eq!(
            file_coordinate("fbr_1.0.0.tar.gz"),
            Some(("fbr".into(), "1.0.0".into()))
        );
        assert_eq!(file_coordinate("fbr.tar.gz"), None);
        assert_eq!(file_coordinate("_1.zip"), None);
    }

    #[test]
    fn description_becomes_a_paragraph_without_title() {
        let f = description_fields(DESC);
        assert!(!f.contains_key("Title"));
        assert!(!f.contains_key("Description"));
        assert_eq!(
            paragraph(&f),
            "Package: fbr\nVersion: 1.0.0\nDepends: R (>= 3.0)\nImports: stats\nSuggests: testthat\nLicense: MIT\nNeedsCompilation: no\nLinkingTo: Rcpp\n\n"
        );
    }

    #[test]
    fn continuation_lines_are_joined() {
        let p = paragraphs("A: one\n  two\n\nB: x\n");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0][0], ("A".to_string(), "one two".to_string()));
    }

    #[test]
    fn merge_keeps_the_first_member_per_version() {
        let a = "Package: x\nVersion: 1\nLicense: A\n\n".to_string();
        let b = "Package: x\nVersion: 1\nLicense: B\n\nPackage: y\nVersion: 2\n\n".to_string();
        let m = merge_packages(&[a, b]);
        assert_eq!(
            m,
            "Package: x\nVersion: 1\nLicense: A\n\nPackage: y\nVersion: 2\n\n"
        );
    }

    fn tgz(desc: &str) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(desc.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        builder
            .append_data(&mut h, "fbr/DESCRIPTION", desc.as_bytes())
            .unwrap();
        gzip_of(&builder.into_inner().unwrap())
    }

    #[test]
    fn description_is_read_from_the_archive() {
        let body = tgz(DESC);
        assert!(description(&body, false)
            .unwrap()
            .starts_with("Package: fbr"));
        assert_eq!(description(b"junk", false), None);
        assert_eq!(description(b"junk", true), None);
        assert_eq!(gunzip(&gzip_of(b"hi")).as_deref(), Some("hi"));
    }

    #[test]
    fn texts_and_groups() {
        assert_eq!(
            undetermined("/src/contrib/PACKAGES"),
            "Content type could not be determined: /src/contrib/PACKAGES"
        );
        assert_eq!(component_group("/src/contrib/a_1.tar.gz"), "src/contrib");
        assert_eq!(component_group("a.tgz"), "");
        assert_eq!(like_escape("a_b%"), "a\\_b\\%");
        assert_eq!(archive_type("a.zip"), ZIP);
        assert_eq!(archive_type("a.tgz"), GZIP);
    }
}
