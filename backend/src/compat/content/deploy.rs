//! Artifactory deploy semantics in front of the native upload handlers
//! (PLAN 1.4 `deploy.rs`):
//!
//! - `X-Checksum-Sha1` / `-Md5` / `-Sha256` / `X-Checksum` are verified
//!   against the body before anything is stored; a mismatch is `409`
//!   (REQ-CLI-008/009, REQ-MAVEN-007);
//! - `X-Checksum-Deploy: true` creates the item from content the system
//!   already holds, `404` when it holds none (REQ-CLI-011/012);
//! - `X-Explode-Archive: true` stores the entries of a zip under the target's
//!   folder instead of the zip (REQ-CLI-013);
//! - matrix parameters (`<path>;k=v1,v2`) become properties (REQ-CLI-010);
//! - a successful deploy answers the item-created JSON with `Location`
//!   (REQ-REPOS-026, REQ-MAVEN-004), and a download carries the
//!   `X-Checksum-*` / `X-Artifactory-Filename` headers.
//!
//! The internal `/compat-deploy/<key>/<path>` route sits behind the same
//! visibility, upload-admission, quota and body-limit layers as the native
//! upload routes; its handler then calls the native Maven or generic upload
//! handler directly (no second admission), with the caller's identity.

use std::path::{Path as FsPath, PathBuf};

use axum::{
    body::Body,
    extract::{ConnectInfo, OriginalUri, Request, State},
    http::{header, request::Parts, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Extension, Router,
};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::api::handlers::proxy_helpers;
use crate::api::middleware::auth::AuthExtension;
use crate::api::middleware::tracing::CorrelationId;
use crate::api::SharedState;
use crate::services::artifact_service::ContentDigests;
use crate::util::bounded_archive;

use super::super::digests;
use super::super::error::ArtifactoryError;
use super::super::maven::{self as maven_rules, Overwrite};
use super::super::security::path_grants::{self, PathGrant};
use super::access;
pub use super::rewrite::DEPLOY_PREFIX;
use super::rewrite::GENERIC_WRITE_PREFIX;

/// Marks a response whose deploy stored archive entries, not the target
/// itself: the dispatcher then answers `200` with no item-created body.
#[derive(Debug, Clone, Copy)]
pub struct Exploded;

/// The routers the deploy handler calls into.
#[derive(Clone)]
pub struct DeployRouters {
    /// Native upload handlers with no layers (the deploy route already
    /// passed them): `/maven/...` and [`GENERIC_WRITE_PREFIX`]`/...`.
    pub raw: Router,
    /// The layered format routes, for reading checksum-deploy sources with
    /// the caller's own credentials.
    pub read: Router,
}

// ------------------------------------------------------------ pure parts ----

/// Properties as `(key, values)` in first-seen key order.
pub type Properties = Vec<(String, Vec<String>)>;

/// Split matrix parameters off a still percent-encoded repository path:
/// `d/f.txt;k1=v1;k2=a,b` → (`d/f.txt`, `[k1=[v1], k2=[a,b]]`). Keys and
/// values are percent-decoded; `,` separates values. Parameters may follow
/// any segment.
pub fn split_matrix(raw: &str) -> (String, Properties) {
    let mut props: Properties = Vec::new();
    let segments: Vec<&str> = raw
        .split('/')
        .map(|segment| {
            let mut parts = segment.split(';');
            let name = parts.next().unwrap_or_default();
            for param in parts.filter(|p| !p.is_empty()) {
                let (k, v) = param.split_once('=').unwrap_or((param, ""));
                let key = decode(k);
                if key.is_empty() {
                    continue;
                }
                let values: Vec<String> = v.split(',').map(decode).collect();
                match props.iter_mut().find(|(existing, _)| *existing == key) {
                    Some((_, vs)) => vs.extend(values),
                    None => props.push((key, values)),
                }
            }
            name
        })
        .collect();
    (segments.join("/"), props)
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

/// The checksums a deploy declares.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Declared {
    pub sha1: Option<String>,
    pub md5: Option<String>,
    pub sha256: Option<String>,
}

impl Declared {
    /// From `X-Checksum-Sha1/-Md5/-Sha256` and the untyped `X-Checksum`
    /// (typed by its length). A value that is not hex of a known length is a
    /// client error.
    pub fn from_headers(headers: &HeaderMap) -> Result<Self, String> {
        let get = |name: &str| -> Result<Option<String>, String> {
            match headers.get(name) {
                None => Ok(None),
                Some(v) => {
                    let v = v
                        .to_str()
                        .map_err(|_| format!("Invalid {name} header"))?
                        .trim()
                        .to_ascii_lowercase();
                    if v.is_empty() {
                        Ok(None)
                    } else if v.bytes().all(|b| b.is_ascii_hexdigit()) {
                        Ok(Some(v))
                    } else {
                        Err(format!("Invalid {name} header: not a hex digest"))
                    }
                }
            }
        };
        let mut d = Self {
            sha1: get("x-checksum-sha1")?,
            md5: get("x-checksum-md5")?,
            sha256: get("x-checksum-sha256")?,
        };
        if let Some(any) = get("x-checksum")? {
            let slot = match any.len() {
                40 => &mut d.sha1,
                32 => &mut d.md5,
                64 => &mut d.sha256,
                _ => return Err("Invalid X-Checksum header: unknown digest length".into()),
            };
            slot.get_or_insert(any);
        }
        Ok(d)
    }

    pub fn any(&self) -> bool {
        self.sha1.is_some() || self.md5.is_some() || self.sha256.is_some()
    }

    /// The first declared checksum the content does not match.
    pub fn mismatch(&self, digests: &ContentDigests) -> Option<String> {
        [
            ("SHA-1", &self.sha1, &digests.sha1),
            ("MD5", &self.md5, &digests.md5),
            ("SHA-256", &self.sha256, &digests.sha256),
        ]
        .into_iter()
        .find_map(|(name, declared, actual)| {
            declared
                .as_ref()
                .filter(|d| !d.eq_ignore_ascii_case(actual))
                .map(|d| {
                    format!("Checksum error: received {name} '{d}' but the content has '{actual}'")
                })
        })
    }
}

/// Whether a header is set to `true` (case-insensitive).
pub fn truthy(headers: &HeaderMap, name: &str) -> bool {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// The folder of a repository path, with a trailing `/` (empty at the root).
fn parent_folder(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "",
    }
}

/// The repository paths the entries of an archive exploded into `folder`
/// (still percent-encoded, with its trailing slash) are stored at.
fn entry_paths(folder: &str, entries: &[(String, PathBuf)]) -> Vec<String> {
    let folder = decode(folder);
    entries
        .iter()
        .map(|(rel, _)| format!("{folder}{rel}"))
        .collect()
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// A stored item as the deploy and storage APIs describe it.
#[derive(Debug, Clone)]
pub struct Item {
    pub path: String,
    pub size: i64,
    pub sha1: Option<String>,
    pub md5: Option<String>,
    pub sha256: String,
    pub mime_type: String,
    pub created: chrono::DateTime<chrono::Utc>,
    pub created_by: Option<String>,
}

/// The item-created body (REQ-REPOS-026). `base` is `<host>/artifactory`.
pub fn created_body(base: &str, key: &str, item: &Item) -> Value {
    let path = item.path.trim_start_matches('/');
    let download = format!("{base}/{key}/{}", encode_path(path));
    let checksums = json!({
        "sha1": item.sha1.as_deref().map(str::trim),
        "md5": item.md5.as_deref().map(str::trim),
        "sha256": item.sha256.trim(),
    });
    json!({
        "repo": key,
        "path": format!("/{path}"),
        "created": item.created.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "createdBy": item.created_by,
        "downloadUri": download,
        "mimeType": item.mime_type,
        "size": item.size.to_string(),
        "checksums": checksums,
        "originalChecksums": checksums,
        "uri": format!("{base}/api/storage/{key}/{}", encode_path(path)),
    })
}

// --------------------------------------------------------------- database ----

/// The live item at `path` (decoded, no leading slash) of repository `key`,
/// its SHA-1/MD5 computed and stored when missing (plan 1.3): inline up to
/// [`digests::LAZY_MAX_BYTES`], in the background above that.
pub async fn find_item(state: &SharedState, key: &str, path: &str) -> Option<Item> {
    type Row = (
        uuid::Uuid,
        String,
        i64,
        Option<String>,
        Option<String>,
        String,
        String,
        chrono::DateTime<chrono::Utc>,
        Option<String>,
    );
    let row: Option<Row> = arsenal_store::query_as(
        "SELECT a.id, a.path, a.size_bytes, a.checksum_sha1::text, a.checksum_md5::text, \
                a.checksum_sha256::text, a.content_type, a.updated_at, u.username \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         LEFT JOIN users u ON u.id = a.uploaded_by \
         WHERE r.key = $1 AND a.path = $2 AND a.is_deleted = false",
    )
    .bind(key)
    .bind(path.trim_start_matches('/'))
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let (id, path, size, mut sha1, mut md5, sha256, mime_type, created, created_by) = row?;
    if sha1.is_none() || md5.is_none() {
        if size <= digests::LAZY_MAX_BYTES {
            if let Some((s, m)) = digests::ensure(
                &state.db,
                &state.storage_registry,
                id,
                Some(digests::LAZY_MAX_BYTES),
            )
            .await
            {
                sha1 = Some(s);
                md5 = Some(m);
            }
        } else {
            digests::spawn_ensure(state.db.clone(), state.storage_registry.clone(), id);
        }
    }
    Some(Item {
        path,
        size,
        sha1,
        md5,
        sha256,
        mime_type,
        created,
        created_by,
    })
}

/// Set (replace) properties on `path` of repository `key`.
pub async fn set_properties(
    db: &arsenal_store::StorePool,
    key: &str,
    path: &str,
    props: &Properties,
) -> Result<(), arsenal_store::Error> {
    let path = path.trim_start_matches('/');
    let mut tx = db.begin().await?;
    for (k, values) in props {
        arsenal_store::query(
            "DELETE FROM compat_properties WHERE path = $2 AND key = $3 \
             AND repository_id = (SELECT id FROM repositories WHERE key = $1)",
        )
        .bind(key)
        .bind(path)
        .bind(k)
        .execute(&mut *tx)
        .await?;
        for v in values {
            arsenal_store::query(
                "INSERT INTO compat_properties (repository_id, path, key, value) \
                 SELECT id, $2, $3, $4 FROM repositories WHERE key = $1 \
                 ON CONFLICT DO NOTHING",
            )
            .bind(key)
            .bind(path)
            .bind(k)
            .bind(v)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await
}

/// Add `X-Checksum-*` and `X-Artifactory-Filename` to a download of a stored
/// item, where the native route did not set them.
pub async fn add_download_headers(
    state: &SharedState,
    key: &str,
    path: &str,
    headers: &mut HeaderMap,
) {
    if headers.contains_key("x-checksum-sha1") && headers.contains_key("x-artifactory-filename") {
        return;
    }
    let Some(item) = find_item(state, key, path).await else {
        return;
    };
    let mut set = |name: &'static str, value: Option<&str>| {
        let name = HeaderName::from_static(name);
        if headers.contains_key(&name) {
            return;
        }
        if let Some(v) = value.and_then(|v| HeaderValue::from_str(v.trim()).ok()) {
            headers.insert(name, v);
        }
    };
    set("x-checksum-sha1", item.sha1.as_deref());
    set("x-checksum-md5", item.md5.as_deref());
    set("x-checksum-sha256", Some(&item.sha256));
    let file = item.path.rsplit('/').next().unwrap_or_default();
    set("x-artifactory-filename", Some(file));
    set(
        "last-modified",
        Some(&super::listing::http_date(item.created)),
    );
}

// ---------------------------------------------------------------- handler ----

/// `PUT /compat-deploy/<key>/<path>`: behind the native layer stack.
pub async fn deploy(
    State(state): State<SharedState>,
    Extension(routers): Extension<DeployRouters>,
    request: Request,
) -> Response {
    let (mut parts, body) = request.into_parts();
    let rest = nested_rest(parts.uri.path()).to_string();
    let (key, path) = rest.split_once('/').unwrap_or((rest.as_str(), ""));
    let key = decode(key);
    let maven = super::lookup(&state, &key)
        .await
        .is_some_and(|k| matches!(k.format.as_str(), "maven" | "gradle"));
    let target = if maven {
        format!("/maven/{rest}")
    } else {
        format!("{GENERIC_WRITE_PREFIX}/{rest}")
    };
    let declared = match Declared::from_headers(&parts.headers) {
        Ok(d) => d,
        Err(message) => return ArtifactoryError::bad_request(message).into_response(),
    };

    let rules = match maven {
        true => maven_rules::load_rules(&state.db, &key).await,
        false => None,
    };
    let file = decode(path);
    if let Some(message) = rules.and_then(|r| r.kind_refusal(&key, &file)) {
        return ArtifactoryError::new(maven_rules::REFUSAL_STATUS, message).into_response();
    }

    // REQ-SECURITY-029: decided here, behind the native visibility
    // middleware, from the principal it resolved (finding 7).
    if let Err(refusal) = access::overwrite(&state, &mut parts, &key, &file, maven).await {
        return refusal;
    }
    if truthy(&parts.headers, "x-explode-archive") {
        return explode(&state, &routers.raw, &parts, body, maven, &key, path).await;
    }
    let checksum_deploy = truthy(&parts.headers, "x-checksum-deploy");
    let body = match rules.filter(|r| !checksum_deploy && r.checks_pom(&file)) {
        Some(_) => match pom_checked(&file, body).await {
            Ok(body) => body,
            Err(resp) => return resp,
        },
        None => body,
    };
    let body = if checksum_deploy {
        match checksum_source(&state, &routers.read, &parts, &declared).await {
            Ok(body) => body,
            Err(resp) => return resp,
        }
    } else if declared.any() {
        body
    } else {
        let len = parts
            .headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        return forward(&routers.raw, &parts, &target, body, len).await;
    };
    // Spool, verify, then hand the verified bytes to the native handler.
    let (staged, digests) = match proxy_helpers::stage_stream_content_addressed(
        &state,
        body.into_data_stream(),
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    if let Some(message) = declared.mismatch(&digests) {
        return ArtifactoryError::new(StatusCode::CONFLICT, message).into_response();
    }
    let stream = match proxy_helpers::open_staged_upload_stream(&staged).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let size = staged.size_bytes().max(0) as u64;
    let response = forward(
        &routers.raw,
        &parts,
        &target,
        Body::from_stream(stream),
        Some(size),
    )
    .await;
    drop(staged);
    response
}

/// REQ-MAVEN-016: buffer a deployed `.pom` (bounded), refuse it with `409`
/// when its coordinates disagree with its path, and hand the same bytes on.
async fn pom_checked(path: &str, body: Body) -> Result<Body, Response> {
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a POM is a small XML document, capped at POM_CHECK_CAP
    let bytes = axum::body::to_bytes(body, maven_rules::POM_CHECK_CAP)
        .await
        .map_err(|_| {
            ArtifactoryError::new(
                maven_rules::REFUSAL_STATUS,
                format!("The POM '{path}' is too large to check for consistency."),
            )
            .into_response()
        })?;
    match maven_rules::pom_refusal(path, &bytes) {
        Some(message) => {
            Err(ArtifactoryError::new(maven_rules::REFUSAL_STATUS, message).into_response())
        }
        None => Ok(Body::from(bytes)),
    }
}

/// The `<key>/<path>` part of a deploy URI. Under `nest` axum hands the
/// handler the path with [`DEPLOY_PREFIX`] already stripped; a direct call
/// still carries it.
fn nested_rest(uri_path: &str) -> &str {
    uri_path
        .strip_prefix(DEPLOY_PREFIX)
        .unwrap_or(uri_path)
        .trim_start_matches('/')
}

/// Headers never handed on to the native handler: the body is replaced, and
/// the deploy directives are consumed here.
const CONSUMED: [&str; 5] = [
    "content-length",
    "transfer-encoding",
    "expect",
    "x-checksum-deploy",
    "x-explode-archive",
];

/// Call a native handler as the caller, with `body` replacing the request
/// body (`len` its length when known).
async fn forward(
    raw: &Router,
    parts: &Parts,
    target: &str,
    body: Body,
    len: Option<u64>,
) -> Response {
    let uri = match parts.uri.query() {
        Some(q) => format!("{target}?{q}"),
        None => target.to_string(),
    };
    let Ok(uri) = uri.parse::<axum::http::Uri>() else {
        return ArtifactoryError::bad_request("Invalid request path").into_response();
    };
    let mut request = Request::new(body);
    *request.method_mut() = parts.method.clone();
    *request.uri_mut() = uri;
    let headers = request.headers_mut();
    for (name, value) in parts.headers.iter() {
        if !CONSUMED.contains(&name.as_str()) {
            headers.append(name.clone(), value.clone());
        }
    }
    if let Some(len) = len {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    }
    copy_identity(&parts.extensions, request.extensions_mut());
    match raw.clone().oneshot(request).await {
        Ok(r) => r,
        Err(never) => match never {},
    }
}

/// What the native handlers read from the layers: the resolved caller, the
/// peer address and the correlation id.
fn copy_identity(from: &axum::http::Extensions, to: &mut axum::http::Extensions) {
    if let Some(a) = from.get::<Option<AuthExtension>>() {
        to.insert(a.clone());
    }
    if let Some(a) = from.get::<AuthExtension>() {
        to.insert(a.clone());
    }
    if let Some(ci) = from.get::<ConnectInfo<std::net::SocketAddr>>() {
        to.insert(*ci);
    }
    if let Some(id) = from.get::<CorrelationId>() {
        to.insert(id.clone());
    }
    if let Some(o) = from.get::<OriginalUri>() {
        to.insert(o.clone());
    }
    if let Some(o) = from.get::<Overwrite>() {
        to.insert(*o);
    }
}

/// The content a checksum deploy names, read through the native download
/// routes with the caller's credentials, so only content the caller may read
/// can be deployed by checksum.
async fn checksum_source(
    state: &SharedState,
    read: &Router,
    parts: &Parts,
    declared: &Declared,
) -> Result<Body, Response> {
    let missing = || {
        let mut resp = ArtifactoryError::not_found(format!(
            "Checksum deploy failed: no item with checksum {} is stored",
            declared
                .sha1
                .as_deref()
                .or(declared.sha256.as_deref())
                .unwrap_or("")
        ))
        .into_response();
        resp.extensions_mut().insert(access::ChecksumMiss);
        resp
    };
    if declared.sha1.is_none() && declared.sha256.is_none() {
        return Err(ArtifactoryError::bad_request(
            "Checksum deploy requires X-Checksum-Sha1 or X-Checksum-Sha256",
        )
        .into_response());
    }
    let candidates: Vec<(String, String, String)> = arsenal_store::query_as(
        "SELECT r.key, r.format::text, a.path FROM artifacts a \
         JOIN repositories r ON r.id = a.repository_id \
         WHERE ($1::text IS NULL OR a.checksum_sha1 = $1) \
           AND ($2::text IS NULL OR a.checksum_sha256 = $2) \
           AND a.is_deleted = false AND r.repo_type::text <> 'virtual' \
           AND r.key NOT LIKE '~%' \
         ORDER BY a.created_at LIMIT 8",
    )
    .bind(declared.sha1.as_deref())
    .bind(declared.sha256.as_deref())
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    for (key, format, path) in candidates {
        let prefix = if matches!(format.as_str(), "maven" | "gradle") {
            "/maven"
        } else {
            "/general"
        };
        let uri = format!(
            "{prefix}/{}/{}",
            urlencoding::encode(&key),
            encode_path(&path)
        );
        let Ok(uri) = uri.parse::<axum::http::Uri>() else {
            continue;
        };
        let mut request = Request::new(Body::empty());
        *request.method_mut() = Method::GET;
        *request.uri_mut() = uri;
        for name in [
            header::AUTHORIZATION,
            header::COOKIE,
            HeaderName::from_static("x-api-key"),
            HeaderName::from_static("x-jfrog-art-api"),
        ] {
            if let Some(v) = parts.headers.get(&name) {
                request.headers_mut().insert(name, v.clone());
            }
        }
        if let Some(ci) = parts.extensions.get::<ConnectInfo<std::net::SocketAddr>>() {
            request.extensions_mut().insert(*ci);
        }
        // The candidate is read under the grant of its own path, not the
        // deploy path's: an excluded file must not be copied by checksum
        // (finding 3 of the 2026-11-24b review).
        let response = match candidate_grant(path_grants::current(), &path)
            .scope(read.clone().oneshot(request))
            .await
        {
            Ok(r) => r,
            Err(never) => match never {},
        };
        if response.status() == StatusCode::OK {
            return Ok(response.into_body());
        }
    }
    Err(missing())
}

/// The path-scoped grant a checksum deploy reads `candidate` under: the
/// request's grant re-resolved for the candidate's path, or nothing (which
/// shadows the deploy path's grant) when the request holds none.
fn candidate_grant(current: Option<PathGrant>, candidate: &str) -> PathGrant {
    current.map(|g| g.for_path(candidate)).unwrap_or_default()
}

/// `X-Explode-Archive: true`: store every file of the zip body under the
/// target's folder; the zip itself is not stored.
async fn explode(
    state: &SharedState,
    raw: &Router,
    parts: &Parts,
    body: Body,
    maven: bool,
    key: &str,
    raw_path: &str,
) -> Response {
    let (staged, _) =
        match proxy_helpers::stage_stream_content_addressed(state, body.into_data_stream()).await {
            Ok(s) => s,
            Err(resp) => return resp,
        };
    let zip_path = staged.path().to_path_buf();
    let scratch = match tempfile::Builder::new()
        .prefix("compat-explode-")
        .tempdir_in(zip_path.parent().unwrap_or(FsPath::new(".")))
    {
        Ok(d) => d,
        Err(e) => return proxy_helpers::internal_error("Explode scratch directory", e),
    };
    let budget = match state.config.max_upload_size_bytes {
        0 => bounded_archive::max_ingest_decompressed_bytes(),
        n => n,
    };
    let dir = scratch.path().to_path_buf();
    let extracted = tokio::task::spawn_blocking(move || {
        bounded_archive::with_ingest_extraction(|| extract_zip(&zip_path, &dir, budget))
    })
    .await;
    let entries = match extracted {
        Ok(Ok(Ok(entries))) => entries,
        Ok(Ok(Err(message))) => return ArtifactoryError::bad_request(message).into_response(),
        Ok(Err(e)) => return e.into_response(),
        Err(e) => return proxy_helpers::internal_error("Explode archive", e),
    };
    drop(staged);

    let folder = parent_folder(raw_path);
    // Finding 2 of the 2026-11-23 review: a path-scoped grant was decided
    // for the zip's path; every entry needs its own before anything is
    // written, else the whole explode is refused.
    let grant = path_grants::current();
    if let Some(grant) = grant.as_ref().filter(|g| g.source.is_some()) {
        let paths = entry_paths(folder, &entries);
        let Some((repo_uuid, _)) = super::copy::repo_id(state, key).await else {
            return ArtifactoryError::not_found(format!("Repository '{key}' not found"))
                .into_response();
        };
        // Outside the zip's scope: the native check must not see its grant.
        let refusal = path_grants::outside(access::refuse_ungranted(
            state, grant, repo_uuid, "write", key, &paths,
        ))
        .await;
        if let Some(refusal) = refusal {
            return refusal;
        }
    }
    let prefix = if maven {
        "/maven".to_string()
    } else {
        GENERIC_WRITE_PREFIX.to_string()
    };
    let mut parts_no_sums = parts.clone_without_body();
    for name in [
        "x-checksum",
        "x-checksum-sha1",
        "x-checksum-md5",
        "x-checksum-sha256",
    ] {
        parts_no_sums.headers.remove(name);
    }
    parts_no_sums.headers.remove(header::CONTENT_TYPE);
    for (rel, file) in entries {
        let target = format!(
            "{prefix}/{}/{folder}{}",
            urlencoding::encode(key),
            encode_path(&rel)
        );
        let (len, stream) = match tokio::fs::File::open(&file).await {
            Ok(f) => {
                let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
                (len, tokio_util::io::ReaderStream::new(f))
            }
            Err(e) => return proxy_helpers::internal_error("Explode entry", e),
        };
        let send = forward(
            raw,
            &parts_no_sums,
            &target,
            Body::from_stream(stream),
            Some(len),
        );
        // Each entry is written under its own grant, not the zip's.
        let response = match &grant {
            Some(g) => {
                g.for_path(&format!("{}{rel}", decode(folder)))
                    .scope(send)
                    .await
            }
            None => send.await,
        };
        if !response.status().is_success() {
            return response;
        }
    }
    let mut response = StatusCode::OK.into_response();
    response.extensions_mut().insert(Exploded);
    response
}

/// `Parts` is not `Clone`; the deploy only needs its request line, headers
/// and the identity extensions.
pub(crate) trait CloneParts {
    fn clone_without_body(&self) -> Parts;
}

impl CloneParts for Parts {
    fn clone_without_body(&self) -> Parts {
        let mut request = Request::new(());
        *request.method_mut() = self.method.clone();
        *request.uri_mut() = self.uri.clone();
        *request.version_mut() = self.version;
        *request.headers_mut() = self.headers.clone();
        copy_identity(&self.extensions, request.extensions_mut());
        request.into_parts().0
    }
}

/// Unpack the files of a zip into `dir`, bounded by the entry-count cap and
/// a total decompressed-byte `budget`. Returns `(relative path, file)` per
/// file entry; directory entries are skipped.
fn extract_zip(zip: &FsPath, dir: &FsPath, budget: u64) -> Result<Vec<(String, PathBuf)>, String> {
    use std::io::Read;
    let file = std::fs::File::open(zip).map_err(|e| format!("Cannot read the archive: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("The body is not a zip archive: {e}"))?;
    bounded_archive::check_zip_entry_count(&archive).map_err(|e| e.to_string())?;
    let mut remaining = budget;
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Unreadable archive entry: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|e| format!("Unreadable archive entry name: {e}"))?
            .into_owned();
        let rel = entry
            .enclosed_name()
            .filter(|_| !bounded_archive::is_unsafe_archive_entry_name(&name))
            .ok_or_else(|| format!("Unsafe archive entry name '{name}'"))?;
        let rel_text: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or_else(|| format!("Archive entry name is not UTF-8: '{name}'"))?;
        let rel_text = rel_text.join("/");
        if rel_text.is_empty() {
            continue;
        }
        let dest = dir.join(format!("e{i}"));
        let mut writer =
            std::fs::File::create(&dest).map_err(|e| format!("Cannot unpack '{name}': {e}"))?;
        let copied = std::io::copy(&mut (&mut entry).take(remaining + 1), &mut writer)
            .map_err(|e| format!("Cannot unpack '{name}': {e}"))?;
        if copied > remaining {
            return Err("The archive expands beyond the upload size limit".into());
        }
        remaining -= copied;
        out.push((rel_text, dest));
    }
    Ok(out)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    fn digests() -> ContentDigests {
        ContentDigests {
            sha256: "a".repeat(64),
            sha1: "b".repeat(40),
            md5: "c".repeat(32),
        }
    }

    #[test]
    fn matrix_params_become_decoded_multi_value_properties() {
        let (path, props) = split_matrix("m/f.txt;k1=v1;k2=a,b;sp=x%20y");
        assert_eq!(path, "m/f.txt");
        assert_eq!(
            props,
            vec![
                ("k1".to_string(), vec!["v1".to_string()]),
                ("k2".to_string(), vec!["a".to_string(), "b".to_string()]),
                ("sp".to_string(), vec!["x y".to_string()]),
            ]
        );
        let (path, props) = split_matrix("d;a=1/f.txt;a=2;flag");
        assert_eq!(path, "d/f.txt");
        assert_eq!(
            props,
            vec![
                ("a".to_string(), vec!["1".to_string(), "2".to_string()]),
                ("flag".to_string(), vec![String::new()]),
            ]
        );
        assert_eq!(
            split_matrix("plain/f.txt"),
            ("plain/f.txt".to_string(), vec![])
        );
        assert_eq!(split_matrix("f;=x").1, vec![]);
    }

    #[test]
    fn declared_checksums_come_from_typed_and_untyped_headers() {
        let d = Declared::from_headers(&headers(&[
            ("x-checksum-sha1", "B".repeat(40).as_str()),
            ("x-checksum", "a".repeat(64).as_str()),
        ]))
        .unwrap();
        assert_eq!(d.sha1, Some("b".repeat(40)));
        assert_eq!(d.sha256, Some("a".repeat(64)));
        assert!(d.any());
        assert_eq!(d.mismatch(&digests()), None);

        let d =
            Declared::from_headers(&headers(&[("x-checksum", "c".repeat(32).as_str())])).unwrap();
        assert_eq!(d.md5, Some("c".repeat(32)));

        assert!(!Declared::from_headers(&HeaderMap::new()).unwrap().any());
        assert!(Declared::from_headers(&headers(&[("x-checksum-sha1", "zz")])).is_err());
        assert!(Declared::from_headers(&headers(&[("x-checksum", "abc")])).is_err());
    }

    #[test]
    fn a_wrong_checksum_is_reported() {
        let d = Declared {
            sha1: Some("0".repeat(40)),
            ..Default::default()
        };
        let message = d.mismatch(&digests()).unwrap();
        assert!(message.contains("SHA-1"), "{message}");
        let d = Declared {
            sha256: Some("0".repeat(64)),
            ..Default::default()
        };
        assert!(d.mismatch(&digests()).unwrap().contains("SHA-256"));
    }

    #[test]
    fn truthy_headers() {
        assert!(truthy(
            &headers(&[("x-explode-archive", "True")]),
            "x-explode-archive"
        ));
        assert!(!truthy(
            &headers(&[("x-explode-archive", "1")]),
            "x-explode-archive"
        ));
        assert!(!truthy(&HeaderMap::new(), "x-explode-archive"));
    }

    #[test]
    fn deploy_rest_is_found_with_or_without_the_nest_prefix() {
        assert_eq!(nested_rest("/libs/a/b.txt"), "libs/a/b.txt");
        assert_eq!(nested_rest("/compat-deploy/libs/a/b.txt"), "libs/a/b.txt");
    }

    #[tokio::test]
    async fn checksum_candidate_is_read_under_its_own_path_grant() {
        use crate::compat::security::path_grants::PathSource;
        use crate::compat::security::permissions::{RepoRef, Target};
        use uuid::Uuid;
        // The review's scenario: read+write on `S` with include `pub/**` and
        // exclude `secret/**`; a deploy to `pub/x` names the checksum of
        // `secret/key`.
        let t = Target::parse(
            "s",
            json!({"repo": {"repositories": ["S"], "include-patterns": ["pub/**", "secret/**"],
                "exclude-patterns": ["secret/**"],
                "actions": {"users": {"u": ["read", "write"]}}}})
            .as_object()
            .unwrap(),
        )
        .unwrap();
        let repo = RepoRef {
            id: Uuid::from_u128(1),
            key: "S".into(),
            repo_type: "local".into(),
        };
        let source = PathSource {
            targets: vec![t],
            repos: vec![repo.clone()],
            users: vec!["u".into()],
            groups: Vec::new(),
        };
        let user = Uuid::from_u128(7);
        let deploy = PathGrant::resolve(user, source, "pub/x");
        assert!(deploy.grants(user, repo.id, "read"));
        // Inside the deploy's scope, the candidate read sees the excluded
        // path's grant (none), not the deploy path's.
        let (excluded, included, ungranted) = deploy
            .clone()
            .scope(async {
                let current = path_grants::current();
                let excluded = candidate_grant(current.clone(), "secret/key")
                    .scope(async { path_grants::allows(user, repo.id, "read") })
                    .await;
                let included = candidate_grant(current, "pub/y")
                    .scope(async { path_grants::allows(user, repo.id, "read") })
                    .await;
                let ungranted = candidate_grant(None, "pub/y")
                    .scope(async { path_grants::allows(user, repo.id, "read") })
                    .await;
                (excluded, included, ungranted)
            })
            .await;
        assert!(!excluded, "an excluded candidate must not be readable");
        assert!(included, "a granted candidate stays readable");
        assert!(!ungranted, "no request grant grants nothing");
    }

    #[test]
    fn explode_entries_are_decided_per_entry_path() {
        use crate::compat::security::path_grants::PathSource;
        use crate::compat::security::permissions::{RepoRef, Target};
        use uuid::Uuid;
        let t = Target::parse(
            "p",
            json!({"repo": {"repositories": ["l"], "include-patterns": ["up/**"],
                "exclude-patterns": ["**/*.secret"],
                "actions": {"users": {"u": ["read", "write"]}}}})
            .as_object()
            .unwrap(),
        )
        .unwrap();
        let repo = RepoRef {
            id: Uuid::from_u128(1),
            key: "l".into(),
            repo_type: "local".into(),
        };
        let source = PathSource {
            targets: vec![t],
            repos: vec![repo.clone()],
            users: vec!["u".into()],
            groups: Vec::new(),
        };
        // The zip itself is granted.
        let grant = PathGrant::resolve(Uuid::from_u128(7), source, "up/a%20b/x.zip");
        assert!(grant.grants(grant.user_id, repo.id, "write"));
        let entry = |rel: &str| (rel.to_string(), PathBuf::from("/tmp/unused"));
        let folder = parent_folder("up/a%20b/x.zip");
        let ok = entry_paths(folder, &[entry("in.txt"), entry("d/more.txt")]);
        assert_eq!(ok, ["up/a b/in.txt", "up/a b/d/more.txt"]);
        assert_eq!(grant.first_ungranted(repo.id, "write", &ok), None);
        // An entry matching an exclude pattern.
        let excluded = entry_paths(folder, &[entry("in.txt"), entry("k/x.secret")]);
        assert_eq!(
            grant.first_ungranted(repo.id, "write", &excluded),
            Some("up/a b/k/x.secret")
        );
        // An entry outside the include pattern (the review's example): the
        // grant covers `**/*.zip`, so `uploads/x.zip` is granted but
        // `uploads/evil.jar` is not.
        let zips = Target::parse(
            "z",
            json!({"repo": {"repositories": ["l"], "include-patterns": ["**/*.zip"],
                "actions": {"users": {"u": ["write"]}}}})
            .as_object()
            .unwrap(),
        )
        .unwrap();
        let zip_source = PathSource {
            targets: vec![zips],
            repos: vec![repo.clone()],
            users: vec!["u".into()],
            groups: Vec::new(),
        };
        let zip = PathGrant::resolve(Uuid::from_u128(7), zip_source, "uploads/x.zip");
        assert!(zip.grants(zip.user_id, repo.id, "write"));
        let outside = entry_paths(parent_folder("uploads/x.zip"), &[entry("evil.jar")]);
        assert_eq!(
            zip.first_ungranted(repo.id, "write", &outside),
            Some("uploads/evil.jar")
        );
        assert!(!zip
            .for_path("uploads/evil.jar")
            .grants(zip.user_id, repo.id, "write"));
    }

    #[test]
    fn parent_folder_keeps_the_trailing_slash() {
        assert_eq!(parent_folder("ex/arc.zip"), "ex/");
        assert_eq!(parent_folder("a/b/c.zip"), "a/b/");
        assert_eq!(parent_folder("arc.zip"), "");
    }

    #[test]
    fn created_body_has_the_artifactory_fields() {
        let item = Item {
            path: "a/b c/in.txt".into(),
            size: 12,
            sha1: Some("s1".into()),
            md5: Some("m5".into()),
            sha256: "s256".into(),
            mime_type: "text/plain".into(),
            created: chrono::DateTime::parse_from_rfc3339("2026-11-21T10:00:00Z")
                .unwrap()
                .into(),
            created_by: Some("admin".into()),
        };
        let b = created_body("http://h/artifactory", "libs", &item);
        assert_eq!(b["repo"], "libs");
        assert_eq!(b["path"], "/a/b c/in.txt");
        assert_eq!(b["downloadUri"], "http://h/artifactory/libs/a/b%20c/in.txt");
        assert_eq!(b["size"], "12");
        assert_eq!(b["checksums"]["sha1"], "s1");
        assert_eq!(b["checksums"]["sha256"], "s256");
        assert_eq!(b["createdBy"], "admin");
        assert_eq!(b["created"], "2026-11-21T10:00:00.000Z");
    }

    fn zip_with(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut w = zip::ZipWriter::new(file.reopen().unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        w.add_directory("d/", opts).unwrap();
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
        file
    }

    #[test]
    fn zip_entries_are_unpacked_with_their_relative_paths() {
        let zip = zip_with(&[("x1.txt", b"x1\n"), ("d/x2.txt", b"x2\n")]);
        let dir = tempfile::tempdir().unwrap();
        let out = extract_zip(zip.path(), dir.path(), 1024).unwrap();
        let names: Vec<_> = out.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["x1.txt", "d/x2.txt"]);
        assert_eq!(std::fs::read(&out[1].1).unwrap(), b"x2\n");
    }

    #[test]
    fn zip_unpack_is_bounded_and_rejects_bad_input() {
        let zip = zip_with(&[("big.bin", &[7u8; 100])]);
        let dir = tempfile::tempdir().unwrap();
        assert!(extract_zip(zip.path(), dir.path(), 50)
            .unwrap_err()
            .contains("size limit"));
        let bogus = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(bogus.path(), b"not a zip").unwrap();
        assert!(extract_zip(bogus.path(), dir.path(), 50)
            .unwrap_err()
            .contains("not a zip"));
        let evil = zip_with(&[("../evil.txt", b"x")]);
        assert!(extract_zip(evil.path(), dir.path(), 50)
            .unwrap_err()
            .contains("Unsafe"));
    }
}
