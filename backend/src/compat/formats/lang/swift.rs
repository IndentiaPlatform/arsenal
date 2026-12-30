//! Swift (plan L8): the Swift package registry `$AF/api/swift/<key>/...`.
//!
//! A source archive stored in a local repository at Artifactory's layout
//! `<scope>/<name>/<name>-<version>.zip` (a path deploy or a SwiftPM
//! publish) is indexed as a release ([`SwiftHooks`]): the row gets the
//! package identifier `<scope>.<name>`, the version and the native swift
//! metadata (with the `Package.swift` read from the archive), so the native
//! releases list, release metadata, manifest and archive routes serve it
//! unchanged. Then `.swift/<scope>/<name>/releases.json` is written into the
//! repository.
//!
//! This module answers the publish (`PUT <scope>/<name>/<version>`, which
//! becomes a content deploy at that layout with the caller's credentials,
//! and `409` "Release found" for a stored version) and `identifiers?url=`
//! (`404` problem for an unknown URL). Remotes and virtuals are native.

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::swift::extract_manifest_from_zip;
use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::spool;

use super::{deploy_bytes, readable, sub_request, upstream};
use crate::compat::formats::selfupstream;

/// The largest source archive a publish accepts.
const MAX_ARCHIVE: usize = 256 << 20;

/// A swift API operation this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `PUT <scope>/<name>/<version>`: publish a release.
    Publish {
        scope: String,
        name: String,
        version: String,
    },
    /// `GET identifiers?url=`: the packages of a repository URL.
    Identifiers,
    /// A read Artifactory spells differently from the native route: the
    /// releases list as `<scope>/<name>.json`, a release as
    /// `<scope>/<name>/<v>.json`, the archive by its stored file name
    /// `<scope>/<name>/<name>-<v>.zip`. Carries the native spelling.
    Alias(String),
    /// `GET _external/<proto>/<host/path>`: an external dependency.
    External(String),
}

/// The native spelling of an Artifactory-only read path, `None` for any
/// other path.
pub fn alias(rest: &str) -> Option<String> {
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        [scope, file] => {
            let name = file.strip_suffix(".json")?;
            (valid_scope(scope) && valid_name(name)).then(|| format!("{scope}/{name}"))
        }
        [scope, name, file] if valid_scope(scope) && valid_name(name) => {
            if let Some((_, _, version)) = layout(rest) {
                return Some(format!("{scope}/{name}/{version}.zip"));
            }
            let version = file.strip_suffix(".json")?;
            valid_version(version).then(|| format!("{scope}/{name}/{version}"))
        }
        _ => None,
    }
}

/// `_external/<proto>/<host/path>` → `<proto>://<host/path>`.
pub fn external_url(rest: &str) -> Option<String> {
    let (proto, target) = rest.strip_prefix("_external/")?.split_once('/')?;
    let proto = proto.to_ascii_lowercase();
    let ok = matches!(proto.as_str(), "http" | "https")
        && !target.is_empty()
        && target
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..");
    ok.then(|| format!("{proto}://{target}"))
}

/// The `externalDependenciesPatterns` of a configuration (a list, or a
/// comma-separated text).
fn external_patterns(config: &Value) -> Vec<String> {
    match config.get("externalDependenciesPatterns") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::String(s)) => crate::compat::content::policy::split_patterns(s),
        _ => Vec::new(),
    }
}

/// Whether a remote may proxy the external dependency `url`: external
/// dependencies are enabled and a pattern matches `<host>/<path>` (or the
/// URL with its scheme as the first segment).
pub fn external_allowed(config: &Value, url: &str) -> bool {
    let enabled = config
        .get("externalDependenciesEnabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let Some((scheme, target)) = url.split_once("://") else {
        return false;
    };
    let with_scheme = format!("{scheme}/{target}");
    enabled
        && external_patterns(config).iter().any(|p| {
            crate::compat::content::policy::ant_match(p, target)
                || crate::compat::content::policy::ant_match(p, &with_scheme)
        })
}

/// A registry scope: alphanumerics and inner hyphens, at most 39 chars.
pub fn valid_scope(scope: &str) -> bool {
    !scope.is_empty()
        && scope.len() <= 39
        && !scope.starts_with('-')
        && !scope.ends_with('-')
        && scope.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// A package name: alphanumerics, `-` and `_`, at most 100 chars, starting
/// with an alphanumeric.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && !version.starts_with('.')
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The operation of `<method> <rest>`, `None` for what the native handler
/// serves unchanged.
pub fn parse(method: &Method, rest: &str) -> Option<Op> {
    let rest = rest.trim_matches('/');
    if matches!(method, &Method::GET | &Method::HEAD) {
        if rest == "identifiers" {
            return Some(Op::Identifiers);
        }
        if let Some(url) = external_url(rest) {
            return Some(Op::External(url));
        }
        if let Some(native) = alias(rest) {
            return Some(Op::Alias(native));
        }
    }
    if method != Method::PUT {
        return None;
    }
    let mut parts = rest.split('/');
    let (scope, name, version) = (parts.next()?, parts.next()?, parts.next()?);
    (parts.next().is_none()
        && valid_scope(scope)
        && valid_name(name)
        && valid_version(version)
        && !version.ends_with(".zip"))
    .then(|| Op::Publish {
        scope: scope.into(),
        name: name.into(),
        version: version.into(),
    })
}

/// `<scope>/<name>/<name>-<version>.zip` → `(scope, name, version)`; `None`
/// for any other path.
pub fn layout(path: &str) -> Option<(&str, &str, &str)> {
    let mut parts = path.trim_start_matches('/').split('/');
    let (scope, name, file) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !valid_scope(scope) || !valid_name(name) {
        return None;
    }
    let version = file
        .strip_suffix(".zip")?
        .strip_prefix(name)?
        .strip_prefix('-')?;
    valid_version(version).then_some((scope, name, version))
}

/// Where Artifactory stores a release.
pub fn archive_path(scope: &str, name: &str, version: &str) -> String {
    format!("{scope}/{name}/{name}-{version}.zip")
}

/// The generated release list of a package.
pub fn index_path(scope: &str, name: &str) -> String {
    format!(".swift/{scope}/{name}/releases.json")
}

/// The package identifier of the registry API.
pub fn package_id(scope: &str, name: &str) -> String {
    format!("{scope}.{name}")
}

/// One indexed release.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub path: String,
    pub sha256: String,
}

/// `.swift/<scope>/<name>/releases.json`: the releases with their stored
/// path and archive checksum.
pub fn releases_doc(scope: &str, name: &str, releases: &[Release]) -> Value {
    let map: serde_json::Map<String, Value> = releases
        .iter()
        .map(|r| {
            (
                r.version.clone(),
                json!({
                    "url": format!("{scope}/{name}/{}", r.version),
                    "path": r.path,
                    "checksum": r.sha256,
                }),
            )
        })
        .collect();
    json!({ "id": package_id(scope, name), "releases": map })
}

/// A registry problem (`application/problem+json`).
pub fn problem(status: StatusCode, title: &str, detail: &str) -> Response {
    let body = json!({ "title": title, "status": status.as_u16(), "detail": detail });
    (
        status,
        [
            (header::CONTENT_TYPE, "application/problem+json"),
            (header::HeaderName::from_static("content-version"), "1"),
        ],
        body.to_string(),
    )
        .into_response()
}

fn registry_json(status: StatusCode, value: &Value) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::HeaderName::from_static("content-version"), "1"),
        ],
        value.to_string(),
    )
        .into_response()
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

/// The repository URLs a publish's `metadata` part declares.
pub fn repository_urls(metadata: &Value) -> Vec<String> {
    metadata
        .get("repositoryURLs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The `url` query parameter.
fn url_param(query: Option<&str>) -> Option<String> {
    query?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == "url").then(|| {
            urlencoding::decode(&v.replace('+', " "))
                .map(|s| s.into_owned())
                .unwrap_or_else(|_| v.to_string())
        })
    })
}

// ------------------------------------------------------------------ serve ----

/// Answer a swift request this module owns; `Err` hands it to the native
/// handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    // The API root is the client's login check (LANG-051).
    if rest.trim_matches('/').is_empty()
        && matches!(*request.method(), Method::GET | Method::HEAD | Method::POST)
        && hooks::repo(state, key)
            .await
            .is_some_and(|r| r.package_type == "swift")
    {
        return Ok(super::login_check(request.headers(), key).await);
    }
    let Some(op) = parse(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "swift")
    else {
        return Err(Box::new(request));
    };
    if let Op::Alias(native) = &op {
        return Ok(aliased(key, native, request).await);
    }
    let headers = request.headers().clone();
    if let Op::External(url) = &op {
        if repo.rclass == "virtual" {
            return Err(Box::new(request));
        }
        if let Err(resp) = readable(&headers, key).await {
            return Ok(resp);
        }
        return Ok(external(state, &repo, url).await);
    }
    if !hosted(&repo.rclass) {
        return Err(Box::new(request));
    }
    if let Err(resp) = readable(&headers, key).await {
        return Ok(resp);
    }
    Ok(match op {
        Op::Identifiers => {
            let url = url_param(request.uri().query()).unwrap_or_default();
            identifiers(state, &repo, &url).await
        }
        Op::Publish {
            scope,
            name,
            version,
        } => publish(state, &repo, &headers, (&scope, &name, &version), request).await,
        Op::Alias(_) | Op::External(_) => problem(StatusCode::NOT_FOUND, "Not Found", "Not found"),
    })
}

/// Serve `native` (the native spelling of the requested read) as if it had
/// been asked for, with the caller's credentials and `Accept`.
async fn aliased(key: &str, native: &str, request: Request) -> Response {
    let mut uri = format!("/artifactory/api/swift/{key}/{native}");
    if let Some(q) = request.uri().query() {
        uri.push('?');
        uri.push_str(q);
    }
    let headers = request.headers();
    let Some(mut sub) = sub_request(headers, request.method(), &uri) else {
        return problem(StatusCode::BAD_REQUEST, "Bad Request", "Invalid path");
    };
    for name in [header::ACCEPT, header::IF_NONE_MATCH, header::RANGE] {
        if let Some(v) = headers.get(&name) {
            sub.headers_mut().insert(name, v.clone());
        }
    }
    match selfupstream::oneshot(sub).await {
        Some(resp) if resp.status().is_success() || is_problem(&resp) => resp,
        // The registry API answers every error as a problem document.
        Some(resp) if resp.status() == StatusCode::NOT_FOUND => {
            problem(StatusCode::NOT_FOUND, "Not Found", "Not found")
        }
        Some(resp) => resp,
        None => problem(StatusCode::NOT_FOUND, "Not Found", "Not found"),
    }
}

/// Whether a response is already a registry problem document.
fn is_problem(resp: &Response) -> bool {
    resp.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("application/problem+json"))
}

/// `_external/<proto>/<host/path>`: refused on a hosted repository and on a
/// remote whose `externalDependenciesPatterns` do not cover the URL, else
/// the upstream URL's content.
async fn external(state: &SharedState, repo: &FmtRepo, url: &str) -> Response {
    if hosted(&repo.rclass) {
        return problem(
            StatusCode::BAD_REQUEST,
            "Bad Request",
            "External dependencies are not supported by a local repository",
        );
    }
    if !external_allowed(&repo.config, url) {
        return problem(
            StatusCode::FORBIDDEN,
            "Forbidden",
            &format!("URL is not configured as an external dependency: {url}"),
        );
    }
    let remote = match upstream::remote(state, &repo.key).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match upstream::fetch_url(state, &remote, url).await {
        Ok((body, content_type)) => (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                content_type.unwrap_or_else(|| "application/octet-stream".into()),
            )],
            body,
        )
            .into_response(),
        Err(resp) => resp,
    }
}

async fn identifiers(state: &SharedState, repo: &FmtRepo, url: &str) -> Response {
    if url.is_empty() {
        return problem(
            StatusCode::BAD_REQUEST,
            "Bad Request",
            "Missing required 'url' query parameter",
        );
    }
    let ids: Result<Vec<String>, _> = arsenal_store::query_scalar(
        "SELECT DISTINCT a.name FROM artifacts a \
         JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND m.format = 'swift' \
           AND (m.metadata->>'repository_url' = $2 \
                OR jsonb_exists(COALESCE(m.metadata->'swift_metadata'->'repositoryURLs', '[]'::jsonb), $2)) \
         ORDER BY a.name",
    )
    .bind(repo.id)
    .bind(url)
    .fetch_all(&state.db)
    .await;
    match ids {
        Ok(ids) if ids.is_empty() => problem(
            StatusCode::NOT_FOUND,
            "Not Found",
            &format!("No package identifiers found for '{url}'"),
        ),
        Ok(ids) => registry_json(StatusCode::OK, &json!({ "identifiers": ids })),
        Err(e) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            &e.to_string(),
        ),
    }
}

/// The answer to an archive that could not be held: `text`, or a server
/// error when the disk refused it.
fn held_refusal(e: spool::SpoolError, text: &str) -> Response {
    match e {
        spool::SpoolError::Disk(e) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            &e.to_string(),
        ),
        _ => problem(StatusCode::BAD_REQUEST, "Bad Request", text),
    }
}

/// The parts of a publish: the source archive and the optional metadata.
async fn publish_parts(request: Request) -> Result<(Bytes, Option<Value>), Response> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bad = |m: &str| problem(StatusCode::BAD_REQUEST, "Bad Request", m);
    if !content_type.contains("multipart/form-data") {
        let bytes = spool::hold(request.into_body(), MAX_ARCHIVE)
            .await
            .map_err(|e| held_refusal(e, "Source archive too large"))?;
        return Ok((bytes, None));
    }
    let boundary = multer::parse_boundary(&content_type).map_err(|_| bad("Invalid multipart"))?;
    let mut multipart = multer::Multipart::with_constraints(
        request.into_body().into_data_stream(),
        boundary,
        multer::Constraints::new()
            .size_limit(multer::SizeLimit::new().whole_stream(MAX_ARCHIVE as u64)),
    );
    let (mut archive, mut metadata) = (None, None);
    while let Some(part) = multipart
        .next_field()
        .await
        .map_err(|_| bad("Invalid multipart"))?
    {
        match part.name() {
            Some("source-archive") => {
                archive = Some(
                    spool::hold_stream(part, MAX_ARCHIVE)
                        .await
                        .map_err(|e| held_refusal(e, "Invalid multipart"))?,
                )
            }
            Some("metadata") => {
                // STREAMING-EXEMPT: the `metadata` part (release JSON), bounded by the multipart
                // whole-stream limit MAX_ARCHIVE; the `source-archive` part above is held
                // on disk (#1608)
                let b = part.bytes().await.map_err(|_| bad("Invalid multipart"))?;
                metadata =
                    Some(serde_json::from_slice(&b).map_err(|_| bad("Invalid release metadata"))?);
            }
            _ => {}
        }
    }
    let archive = archive.ok_or_else(|| bad("Missing source-archive"))?;
    Ok((archive, metadata))
}

async fn release_exists(
    state: &SharedState,
    repo_id: Uuid,
    id: &str,
    version: &str,
) -> Result<bool, String> {
    arsenal_store::query_scalar::<_, i64>(
        "SELECT count(*) FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
         AND LOWER(name) = LOWER($2) AND version = $3",
    )
    .bind(repo_id)
    .bind(id)
    .bind(version)
    .fetch_one(&state.db)
    .await
    .map(|n| n > 0)
    .map_err(|e| e.to_string())
}

/// A SwiftPM publish: deploy the source archive at Artifactory's layout
/// with the caller's credentials (the deploy hook indexes it), then record
/// the release metadata.
async fn publish(
    state: &SharedState,
    repo: &FmtRepo,
    headers: &HeaderMap,
    (scope, name, version): (&str, &str, &str),
    request: Request,
) -> Response {
    let (archive, metadata) = match publish_parts(request).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    if archive.is_empty() {
        return problem(
            StatusCode::BAD_REQUEST,
            "Bad Request",
            "Empty source archive",
        );
    }
    let id = package_id(scope, name);
    let path = archive_path(scope, name, version);
    let found = match release_exists(state, repo.id, &id, version).await {
        Ok(true) => true,
        Ok(false) => matches!(store::read(state, &repo.key, &path).await, Ok(Some(_))),
        Err(e) => {
            return problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal Server Error",
                &e,
            )
        }
    };
    if found {
        return problem(
            StatusCode::CONFLICT,
            "Release found",
            &format!("Release {version} of package {id} already exists"),
        );
    }
    if let Err(resp) = deploy_bytes(headers, &repo.key, &path, archive).await {
        return resp;
    }
    if let Some(metadata) = metadata {
        if let Err(e) = record_metadata(state, repo, &path, &metadata).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Swift release metadata not stored");
        }
    }
    registry_json(StatusCode::CREATED, &json!({}))
}

/// Keep the publish's `metadata` part with the indexed release (the native
/// release metadata serves it; identifiers read its repository URLs).
async fn record_metadata(
    state: &SharedState,
    repo: &FmtRepo,
    path: &str,
    metadata: &Value,
) -> Result<(), String> {
    let extra = json!({
        "swift_metadata": metadata,
        "repository_url": repository_urls(metadata).first(),
    });
    arsenal_store::query(
        "UPDATE artifact_metadata m SET metadata = m.metadata || $3 \
         FROM artifacts a WHERE a.id = m.artifact_id AND a.repository_id = $1 \
           AND a.path = $2 AND a.is_deleted = false AND m.format = 'swift'",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&extra)
    .execute(&state.db)
    .await
    .map(|_| ())
    .map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ hooks ----

/// Index the archive stored at `path` as a release, then rewrite the
/// package's `releases.json`. `Ok(false)` for anything that is not a
/// release at Artifactory's layout.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some((scope, name, version)) = layout(path) else {
        return Ok(false);
    };
    if !hosted(&repo.rclass) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let manifest = tokio::task::spawn_blocking(move || extract_manifest_from_zip(&bytes))
        .await
        .map_err(|e| e.to_string())?;
    let id = package_id(scope, name);
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&id)
    .bind(version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let metadata = json!({
        "scope": scope,
        "name": name,
        "version": version,
        "package_id": id,
        "manifest": manifest,
    });
    // Keep a publish's `swift_metadata` / `repository_url` on a reindex.
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'swift', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = \
           CASE WHEN artifact_metadata.format = 'swift' \
                THEN artifact_metadata.metadata || $2 ELSE $2 END, format = 'swift'",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    write_index(state, repo, scope, name).await?;
    Ok(true)
}

/// Rewrite `.swift/<scope>/<name>/releases.json`; remove it when no
/// release is left.
async fn write_index(
    state: &SharedState,
    repo: &FmtRepo,
    scope: &str,
    name: &str,
) -> Result<(), String> {
    let rows: Vec<(String, Option<String>, Option<String>)> = arsenal_store::query_as(
        "SELECT a.path, a.version, btrim(a.checksum_sha256::text) \
         FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND LOWER(a.name) = LOWER($2) \
           AND m.format = 'swift' \
         ORDER BY a.created_at, a.path",
    )
    .bind(repo.id)
    .bind(package_id(scope, name))
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let releases: Vec<Release> = rows
        .into_iter()
        .filter_map(|(path, version, sha256)| {
            Some(Release {
                version: version.filter(|v| !v.is_empty())?,
                path,
                sha256: sha256.unwrap_or_default(),
            })
        })
        .collect();
    let path = index_path(scope, name);
    if releases.is_empty() {
        return store::remove(state, &repo.key, &path).await;
    }
    let doc = releases_doc(scope, name, &releases);
    store::write(
        state,
        &repo.key,
        &path,
        Bytes::from(doc.to_string()),
        "application/json",
    )
    .await
}

/// The `(scope, name)` package a deleted path belonged to.
pub fn deleted_package(path: &str) -> Option<(&str, &str)> {
    if let Some((scope, name, _)) = layout(path) {
        return Some((scope, name));
    }
    let (scope, name) = path.trim_matches('/').split_once('/')?;
    (valid_scope(scope) && valid_name(name)).then_some((scope, name))
}

/// Hooks of `swift` repositories.
pub struct SwiftHooks;

#[async_trait]
impl FormatHooks for SwiftHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Swift release not indexed");
        }
    }

    async fn after_delete(&self, state: &SharedState, repo: &FmtRepo, path: &str) {
        let Some((scope, name)) = deleted_package(path) else {
            return;
        };
        if let Err(e) = write_index(state, repo, scope, name).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Swift index not rewritten");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        layout(path).map(|_| String::new())
    }

    /// Index every archive at the layout that has no swift metadata yet.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.path LIKE '%.zip' AND a.is_deleted = false \
               AND (m.artifact_id IS NULL OR m.format <> 'swift')",
        )
        .bind(repo.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for path in paths.iter().filter(|p| layout(p).is_some()) {
            index_stored(state, repo, path).await?;
        }
        Ok(())
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations() {
        assert_eq!(
            parse(&Method::PUT, "ep/pkg/1.0.0"),
            Some(Op::Publish {
                scope: "ep".into(),
                name: "pkg".into(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(parse(&Method::GET, "identifiers"), Some(Op::Identifiers));
        assert_eq!(parse(&Method::HEAD, "identifiers/"), Some(Op::Identifiers));
        assert_eq!(parse(&Method::GET, "ep/pkg/1.0.0"), None);
        assert_eq!(parse(&Method::PUT, "ep/pkg"), None);
        assert_eq!(parse(&Method::PUT, "ep/pkg/1.0.0.zip"), None);
        assert_eq!(parse(&Method::PUT, "ep/pkg/1.0.0/x"), None);
        assert_eq!(parse(&Method::PUT, "-ep/pkg/1.0.0"), None);
        assert_eq!(parse(&Method::PUT, "ep/pkg/../x"), None);
        assert_eq!(
            parse(&Method::GET, "ep/pkg.json"),
            Some(Op::Alias("ep/pkg".into()))
        );
        assert_eq!(
            parse(&Method::GET, "ep/pkg/1.0.0.json"),
            Some(Op::Alias("ep/pkg/1.0.0".into()))
        );
        assert_eq!(
            parse(&Method::GET, "ep/pkg/pkg-1.2.0.zip"),
            Some(Op::Alias("ep/pkg/1.2.0.zip".into()))
        );
        assert_eq!(parse(&Method::GET, "ep/pkg/1.2.0.zip"), None);
        assert_eq!(parse(&Method::GET, "ep/pkg"), None);
        assert_eq!(parse(&Method::GET, "ep/pkg/1.0.0/Package.swift"), None);
        assert_eq!(
            parse(&Method::GET, "_external/https/github.com/apple/x"),
            Some(Op::External("https://github.com/apple/x".into()))
        );
        assert_eq!(parse(&Method::GET, "_external/ftp/h/x"), None);
        assert_eq!(parse(&Method::GET, "_external/https/h/../x"), None);
    }

    #[test]
    fn external_patterns_gate_the_url() {
        let url = "https://github.com/apple/swift-argument-parser";
        let on = json!({"externalDependenciesEnabled": true,
                        "externalDependenciesPatterns": ["**/github.com/**"]});
        assert!(external_allowed(&on, url));
        assert!(!external_allowed(&on, "https://gitlab.com/a/b"));
        let off = json!({"externalDependenciesEnabled": false,
                         "externalDependenciesPatterns": ["**/github.com/**"]});
        assert!(!external_allowed(&off, url));
        assert!(!external_allowed(
            &json!({"externalDependenciesEnabled": true}),
            url
        ));
        let text = json!({"externalDependenciesEnabled": true,
                          "externalDependenciesPatterns": "x/**, github.com/**"});
        assert!(external_allowed(&text, url));
    }

    #[test]
    fn scopes_names_versions() {
        assert!(valid_scope("ep-1"));
        assert!(!valid_scope("ep-"));
        assert!(!valid_scope("e.p"));
        assert!(!valid_scope(&"a".repeat(40)));
        assert!(valid_name("Ep_lib-2"));
        assert!(!valid_name("_ep"));
        assert!(!valid_name(".swift"));
        assert!(valid_version("1.0.0-beta.1+b5"));
        assert!(!valid_version(".."));
        assert!(!valid_version(""));
    }

    #[test]
    fn only_the_artifactory_layout_is_indexed() {
        assert_eq!(layout("ep/n/n-1.2.0.zip"), Some(("ep", "n", "1.2.0")));
        assert_eq!(
            layout("/ep/n/n-1.2.0-rc.1.zip"),
            Some(("ep", "n", "1.2.0-rc.1"))
        );
        assert_eq!(layout("ep/n/1.2.0/n.zip"), None);
        assert_eq!(layout("ep/n/other-1.2.0.zip"), None);
        assert_eq!(layout("ep/n/n-.zip"), None);
        assert_eq!(layout("ep/n/n-1.2.0.tar.gz"), None);
        assert_eq!(layout(".swift/ep/n-1.zip"), None);
        assert_eq!(archive_path("ep", "n", "1.0.0"), "ep/n/n-1.0.0.zip");
        assert_eq!(index_path("ep", "n"), ".swift/ep/n/releases.json");
        assert_eq!(SwiftHooks.index_scope("ep/n/n-1.zip"), Some(String::new()));
        assert_eq!(SwiftHooks.index_scope("ep/n/x.zip"), None);
        assert_eq!(deleted_package("ep/n/n-1.zip"), Some(("ep", "n")));
        assert_eq!(deleted_package("ep/n/"), Some(("ep", "n")));
        assert_eq!(deleted_package("ep"), None);
    }

    #[test]
    fn releases_docs_map_versions() {
        let r = |v: &str| Release {
            version: v.into(),
            path: archive_path("ep", "n", v),
            sha256: "ab".into(),
        };
        let doc = releases_doc("ep", "n", &[r("1.0.0"), r("1.1.0")]);
        assert_eq!(doc["id"], "ep.n");
        assert_eq!(doc["releases"]["1.1.0"]["path"], "ep/n/n-1.1.0.zip");
        assert_eq!(doc["releases"]["1.0.0"]["checksum"], "ab");
        assert_eq!(doc["releases"]["1.0.0"]["url"], "ep/n/1.0.0");
    }

    #[test]
    fn metadata_and_query() {
        let m = json!({"repositoryURLs": ["https://a/b", 3, "git@a:b"]});
        assert_eq!(repository_urls(&m), vec!["https://a/b", "git@a:b"]);
        assert!(repository_urls(&json!({})).is_empty());
        assert_eq!(
            url_param(Some("x=1&url=https%3A%2F%2Fgithub.com%2Fep%2Fn")).as_deref(),
            Some("https://github.com/ep/n")
        );
        assert_eq!(
            url_param(Some("url=https://github.com/ep/n")).as_deref(),
            Some("https://github.com/ep/n")
        );
        assert_eq!(url_param(Some("x=1")), None);
        assert_eq!(url_param(None), None);
    }

    #[tokio::test]
    async fn problems_are_problem_json() {
        let resp = problem(StatusCode::CONFLICT, "Release found", "dup");
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
        assert_eq!(resp.headers()["content-version"], "1");
        let body: Value = serde_json::from_str(&super::super::body_text(resp).await).unwrap();
        assert_eq!(body["title"], "Release found");
        assert_eq!(body["status"], 409);
        let resp = registry_json(StatusCode::CREATED, &json!({}));
        assert_eq!(resp.status(), StatusCode::CREATED);
        assert_eq!(super::super::body_text(resp).await, "{}");
    }

    fn form(parts: &[(&str, &[u8])]) -> Request {
        let mut body = Vec::new();
        for (name, data) in parts {
            body.extend_from_slice(
                format!("--XX\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                    .as_bytes(),
            );
            body.extend_from_slice(data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"--XX--\r\n");
        Request::builder()
            .method(Method::PUT)
            .uri("/x")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=XX")
            .body(axum::body::Body::from(body))
            .unwrap()
    }

    #[tokio::test]
    async fn publish_parts_read_archive_and_metadata() {
        let (a, m) = publish_parts(form(&[
            ("source-archive", b"zip"),
            ("metadata", br#"{"repositoryURLs":["u"]}"#),
        ]))
        .await
        .unwrap();
        assert_eq!(&a[..], b"zip");
        assert_eq!(repository_urls(&m.unwrap()), vec!["u"]);
        let (a, m) = publish_parts(form(&[("source-archive", b"z")]))
            .await
            .unwrap();
        assert_eq!(&a[..], b"z");
        assert!(m.is_none());
        assert!(publish_parts(form(&[("metadata", b"{}")])).await.is_err());
        assert!(
            publish_parts(form(&[("source-archive", b"z"), ("metadata", b"nope")]))
                .await
                .is_err()
        );
        let raw = Request::builder()
            .method(Method::PUT)
            .uri("/x")
            .body(axum::body::Body::from("raw"))
            .unwrap();
        let (a, m) = publish_parts(raw).await.unwrap();
        assert_eq!(&a[..], b"raw");
        assert!(m.is_none());
    }
}
