//! Composer repositories under `/repository/<r>/` as Nexus serves them (N7.2,
//! REQ-NEXUS-FMT-B-011, 012, 052..054).
//!
//! Every composer path is answered here; the native `/composer` routes (with
//! their own upload and dist layout) are not used.
//!
//! - Hosted upload: `PUT|POST <b>/?version=<v>` with the zip as body → `201`
//!   empty. The archive's `composer.json` names the package; the version is
//!   the query parameter's (without it → `404`, whatever composer.json says).
//!   It is stored at `<vendor>/<pkg>/<v>/<vendor>-<pkg>-<v>.zip` under the
//!   write policy, the raw composer.json kept as the artifact metadata.
//! - `packages.json` on every type: `metadata-url` `<b>/p2/%package%.json` and
//!   the Composer 1 warning.
//! - `p2/<vendor>/<pkg>.json` lists the stable versions, `~dev.json` the
//!   `dev-*` (and `*-dev`) ones; each entry is the package's composer.json with
//!   `version`, `version_normalized`, `license` as an array, `time` and the
//!   `dist` `{url:<b>/<vendor>/<pkg>/<v>/<vendor>-<pkg>-<v>, type:zip}`.
//! - The dist path serves the archive (`application/zip`, attachment named
//!   `<vendor>-<pkg>-<v>.zip`); `DELETE` on hosted removes it (`204`).
//! - A proxy fetches `p2/...` from its upstream through the proxy cache
//!   (negative cache, stale-if-error) and rewrites every `dist.url` onto
//!   itself; its dist path fetches the upstream's original dist URL.
//! - A group merges its members' p2 entries in member order (the first
//!   member per version wins) with `dist.url` on the group, and serves a dist
//!   path from the first member that has it.

use std::collections::HashSet;

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::nuget::repo_base;
use super::nuget_hosted::{store_bytes, StoredFile};

const JSON: &str = "application/json";
const ZIP: &str = "application/zip";
/// The largest archive a hosted upload reads.
const MAX_ARCHIVE: usize = 512 << 20;
/// The largest upstream p2 document read.
const MAX_METADATA: usize = 32 << 20;
/// How deep groups of groups are followed.
const MAX_DEPTH: usize = 8;

/// The text of `packages.json`'s `warning`.
pub const COMPOSER1_WARNING: &str = "Support for Composer 1 is deprecated and some packages \
     will not be available. You should upgrade to Composer 2. See \
     https://blog.packagist.com/deprecating-composer-1-support/";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
    pub base_url: &'a str,
}

/// A composer path below the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerPath {
    /// `PUT|POST /` (the version comes from the query).
    Upload,
    Packages,
    /// `p2/<vendor>/<pkg>.json` (`dev` for `~dev.json`).
    Metadata {
        name: String,
        dev: bool,
    },
    /// `<vendor>/<pkg>/<v>/<vendor>-<pkg>-<v>`.
    Dist {
        name: String,
        version: String,
    },
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(method: &Method, path: &str) -> Option<ComposerPath> {
    let p = path.trim_start_matches('/');
    let read = matches!(*method, Method::GET | Method::HEAD);
    if p.is_empty() {
        return matches!(*method, Method::PUT | Method::POST).then_some(ComposerPath::Upload);
    }
    if p == "packages.json" {
        return read.then_some(ComposerPath::Packages);
    }
    let segs: Vec<&str> = p.split('/').collect();
    match segs.as_slice() {
        ["p2", vendor, file] if read => {
            let (pkg, dev) = match file.strip_suffix("~dev.json") {
                Some(pkg) => (pkg, true),
                None => (file.strip_suffix(".json")?, false),
            };
            part_ok(vendor).then_some(())?;
            part_ok(pkg).then_some(())?;
            Some(ComposerPath::Metadata {
                name: format!("{vendor}/{pkg}"),
                dev,
            })
        }
        [vendor, pkg, version, file]
            if (read || *method == Method::DELETE)
                && part_ok(vendor)
                && part_ok(pkg)
                && !version.is_empty()
                && *file == dist_file(&format!("{vendor}/{pkg}"), version) =>
        {
            Some(ComposerPath::Dist {
                name: format!("{vendor}/{pkg}"),
                version: version.to_string(),
            })
        }
        _ => None,
    }
}

fn part_ok(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `<vendor>-<pkg>-<v>`, the dist file name (without `.zip`).
pub fn dist_file(name: &str, version: &str) -> String {
    format!("{}-{version}", name.replace('/', "-"))
}

/// The dist URL of `name` `version` on the repository at `repo_url`.
pub fn dist_url(repo_url: &str, name: &str, version: &str) -> String {
    format!("{repo_url}/{name}/{version}/{}", dist_file(name, version))
}

/// The stored path of a hosted archive.
pub fn stored_path(name: &str, version: &str) -> String {
    format!("{name}/{version}/{}.zip", dist_file(name, version))
}

/// Whether `version` belongs to the `~dev` document.
pub fn is_dev(version: &str) -> bool {
    version.starts_with("dev-") || version.ends_with("-dev")
}

/// Composer's `version_normalized`: numeric parts padded to four, a
/// pre-release suffix kept; `dev-*` and anything else unparsable as is.
pub fn normalize(version: &str) -> String {
    if version.starts_with("dev-") {
        return version.to_string();
    }
    let v = version
        .strip_prefix('v')
        .or_else(|| version.strip_prefix('V'))
        .unwrap_or(version);
    let (num, suffix) = match v.split_once('-') {
        Some((n, s)) => (n, Some(s)),
        None => (v, None),
    };
    let parts: Vec<&str> = num.split('.').collect();
    if parts.is_empty()
        || parts.len() > 4
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return version.to_string();
    }
    let mut out: Vec<String> = parts.iter().map(|p| p.to_string()).collect();
    while out.len() < 4 {
        out.push("0".into());
    }
    let mut s = out.join(".");
    if let Some(sfx) = suffix {
        s.push('-');
        s.push_str(sfx);
    }
    s
}

/// The `packages.json` of the repository at `repo_url`.
pub fn packages_doc(repo_url: &str) -> Value {
    json!({
        "packages": [],
        "metadata-url": format!("{repo_url}/p2/%package%.json"),
        "warning": COMPOSER1_WARNING,
        "warning-versions": "<1.999",
    })
}

/// The p2 entry of a hosted version: its composer.json (nulls dropped) with
/// the Nexus fields.
pub fn hosted_entry(
    repo_url: &str,
    name: &str,
    version: &str,
    composer: Option<&Value>,
    time: &str,
) -> Value {
    let mut e: Map<String, Value> = composer
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    // The native upload keeps unknown composer.json keys flattened already;
    // its `additional` map would otherwise show up as a key.
    if let Some(Value::Object(extra)) = e.remove("additional") {
        for (k, v) in extra {
            e.entry(k).or_insert(v);
        }
    }
    if let Some(Value::String(l)) = e.get("license") {
        let l = l.clone();
        e.insert("license".into(), json!([l]));
    }
    e.insert("name".into(), json!(name));
    e.insert("version".into(), json!(version));
    e.insert("version_normalized".into(), json!(normalize(version)));
    e.insert("time".into(), json!(time));
    e.insert(
        "dist".into(),
        json!({"url": dist_url(repo_url, name, version), "type": "zip"}),
    );
    Value::Object(e)
}

/// The p2 document of `name` with `entries`.
pub fn p2_doc(name: &str, entries: Vec<Value>) -> Value {
    let mut packages = Map::new();
    packages.insert(name.to_string(), Value::Array(entries));
    json!({ "packages": packages })
}

/// Expands a `"minified": "composer/2.0"` version list: each entry inherits
/// the previous one's keys, `"__unset"` removes a key.
pub fn expand_minified(entries: &[Value]) -> Vec<Value> {
    let mut out = Vec::with_capacity(entries.len());
    let mut prev: Map<String, Value> = Map::new();
    for e in entries {
        let Some(obj) = e.as_object() else { continue };
        let mut cur = prev.clone();
        for (k, v) in obj {
            if v.as_str() == Some("__unset") {
                cur.remove(k);
            } else {
                cur.insert(k.clone(), v.clone());
            }
        }
        out.push(Value::Object(cur.clone()));
        prev = cur;
    }
    out
}

/// The version entries of `name` in an upstream p2 document.
pub fn entries_of(doc: &Value, name: &str) -> Vec<Value> {
    let list = doc
        .get("packages")
        .and_then(|p| p.get(name))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if doc.get("minified").and_then(Value::as_str) == Some("composer/2.0") {
        expand_minified(&list)
    } else {
        list
    }
}

fn version_of(entry: &Value) -> Option<&str> {
    entry.get("version").and_then(Value::as_str)
}

/// Points every entry's `dist.url` at the repository at `repo_url`.
pub fn rewrite_dists(repo_url: &str, name: &str, entries: &mut [Value]) {
    for e in entries.iter_mut() {
        let Some(v) = version_of(e).map(str::to_string) else {
            continue;
        };
        if let Some(obj) = e.as_object_mut() {
            let dist = obj.entry("dist").or_insert_with(|| json!({}));
            if let Some(d) = dist.as_object_mut() {
                d.insert("url".into(), json!(dist_url(repo_url, name, &v)));
                d.entry("type").or_insert_with(|| json!("zip"));
            }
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

/// The `version` query parameter of `query`, if non-empty.
pub fn version_param(query: Option<&str>) -> Option<String> {
    url::form_urlencoded::parse(query?.as_bytes())
        .find(|(k, _)| k == "version")
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty())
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

fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp
}

fn json_answer(doc: &Value, head: bool) -> Response {
    let body = doc.to_string();
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp
}

fn disposition(name: &str, version: &str) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "attachment; filename=\"{}.zip\"",
        dist_file(name, version)
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// Answers every composer request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Response {
    let head = *method == Method::HEAD;
    let kind = ctx.repo.kind;
    let repo_url = repo_base(ctx.base_url, &ctx.repo.repo.key);
    match parse(method, path) {
        Some(ComposerPath::Upload) if kind == NexusType::Hosted => {
            match version_param(request.uri().query()) {
                Some(v) => upload(ctx, &v, request).await,
                None => page(StatusCode::NOT_FOUND, false),
            }
        }
        Some(ComposerPath::Packages) => json_answer(&packages_doc(&repo_url), head),
        Some(ComposerPath::Metadata { name, dev }) => {
            match entries(ctx.state, ctx.repo, &name, dev, 0).await {
                Ok(Some(mut list)) if !list.is_empty() => {
                    rewrite_dists(&repo_url, &name, &mut list);
                    json_answer(&p2_doc(&name, list), head)
                }
                Ok(_) => page(StatusCode::NOT_FOUND, head),
                Err(resp) => strip(resp, head),
            }
        }
        Some(ComposerPath::Dist { name, version }) if *method == Method::DELETE => {
            if kind == NexusType::Hosted {
                delete(ctx, &name, &version).await
            } else {
                page(StatusCode::NOT_FOUND, false)
            }
        }
        Some(ComposerPath::Dist { name, version }) => {
            match dist(ctx.state, ctx.repo, &name, &version, head, 0).await {
                Ok(Some(resp)) => resp,
                Ok(None) => page(StatusCode::NOT_FOUND, head),
                Err(resp) => strip(resp, head),
            }
        }
        _ => page(StatusCode::NOT_FOUND, head),
    }
}

// ----------------------------------------------------------------- hosted ----

#[derive(arsenal_store::FromRow)]
struct VersionRow {
    version: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
    metadata: Option<Value>,
}

/// The p2 entries of `name` on the hosted repository `repository_id`, oldest
/// first, dist URLs on `repo_url`.
async fn hosted_entries(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    repo_url: &str,
    name: &str,
    dev: bool,
) -> arsenal_store::Result<Vec<Value>> {
    let rows: Vec<VersionRow> = arsenal_store::query_as(
        "SELECT a.version, a.created_at, am.metadata FROM artifacts a \
         LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.name = $2 AND a.is_deleted = false \
           AND a.path LIKE '%.zip' \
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
            (is_dev(v) == dev).then(|| {
                let time = r
                    .created_at
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
                let composer = r.metadata.as_ref().and_then(|m| m.get("composer"));
                hosted_entry(repo_url, name, v, composer, &time)
            })
        })
        .collect())
}

#[derive(arsenal_store::FromRow)]
struct DistRow {
    id: Uuid,
    size_bytes: i64,
    storage_key: String,
}

async fn dist_row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    name: &str,
    version: &str,
) -> arsenal_store::Result<Option<DistRow>> {
    arsenal_store::query_as(
        "SELECT id, size_bytes, storage_key FROM artifacts \
         WHERE repository_id = $1 AND name = $2 AND version = $3 AND is_deleted = false \
           AND path LIKE '%.zip' \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(repository_id)
    .bind(name)
    .bind(version)
    .fetch_optional(db)
    .await
}

async fn hosted_dist(
    state: &SharedState,
    repo: &Resolved,
    name: &str,
    version: &str,
    head: bool,
) -> Result<Option<Response>, Response> {
    let Some(row) = dist_row(&state.db, repo.repo.id, name, version)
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
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ZIP));
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    h.insert(header::CONTENT_DISPOSITION, disposition(name, version));
    Ok(Some(resp))
}

/// The raw composer.json of a zip archive.
async fn composer_json(body: &Bytes) -> Result<Map<String, Value>, Response> {
    let bad = |m: String| NexusError::plain(StatusCode::BAD_REQUEST, &m).into_response();
    let read = crate::util::bounded_archive::with_ingest_extraction_waiting(|| {
        crate::util::bounded_archive::read_metadata_from_zip(std::io::Cursor::new(&body[..]), |n| {
            n.ends_with("composer.json")
        })
    })
    .await
    .map_err(|e| e.into_response())?;
    let bytes = match read {
        Ok(Some(b)) => b,
        Ok(None) => return Err(bad("composer.json not found in archive".into())),
        Err(e) => return Err(bad(e.to_string())),
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(bad("Invalid composer.json".into())),
    }
}

async fn upload(ctx: &Ctx<'_>, version: &str, request: Request) -> Response {
    let Some(user_id) = ctx.principal.user().map(|u| u.user_id) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(request.into_body(), MAX_ARCHIVE).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let composer = match composer_json(&body).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let name = match composer.get("name").and_then(Value::as_str) {
        Some(n) if n.split('/').count() == 2 && n.split('/').all(part_ok) => n.to_lowercase(),
        _ => {
            return NexusError::plain(StatusCode::BAD_REQUEST, "Invalid package name")
                .into_response()
        }
    };
    if !part_ok(version) {
        return NexusError::plain(StatusCode::BAD_REQUEST, "Invalid version").into_response();
    }
    let path = stored_path(&name, version);
    if let Err(e) = crate::services::upload_service::validate_artifact_path(&path) {
        return NexusError::plain(StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    let existed = match dist_row(&ctx.state.db, ctx.repo.repo.id, &name, version).await {
        Ok(r) => r.is_some(),
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "composer",
        &ctx.repo.repo.key,
        &path,
        existed,
    ) {
        return refusal;
    }
    let stored = StoredFile {
        path: &path,
        name: &name,
        version: Some(version),
        content_type: ZIP,
    };
    let id = match store_bytes(ctx.state, ctx.repo, "composer", user_id, &stored, body).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let metadata = json!({"name": name, "version": version, "composer": Value::Object(composer)});
    if let Err(e) = arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'composer', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(id)
    .bind(&metadata)
    .execute(&ctx.state.db)
    .await
    {
        return db_error(e);
    }
    empty(StatusCode::CREATED)
}

async fn delete(ctx: &Ctx<'_>, name: &str, version: &str) -> Response {
    let Some(user) = ctx
        .principal
        .user()
        .cloned()
        .map(crate::compat::nexus::auth::NexusUser)
    else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let row = match dist_row(&ctx.state.db, ctx.repo.repo.id, name, version).await {
        Ok(Some(r)) => r,
        Ok(None) => return page(StatusCode::NOT_FOUND, false),
        Err(e) => return db_error(e),
    };
    if let Err(resp) = super::assets::delete_rows(ctx.state, ctx.repo, &user, &[row.id]).await {
        return resp;
    }
    empty(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------------ proxy ----

/// The upstream p2 path of `name`.
fn p2_path(name: &str, dev: bool) -> String {
    format!("p2/{name}{}.json", if dev { "~dev" } else { "" })
}

/// A failed proxy fetch: `None` for an upstream miss, the Nexus answer
/// otherwise (an unreachable or failing upstream → `503`).
fn proxy_failure(resp: Response) -> Result<Option<Value>, Response> {
    let status = resp.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if super::proxy::is_upstream_failure(status) {
        return Err(
            NexusError::html(super::proxy::upstream_failure_status("composer")).into_response(),
        );
    }
    Err(resp)
}

/// The upstream p2 document of `name` through the proxy cache of `repo`.
async fn proxy_doc(
    state: &SharedState,
    repo: &Resolved,
    name: &str,
    dev: bool,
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
        &p2_path(name, dev),
        MAX_METADATA,
    )
    .await;
    match fetched {
        Ok((bytes, _)) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(resp) => proxy_failure(resp),
    }
}

/// The upstream dist URL of `name` `version` as the proxy fetches it: the
/// upstream p2 entry's own URL when it lies below the remote, the Nexus
/// layout path below the remote otherwise.
pub fn upstream_dist(upstream: &str, entry_url: Option<&str>, name: &str, version: &str) -> String {
    let base = upstream.trim_end_matches('/');
    match entry_url {
        Some(u) if u.starts_with(&format!("{base}/")) => u.to_string(),
        _ => format!("{base}/{name}/{version}/{}", dist_file(name, version)),
    }
}

async fn proxy_dist(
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
    // The entry's original URL, from the (cached) upstream document.
    let doc = proxy_doc(state, repo, name, is_dev(version))
        .await
        .ok()
        .flatten();
    let entry_url = doc.as_ref().and_then(|d| {
        entries_of(d, name)
            .into_iter()
            .find(|e| version_of(e) == Some(version))
            .and_then(|e| e.get("dist")?.get("url")?.as_str().map(str::to_string))
    });
    let fetch = upstream_dist(upstream, entry_url.as_deref(), name, version);
    let cache_path = format!("{name}/{version}/{}", dist_file(name, version));
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        &fetch,
        &cache_path,
        crate::models::repository::RepositoryFormat::Generic,
        head,
    )
    .await;
    let file = format!("{}.zip", dist_file(name, version));
    match fetched {
        Ok(result) => {
            let resp =
                crate::api::handlers::proxy_helpers::stream_fetch_result(result, ZIP, Some(&file))
                    .unwrap_or_else(|r| r);
            let (mut parts, body) = resp.into_parts();
            parts
                .headers
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(ZIP));
            parts
                .headers
                .insert(header::CONTENT_DISPOSITION, disposition(name, version));
            Ok(Some(Response::from_parts(parts, body)))
        }
        Err(resp) => proxy_failure(resp).map(|_| None),
    }
}

// ------------------------------------------------------------- every type ----

/// The p2 entries of `name` on `repo` (dist URLs not yet rewritten for the
/// caller), `None` when it has none.
fn entries<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    name: &'a str,
    dev: bool,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<Vec<Value>>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => {
                let list = hosted_entries(&state.db, repo.repo.id, "", name, dev)
                    .await
                    .map_err(db_error)?;
                Ok((!list.is_empty()).then_some(list))
            }
            NexusType::Proxy => Ok(proxy_doc(state, repo, name, dev)
                .await?
                .map(|d| entries_of(&d, name))
                .filter(|l| !l.is_empty())),
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut per_member = Vec::new();
                for m in repo.members() {
                    let member = match handlers::find(state, m).await {
                        Ok(Some(r)) if r.format == "composer" && r.online() => r,
                        _ => continue,
                    };
                    // A member that fails is skipped, as a miss.
                    if let Ok(Some(list)) = entries(state, &member, name, dev, depth + 1).await {
                        per_member.push(list);
                    }
                }
                let merged = merge_entries(per_member);
                Ok((!merged.is_empty()).then_some(merged))
            }
        }
    })
}

/// The dist archive of `name` `version` on `repo`, `None` when it has none.
fn dist<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    name: &'a str,
    version: &'a str,
    head: bool,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<Response>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_dist(state, repo, name, version, head).await,
            NexusType::Proxy => proxy_dist(state, repo, name, version, head).await,
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for m in repo.members() {
                    let member = match handlers::find(state, m).await {
                        Ok(Some(r)) if r.format == "composer" && r.online() => r,
                        _ => continue,
                    };
                    if let Ok(Some(resp)) =
                        dist(state, &member, name, version, head, depth + 1).await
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
        assert_eq!(parse(&Method::PUT, "/"), Some(ComposerPath::Upload));
        assert_eq!(parse(&Method::POST, ""), Some(ComposerPath::Upload));
        assert_eq!(parse(&Method::GET, "/"), None);
        assert_eq!(
            parse(&Method::HEAD, "/packages.json"),
            Some(ComposerPath::Packages)
        );
        assert_eq!(
            parse(&Method::GET, "/p2/ep/pkg.json"),
            Some(ComposerPath::Metadata {
                name: "ep/pkg".into(),
                dev: false
            })
        );
        assert_eq!(
            parse(&Method::GET, "/p2/ep/pkg~dev.json"),
            Some(ComposerPath::Metadata {
                name: "ep/pkg".into(),
                dev: true
            })
        );
        assert_eq!(parse(&Method::GET, "/p2/ep/pkg"), None);
        assert_eq!(
            parse(&Method::DELETE, "/ep/pkg/1.0.0/ep-pkg-1.0.0"),
            Some(ComposerPath::Dist {
                name: "ep/pkg".into(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(parse(&Method::GET, "/ep/pkg/1.0.0/other"), None);
        assert_eq!(parse(&Method::PUT, "/ep/pkg/1.0.0/ep-pkg-1.0.0"), None);
        assert_eq!(parse(&Method::GET, "/p2/../x.json"), None);
    }

    #[test]
    fn versions_are_normalized() {
        assert_eq!(normalize("1.0.0"), "1.0.0.0");
        assert_eq!(normalize("v2.1"), "2.1.0.0");
        assert_eq!(normalize("1.2.3.4"), "1.2.3.4");
        assert_eq!(normalize("1.0.0-beta1"), "1.0.0.0-beta1");
        assert_eq!(normalize("dev-main"), "dev-main");
        assert_eq!(normalize("weird"), "weird");
        assert!(is_dev("dev-main"));
        assert!(is_dev("1.x-dev"));
        assert!(!is_dev("1.0.0"));
    }

    #[test]
    fn the_upstream_p2_paths() {
        assert_eq!(p2_path("a/b", false), "p2/a/b.json");
        assert_eq!(p2_path("a/b", true), "p2/a/b~dev.json");
    }

    #[test]
    fn packages_json_names_the_metadata_url() {
        let d = packages_doc("http://h/repository/c");
        assert_eq!(d["metadata-url"], "http://h/repository/c/p2/%package%.json");
        assert_eq!(d["warning-versions"], "<1.999");
        assert!(d["warning"].as_str().unwrap().contains("Composer 1"));
    }

    #[test]
    fn hosted_entries_carry_the_nexus_fields() {
        let c = json!({"name": "ep/p", "description": "d", "type": "library", "license": "MIT",
                       "require": {"php": ">=7"}, "version": "3.0.0", "homepage": null});
        let e = hosted_entry(
            "http://h/repository/c",
            "ep/p",
            "1.0.0",
            Some(&c),
            "2026-01-01T00:00:00+00:00",
        );
        assert_eq!(e["version"], "1.0.0");
        assert_eq!(e["version_normalized"], "1.0.0.0");
        assert_eq!(e["license"], json!(["MIT"]));
        assert_eq!(e["require"], json!({"php": ">=7"}));
        assert!(e.get("homepage").is_none());
        assert_eq!(
            e["dist"],
            json!({"url": "http://h/repository/c/ep/p/1.0.0/ep-p-1.0.0", "type": "zip"})
        );
    }

    #[test]
    fn dists_are_rewritten_and_members_merged() {
        let mut list = vec![
            json!({"version": "1.0.0", "dist": {"url": "http://up/x", "type": "zip", "shasum": ""}}),
        ];
        rewrite_dists("http://h/repository/p", "a/b", &mut list);
        assert_eq!(
            list[0]["dist"]["url"],
            "http://h/repository/p/a/b/1.0.0/a-b-1.0.0"
        );
        assert_eq!(list[0]["dist"]["shasum"], "");
        let merged = merge_entries(vec![
            vec![json!({"version": "1", "from": "a"})],
            vec![
                json!({"version": "1", "from": "b"}),
                json!({"version": "2"}),
                json!({}),
            ],
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0]["from"], "a");
    }

    #[test]
    fn minified_documents_are_expanded() {
        let doc = json!({"minified": "composer/2.0", "packages": {"a/b": [
            {"name": "a/b", "version": "2.0.0", "description": "x"},
            {"version": "1.0.0", "description": "__unset"}
        ]}});
        let e = entries_of(&doc, "a/b");
        assert_eq!(e[1]["name"], "a/b");
        assert!(e[1].get("description").is_none());
        assert_eq!(entries_of(&json!({}), "a/b"), Vec::<Value>::new());
    }

    #[test]
    fn upstream_dist_urls_stay_below_the_remote() {
        assert_eq!(
            upstream_dist("http://u/r/", Some("http://u/r/a/b/1/a-b-1"), "a/b", "1"),
            "http://u/r/a/b/1/a-b-1"
        );
        assert_eq!(
            upstream_dist("http://u/r", Some("http://evil/x.zip"), "a/b", "1"),
            "http://u/r/a/b/1/a-b-1"
        );
        assert_eq!(
            upstream_dist("http://u/r", None, "a/b", "1"),
            "http://u/r/a/b/1/a-b-1"
        );
    }

    #[test]
    fn the_version_query() {
        assert_eq!(version_param(Some("version=1.0.0")), Some("1.0.0".into()));
        assert_eq!(
            version_param(Some("a=b&version=dev-main")),
            Some("dev-main".into())
        );
        assert_eq!(version_param(Some("version=")), None);
        assert_eq!(version_param(None), None);
    }
}
