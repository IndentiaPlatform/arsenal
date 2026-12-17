//! Pub repositories under `/repository/<r>/` as Nexus serves them (N7.2,
//! REQ-NEXUS-FMT-B-013..016, 055..057).
//!
//! Every pub path is answered here; the fork has no native pub mount.
//!
//! - Upload (hosted only): `GET api/packages/versions/new` →
//!   `{url:<b>/api/packages/versions/newUpload, fields:{}}`; `POST newUpload`
//!   (multipart `file`) holds the archive and answers `303` to
//!   `newUploadFinish?upload_id=<uuid>`; the finish `GET` reads the archive's
//!   `pubspec.yaml`, applies the write policy, stores it at
//!   `<n>/<v>/<n>-<v>.tar.gz` and answers the success message. A missing or
//!   malformed `upload_id` is a `400` with the Nexus texts.
//! - `api/packages/<n>` (also stored as `<n>/package.json`),
//!   `api/packages/<n>/versions/<v>` (`<n>/<v>/version.json`),
//!   `api/packages/<n>/advisories` (`<n>/advisories.json`, always empty) and
//!   `api/archives/<n>-<v>.tar.gz` (`<n>/<v>/<n>-<v>.tar.gz`).
//! - A proxy fetches `api/packages/<n>` through the proxy cache (negative
//!   cache, stale-if-error; nothing cached and the upstream failing → `500`)
//!   and rewrites every `archive_url` onto itself; its archives come from the
//!   upstream entry's own URL when it lies below the remote.
//! - A group merges its members' versions in member order (the first member
//!   per version wins) and serves an archive from the first member that has
//!   it. Proxies and groups have no upload route (`404`).

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::nuget::repo_base;
use super::nuget_hosted::{store_bytes, StoredFile};

/// The pub API media type.
pub const PUB_JSON: &str = "application/vnd.pub.v2+json";
const JSON: &str = "application/json";
const GZIP: &str = "application/x-gzip";
/// The largest archive an upload reads (pub.dev's own limit).
const MAX_ARCHIVE: usize = 100 << 20;
/// The largest upstream package document read.
const MAX_METADATA: usize = 32 << 20;
/// How deep groups of groups are followed.
const MAX_DEPTH: usize = 8;
/// How long an uploaded archive waits for its finish call.
const PENDING_TTL: Duration = Duration::from_secs(600);
/// At most this many uploads wait at once (oldest dropped first).
const PENDING_CAP: usize = 64;

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
    pub base_url: &'a str,
}

/// A pub path below the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PubPath {
    VersionsNew,
    NewUpload,
    NewUploadFinish,
    /// `api/packages/<n>` or `<n>/package.json` (`api` for the first).
    Package {
        name: String,
        api: bool,
    },
    /// `api/packages/<n>/versions/<v>` or `<n>/<v>/version.json`.
    Version {
        name: String,
        version: String,
        api: bool,
    },
    /// `api/packages/<n>/advisories` or `<n>/advisories.json`.
    Advisories {
        name: String,
    },
    /// `api/archives/<n>-<v>.tar.gz` or `<n>/<v>/<n>-<v>.tar.gz`.
    Archive {
        name: String,
        version: String,
    },
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(method: &Method, path: &str) -> Option<PubPath> {
    let p = path.trim_start_matches('/');
    let read = matches!(*method, Method::GET | Method::HEAD);
    let segs: Vec<&str> = p.split('/').collect();
    let parsed = match segs.as_slice() {
        ["api", "packages", "versions", "new"] => PubPath::VersionsNew,
        ["api", "packages", "versions", "newUpload"] if *method == Method::POST => {
            return Some(PubPath::NewUpload)
        }
        ["api", "packages", "versions", "newUploadFinish"] => PubPath::NewUploadFinish,
        ["api", "packages", n] if name_ok(n) => PubPath::Package {
            name: n.to_string(),
            api: true,
        },
        ["api", "packages", n, "advisories"] if name_ok(n) => PubPath::Advisories {
            name: n.to_string(),
        },
        ["api", "packages", n, "versions", v] if name_ok(n) && version_ok(v) => PubPath::Version {
            name: n.to_string(),
            version: v.to_string(),
            api: true,
        },
        ["api", "archives", file] => {
            let (name, version) = split_archive(file)?;
            PubPath::Archive { name, version }
        }
        [n, "package.json"] if name_ok(n) => PubPath::Package {
            name: n.to_string(),
            api: false,
        },
        [n, "advisories.json"] if name_ok(n) => PubPath::Advisories {
            name: n.to_string(),
        },
        [n, v, "version.json"] if name_ok(n) && version_ok(v) => PubPath::Version {
            name: n.to_string(),
            version: v.to_string(),
            api: false,
        },
        [n, v, file] if name_ok(n) && version_ok(v) && *file == archive_file(n, v) => {
            PubPath::Archive {
                name: n.to_string(),
                version: v.to_string(),
            }
        }
        _ => return None,
    };
    read.then_some(parsed)
}

/// A pub package name: `[a-z0-9_]`, not starting with a digit.
pub fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn version_ok(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// `<n>-<v>.tar.gz`, the archive file name.
pub fn archive_file(name: &str, version: &str) -> String {
    format!("{name}-{version}.tar.gz")
}

/// `<n>-<v>.tar.gz` → `(n, v)`; names carry no `-`.
pub fn split_archive(file: &str) -> Option<(String, String)> {
    let stem = file.strip_suffix(".tar.gz")?;
    let (n, v) = stem.split_once('-')?;
    (name_ok(n) && version_ok(v)).then(|| (n.to_string(), v.to_string()))
}

/// The archive URL of `name` `version` on the repository at `repo_url`.
pub fn archive_url(repo_url: &str, name: &str, version: &str) -> String {
    format!("{repo_url}/api/archives/{}", archive_file(name, version))
}

/// The stored path of a hosted archive.
pub fn stored_path(name: &str, version: &str) -> String {
    format!("{name}/{version}/{}", archive_file(name, version))
}

/// One version entry of a package document.
pub fn version_entry(
    repo_url: &str,
    name: &str,
    version: &str,
    sha256: &str,
    pubspec: &Value,
    published: &str,
) -> Value {
    json!({
        "version": version,
        "retracted": false,
        "archive_url": archive_url(repo_url, name, version),
        "archive_sha256": sha256,
        "pubspec": pubspec,
        "published": published,
    })
}

fn version_of(entry: &Value) -> Option<&str> {
    entry.get("version").and_then(Value::as_str)
}

/// Orders versions by semver (unparsable ones first, by text).
fn cmp_versions(a: &str, b: &str) -> std::cmp::Ordering {
    match (semver::Version::parse(a), semver::Version::parse(b)) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => std::cmp::Ordering::Greater,
        (Err(_), Ok(_)) => std::cmp::Ordering::Less,
        _ => a.cmp(b),
    }
}

fn is_release(entry: &Value) -> bool {
    version_of(entry)
        .and_then(|v| semver::Version::parse(v).ok())
        .is_some_and(|v| v.pre.is_empty())
}

fn cmp_entries(a: &Value, b: &Value) -> std::cmp::Ordering {
    cmp_versions(version_of(a).unwrap_or(""), version_of(b).unwrap_or(""))
}

/// The `latest` of `entries`: the highest release, else the highest version.
pub fn latest_of(entries: &[Value]) -> Option<&Value> {
    entries
        .iter()
        .filter(|e| is_release(e))
        .max_by(|a, b| cmp_entries(a, b))
        .or_else(|| entries.iter().max_by(|a, b| cmp_entries(a, b)))
}

/// The package document of `name` with `entries` (sorted by version here).
pub fn package_doc(name: &str, mut entries: Vec<Value>) -> Value {
    entries.sort_by(cmp_entries);
    let latest = latest_of(&entries).cloned().unwrap_or(Value::Null);
    json!({"name": name, "latest": latest, "versions": entries})
}

/// The advisories document (Nexus keeps none).
pub fn advisories_doc() -> Value {
    json!({"advisories": [], "advisoriesUpdated": null})
}

/// The version entries of an upstream package document.
pub fn entries_of(doc: &Value) -> Vec<Value> {
    doc.get("versions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Points every entry's `archive_url` at the repository at `repo_url`.
pub fn rewrite_archives(repo_url: &str, name: &str, entries: &mut [Value]) {
    for e in entries.iter_mut() {
        let Some(v) = version_of(e).map(str::to_string) else {
            continue;
        };
        if let Some(obj) = e.as_object_mut() {
            obj.insert("archive_url".into(), json!(archive_url(repo_url, name, &v)));
        }
    }
}

/// Merges member entry lists in member order: the first member that lists a
/// version wins it.
pub fn merge_entries(members: Vec<Vec<Value>>) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entries in members {
        for e in entries {
            let Some(v) = version_of(&e) else { continue };
            if seen.insert(v.to_string()) {
                out.push(e);
            }
        }
    }
    out
}

/// The upstream URL of an archive as the proxy fetches it: the upstream
/// entry's own URL when it lies below the remote, the API path below the
/// remote otherwise.
pub fn upstream_archive(
    upstream: &str,
    entry_url: Option<&str>,
    name: &str,
    version: &str,
) -> String {
    let base = upstream.trim_end_matches('/');
    match entry_url {
        Some(u) if u.starts_with(&format!("{base}/")) => u.to_string(),
        _ => archive_url(base, name, version),
    }
}

/// The `upload_id` query parameter: `Err` with the Nexus text when missing
/// or malformed.
pub fn upload_id(query: Option<&str>) -> Result<Uuid, &'static str> {
    let raw = query
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "upload_id")
                .map(|(_, v)| v.into_owned())
        })
        .filter(|v| !v.is_empty())
        .ok_or("Missing required parameter: upload_id")?;
    Uuid::parse_str(&raw).map_err(|_| "Invalid upload_id format")
}

/// The `pubspec.yaml` of an archive (at its root) as JSON.
pub fn pubspec_of(archive: &[u8]) -> Result<Value, String> {
    let read = crate::util::bounded_archive::read_metadata_from_tar_gz(archive, |p| {
        let p = p.to_string_lossy();
        p == "pubspec.yaml" || p == "./pubspec.yaml"
    })
    .map_err(|e| e.to_string())?;
    let bytes = read.ok_or("pubspec.yaml not found in archive")?;
    match serde_yaml::from_slice::<Value>(&bytes) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err("Invalid pubspec.yaml".into()),
    }
}

// --------------------------------------------------------- pending uploads

struct Pending {
    repository_id: Uuid,
    bytes: Bytes,
    at: Instant,
}

fn pending() -> &'static Mutex<HashMap<Uuid, Pending>> {
    static P: OnceLock<Mutex<HashMap<Uuid, Pending>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

fn hold(repository_id: Uuid, bytes: Bytes) -> Uuid {
    let id = Uuid::new_v4();
    let now = Instant::now();
    let mut map = pending().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, p| now.duration_since(p.at) < PENDING_TTL);
    while map.len() >= PENDING_CAP {
        let Some(oldest) = map.iter().min_by_key(|(_, p)| p.at).map(|(k, _)| *k) else {
            break;
        };
        map.remove(&oldest);
    }
    map.insert(
        id,
        Pending {
            repository_id,
            bytes,
            at: now,
        },
    );
    id
}

fn take(repository_id: Uuid, id: Uuid) -> Option<Bytes> {
    let mut map = pending().lock().unwrap_or_else(|e| e.into_inner());
    let p = map.remove(&id)?;
    if p.repository_id != repository_id || p.at.elapsed() >= PENDING_TTL {
        return None;
    }
    Some(p.bytes)
}

// ---------------------------------------------------------------- answers ----

fn strip(resp: Response, head: bool) -> Response {
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn page(status: StatusCode, head: bool) -> Response {
    strip(NexusError::html(status).into_response(), head)
}

fn json_answer(status: StatusCode, doc: &Value, ct: &'static str, head: bool) -> Response {
    let body = doc.to_string();
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp
}

fn pub_error(message: &str) -> Response {
    json_answer(
        StatusCode::BAD_REQUEST,
        &json!({"error": {"message": message}}),
        PUB_JSON,
        false,
    )
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// Answers every pub request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Response {
    let head = *method == Method::HEAD;
    let hosted = ctx.repo.kind == NexusType::Hosted;
    let repo_url = repo_base(ctx.base_url, &ctx.repo.repo.key);
    match parse(method, path) {
        Some(PubPath::VersionsNew) if hosted => json_answer(
            StatusCode::OK,
            &json!({"url": format!("{repo_url}/api/packages/versions/newUpload"), "fields": {}}),
            PUB_JSON,
            head,
        ),
        Some(PubPath::NewUpload) if hosted => new_upload(ctx, &repo_url, request).await,
        Some(PubPath::NewUploadFinish) if hosted => match upload_id(request.uri().query()) {
            Ok(id) => finish(ctx, id).await,
            Err(text) => pub_error(text),
        },
        Some(PubPath::Package { name, .. }) => match entries(ctx.state, ctx.repo, &name, 0).await {
            Ok(Some(mut list)) if !list.is_empty() => {
                rewrite_archives(&repo_url, &name, &mut list);
                json_answer(StatusCode::OK, &package_doc(&name, list), PUB_JSON, head)
            }
            Ok(_) => page(StatusCode::NOT_FOUND, head),
            Err(resp) => strip(resp, head),
        },
        Some(PubPath::Version { name, version, api }) => {
            match entries(ctx.state, ctx.repo, &name, 0).await {
                Ok(Some(mut list)) => {
                    rewrite_archives(&repo_url, &name, &mut list);
                    match list.into_iter().find(|e| version_of(e) == Some(&version)) {
                        Some(e) => {
                            let ct = if api { PUB_JSON } else { JSON };
                            json_answer(StatusCode::OK, &e, ct, head)
                        }
                        None => page(StatusCode::NOT_FOUND, head),
                    }
                }
                Ok(None) => page(StatusCode::NOT_FOUND, head),
                Err(resp) => strip(resp, head),
            }
        }
        Some(PubPath::Advisories { name }) => match entries(ctx.state, ctx.repo, &name, 0).await {
            Ok(Some(list)) if !list.is_empty() => {
                json_answer(StatusCode::OK, &advisories_doc(), PUB_JSON, head)
            }
            Ok(_) => page(StatusCode::NOT_FOUND, head),
            Err(resp) => strip(resp, head),
        },
        Some(PubPath::Archive { name, version }) => {
            match archive(ctx.state, ctx.repo, &name, &version, head, 0).await {
                Ok(Some(resp)) => resp,
                Ok(None) => page(StatusCode::NOT_FOUND, head),
                Err(resp) => strip(resp, head),
            }
        }
        _ => page(StatusCode::NOT_FOUND, head),
    }
}

// ----------------------------------------------------------------- upload ----

/// The `file` part of a multipart form.
async fn form_file(content_type: &str, body: Bytes) -> Option<Bytes> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    let stream = futures::stream::once(async move { Ok::<_, std::io::Error>(body) });
    let mut mp = multer::Multipart::new(stream, boundary);
    loop {
        let field = mp.next_field().await.ok()??;
        if field.name() == Some("file") {
            return field.bytes().await.ok();
        }
    }
}

async fn new_upload(ctx: &Ctx<'_>, repo_url: &str, request: Request) -> Response {
    if ctx.principal.user().is_none() {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    }
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(request.into_body(), MAX_ARCHIVE).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let Some(file) = form_file(&content_type, body).await else {
        return pub_error("Missing file in upload");
    };
    let id = hold(ctx.repo.repo.id, file);
    let location = format!("{repo_url}/api/packages/versions/newUploadFinish?upload_id={id}");
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::SEE_OTHER;
    if let Ok(v) = HeaderValue::from_str(&location) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp
}

async fn finish(ctx: &Ctx<'_>, id: Uuid) -> Response {
    let Some(user_id) = ctx.principal.user().map(|u| u.user_id) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let Some(bytes) = take(ctx.repo.repo.id, id) else {
        return pub_error("Upload not found");
    };
    let pubspec = match pubspec_of(&bytes) {
        Ok(p) => p,
        Err(e) => return pub_error(&e),
    };
    let name = match pubspec.get("name").and_then(Value::as_str) {
        Some(n) if name_ok(n) => n.to_string(),
        _ => return pub_error("Invalid package name in pubspec.yaml"),
    };
    let version = match pubspec.get("version").and_then(Value::as_str) {
        Some(v) if version_ok(v) => v.to_string(),
        _ => return pub_error("Invalid version in pubspec.yaml"),
    };
    let path = stored_path(&name, &version);
    let existed = match archive_row(&ctx.state.db, ctx.repo.repo.id, &name, &version).await {
        Ok(r) => r.is_some(),
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "pub",
        &ctx.repo.repo.key,
        &path,
        existed,
    ) {
        return refusal;
    }
    let stored = StoredFile {
        path: &path,
        name: &name,
        version: Some(&version),
        content_type: GZIP,
    };
    let id = match store_bytes(ctx.state, ctx.repo, "pub", user_id, &stored, bytes).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let metadata = json!({"name": name, "version": version, "pubspec": pubspec});
    if let Err(e) = arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'pub', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(id)
    .bind(&metadata)
    .execute(&ctx.state.db)
    .await
    {
        return db_error(e);
    }
    json_answer(
        StatusCode::OK,
        &json!({"success": {"message": format!(
            "Successfully published package {name} version {version}."
        )}}),
        PUB_JSON,
        false,
    )
}

// ----------------------------------------------------------------- hosted ----

#[derive(arsenal_store::FromRow)]
struct VersionRow {
    version: Option<String>,
    checksum_sha256: String,
    created_at: chrono::DateTime<chrono::Utc>,
    metadata: Option<Value>,
}

/// The version entries of `name` on the hosted repository `repository_id`
/// (archive URLs not yet on a repository).
async fn hosted_entries(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    name: &str,
) -> arsenal_store::Result<Vec<Value>> {
    let rows: Vec<VersionRow> = arsenal_store::query_as(
        "SELECT a.version, a.checksum_sha256, a.created_at, am.metadata FROM artifacts a \
         LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.name = $2 AND a.is_deleted = false \
           AND a.path LIKE '%.tar.gz' \
         ORDER BY a.created_at ASC",
    )
    .bind(repository_id)
    .bind(name)
    .fetch_all(db)
    .await?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let v = r.version.as_deref()?;
            let pubspec = r
                .metadata
                .as_ref()
                .and_then(|m| m.get("pubspec"))
                .cloned()
                .unwrap_or_else(|| json!({"name": name, "version": v}));
            let published = r
                .created_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            Some(version_entry(
                "",
                name,
                v,
                &r.checksum_sha256,
                &pubspec,
                &published,
            ))
        })
        .collect())
}

#[derive(arsenal_store::FromRow)]
struct ArchiveRow {
    size_bytes: i64,
    storage_key: String,
}

async fn archive_row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    name: &str,
    version: &str,
) -> arsenal_store::Result<Option<ArchiveRow>> {
    arsenal_store::query_as(
        "SELECT size_bytes, storage_key FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(stored_path(name, version))
    .fetch_optional(db)
    .await
}

async fn hosted_archive(
    state: &SharedState,
    repo: &Resolved,
    name: &str,
    version: &str,
    head: bool,
) -> Result<Option<Response>, Response> {
    let Some(row) = archive_row(&state.db, repo.repo.id, name, version)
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
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(GZIP));
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    Ok(Some(resp))
}

// ------------------------------------------------------------------ proxy ----

/// A failed proxy fetch: `None` for an upstream miss, the Nexus answer
/// otherwise (an unreachable or failing upstream → `500`).
fn proxy_failure(resp: Response) -> Result<Option<Value>, Response> {
    let status = resp.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if super::proxy::is_upstream_failure(status) {
        return Err(NexusError::html(super::proxy::upstream_failure_status("pub")).into_response());
    }
    Err(resp)
}

/// The upstream package document of `name` through the proxy cache.
async fn proxy_doc(
    state: &SharedState,
    repo: &Resolved,
    name: &str,
) -> Result<Option<Value>, Response> {
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) else {
        return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
    };
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_capped(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        &format!("api/packages/{name}"),
        MAX_METADATA,
    )
    .await;
    match fetched {
        Ok((bytes, _)) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(resp) => proxy_failure(resp),
    }
}

async fn proxy_archive(
    state: &SharedState,
    repo: &Resolved,
    name: &str,
    version: &str,
    head: bool,
) -> Result<Option<Response>, Response> {
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) else {
        return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
    };
    let doc = proxy_doc(state, repo, name).await.ok().flatten();
    let entry_url = doc.as_ref().and_then(|d| {
        entries_of(d)
            .into_iter()
            .find(|e| version_of(e) == Some(version))
            .and_then(|e| e.get("archive_url")?.as_str().map(str::to_string))
    });
    let fetch = upstream_archive(upstream, entry_url.as_deref(), name, version);
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        &fetch,
        &stored_path(name, version),
        crate::models::repository::RepositoryFormat::Generic,
        head,
    )
    .await;
    match fetched {
        Ok(result) => {
            let resp = crate::api::handlers::proxy_helpers::stream_fetch_result(result, GZIP, None)
                .unwrap_or_else(|r| r);
            let (mut parts, body) = resp.into_parts();
            parts
                .headers
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(GZIP));
            Ok(Some(Response::from_parts(parts, body)))
        }
        Err(resp) => {
            let status = resp.status();
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if super::proxy::is_upstream_failure(status) {
                return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
            }
            Err(resp)
        }
    }
}

// ------------------------------------------------------------- every type ----

/// The version entries of `name` on `repo`, `None` when it has none.
fn entries<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    name: &'a str,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<Vec<Value>>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => {
                let list = hosted_entries(&state.db, repo.repo.id, name)
                    .await
                    .map_err(db_error)?;
                Ok((!list.is_empty()).then_some(list))
            }
            NexusType::Proxy => Ok(proxy_doc(state, repo, name)
                .await?
                .map(|d| entries_of(&d))
                .filter(|l| !l.is_empty())),
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut per_member = Vec::new();
                for m in repo.members() {
                    let member = match handlers::find(state, m).await {
                        Ok(Some(r)) if r.format == "pub" && r.online() => r,
                        _ => continue,
                    };
                    if let Ok(Some(list)) = entries(state, &member, name, depth + 1).await {
                        per_member.push(list);
                    }
                }
                let merged = merge_entries(per_member);
                Ok((!merged.is_empty()).then_some(merged))
            }
        }
    })
}

/// The archive of `name` `version` on `repo`, `None` when it has none.
fn archive<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    name: &'a str,
    version: &'a str,
    head: bool,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<Response>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_archive(state, repo, name, version, head).await,
            NexusType::Proxy => proxy_archive(state, repo, name, version, head).await,
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for m in repo.members() {
                    let member = match handlers::find(state, m).await {
                        Ok(Some(r)) if r.format == "pub" && r.online() => r,
                        _ => continue,
                    };
                    if let Ok(Some(resp)) =
                        archive(state, &member, name, version, head, depth + 1).await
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
    fn paths_are_parsed() {
        let get = Method::GET;
        assert_eq!(
            parse(&get, "/api/packages/versions/new"),
            Some(PubPath::VersionsNew)
        );
        assert_eq!(
            parse(&Method::POST, "/api/packages/versions/newUpload"),
            Some(PubPath::NewUpload)
        );
        assert_eq!(parse(&get, "/api/packages/versions/newUpload"), None);
        assert_eq!(
            parse(&get, "/api/packages/versions/newUploadFinish"),
            Some(PubPath::NewUploadFinish)
        );
        assert_eq!(
            parse(&get, "/api/packages/fb_x"),
            Some(PubPath::Package {
                name: "fb_x".into(),
                api: true
            })
        );
        assert_eq!(
            parse(&Method::HEAD, "/fb/package.json"),
            Some(PubPath::Package {
                name: "fb".into(),
                api: false
            })
        );
        assert_eq!(
            parse(&get, "/api/packages/fb/versions/1.0.0-rc.1+b"),
            Some(PubPath::Version {
                name: "fb".into(),
                version: "1.0.0-rc.1+b".into(),
                api: true
            })
        );
        assert_eq!(
            parse(&get, "/fb/1.0.0/version.json"),
            Some(PubPath::Version {
                name: "fb".into(),
                version: "1.0.0".into(),
                api: false
            })
        );
        assert_eq!(
            parse(&get, "/api/packages/fb/advisories"),
            Some(PubPath::Advisories { name: "fb".into() })
        );
        assert_eq!(
            parse(&get, "/fb/advisories.json"),
            Some(PubPath::Advisories { name: "fb".into() })
        );
        assert_eq!(
            parse(&get, "/api/archives/fb-1.0.0-beta.tar.gz"),
            Some(PubPath::Archive {
                name: "fb".into(),
                version: "1.0.0-beta".into()
            })
        );
        assert_eq!(
            parse(&get, "/fb/1.0.0/fb-1.0.0.tar.gz"),
            Some(PubPath::Archive {
                name: "fb".into(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(parse(&get, "/fb/1.0.0/other.tar.gz"), None);
        assert_eq!(parse(&get, "/api/packages/Fb"), None);
        assert_eq!(parse(&Method::DELETE, "/api/packages/fb"), None);
        assert_eq!(parse(&get, "/fb/../package.json"), None);
    }

    #[test]
    fn names_and_archives() {
        assert!(name_ok("fb_meta2"));
        assert!(!name_ok("2fb"));
        assert!(!name_ok("fb-x"));
        assert_eq!(
            split_archive("a-1.0.tar.gz"),
            Some(("a".into(), "1.0".into()))
        );
        assert_eq!(split_archive("a.tar.gz"), None);
        assert_eq!(
            archive_url("http://h/repository/p", "a", "1.0.0"),
            "http://h/repository/p/api/archives/a-1.0.0.tar.gz"
        );
        assert_eq!(stored_path("a", "1.0.0"), "a/1.0.0/a-1.0.0.tar.gz");
    }

    #[test]
    fn package_documents_name_the_latest_release() {
        let e = |v: &str| version_entry("http://h", "a", v, "s", &json!({}), "t");
        let doc = package_doc("a", vec![e("1.1.0"), e("2.0.0-dev"), e("1.0.0")]);
        assert_eq!(doc["latest"]["version"], "1.1.0");
        let vs: Vec<&str> = doc["versions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["version"].as_str().unwrap())
            .collect();
        assert_eq!(vs, ["1.0.0", "1.1.0", "2.0.0-dev"]);
        let pre = package_doc("a", vec![e("1.0.0-a"), e("1.0.0-b")]);
        assert_eq!(pre["latest"]["version"], "1.0.0-b");
        assert_eq!(doc["latest"]["retracted"], false);
        assert_eq!(
            doc["latest"]["archive_url"],
            "http://h/api/archives/a-1.1.0.tar.gz"
        );
    }

    #[test]
    fn archives_are_rewritten_and_members_merged() {
        let mut list = vec![json!({"version": "1.0.0", "archive_url": "http://up/x"})];
        rewrite_archives("http://h/repository/p", "a", &mut list);
        assert_eq!(
            list[0]["archive_url"],
            "http://h/repository/p/api/archives/a-1.0.0.tar.gz"
        );
        let merged = merge_entries(vec![
            vec![json!({"version": "1", "from": "a"})],
            vec![
                json!({"version": "1", "from": "b"}),
                json!({"version": "2"}),
            ],
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0]["from"], "a");
        assert_eq!(
            advisories_doc(),
            json!({"advisories": [], "advisoriesUpdated": null})
        );
    }

    #[test]
    fn upstream_archives_stay_below_the_remote() {
        assert_eq!(
            upstream_archive(
                "http://u/r/",
                Some("http://u/r/api/archives/a-1.tar.gz"),
                "a",
                "1"
            ),
            "http://u/r/api/archives/a-1.tar.gz"
        );
        assert_eq!(
            upstream_archive("http://u/r", Some("http://evil/a.tgz"), "a", "1"),
            "http://u/r/api/archives/a-1.tar.gz"
        );
    }

    #[test]
    fn upload_ids() {
        let id = Uuid::new_v4();
        assert_eq!(upload_id(Some(&format!("upload_id={id}"))), Ok(id));
        assert_eq!(
            upload_id(Some("upload_id=nope")),
            Err("Invalid upload_id format")
        );
        assert_eq!(
            upload_id(None),
            Err("Missing required parameter: upload_id")
        );
        assert_eq!(
            upload_id(Some("upload_id=")),
            Err("Missing required parameter: upload_id")
        );
    }

    #[test]
    fn pending_uploads_belong_to_their_repository() {
        let (r1, r2) = (Uuid::new_v4(), Uuid::new_v4());
        let id = hold(r1, Bytes::from_static(b"x"));
        assert!(take(r2, id).is_none());
        let id = hold(r1, Bytes::from_static(b"x"));
        assert_eq!(take(r1, id).as_deref(), Some(&b"x"[..]));
        assert!(take(r1, id).is_none());
    }

    #[test]
    fn the_pubspec_is_read_from_the_archive_root() {
        let mut tar = tar::Builder::new(Vec::new());
        let spec = b"name: a\nversion: 1.0.0\nenvironment:\n  sdk: \">=3.0.0 <4.0.0\"\n";
        let mut h = tar::Header::new_gnu();
        h.set_size(spec.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, "pubspec.yaml", &spec[..]).unwrap();
        let raw = tar.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &raw).unwrap();
        let tgz = gz.finish().unwrap();
        let p = pubspec_of(&tgz).unwrap();
        assert_eq!(
            p,
            json!({"name": "a", "version": "1.0.0", "environment": {"sdk": ">=3.0.0 <4.0.0"}})
        );
        assert!(pubspec_of(b"not a tarball").is_err());
    }
}
