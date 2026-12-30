//! NuGet (plan L3): `$AF/api/nuget/<key>` (V2) and `$AF/api/nuget/v3/<key>`
//! over packages stored as `[<sub/path>/]<Id>.<Version>.nupkg`.
//!
//! The native handler serves the V2 OData feed, the V3 registration and
//! search, and downloads: they read the `artifacts` rows by lowercased id
//! and version, with the `.nuspec` fields in `artifact_metadata`. What
//! Artifactory adds:
//!
//! - a push (`PUT` on the V2 or V3 root, or on a V2 sub path) is a content
//!   deploy of `<Id>.<Version>.nupkg` (the normalized version with
//!   `enableNormalizedVersion`), so the repository's own permissions and
//!   deploy rules apply. Any `.nupkg` stored in the repository is indexed
//!   from its own `.nuspec` ([`NugetHooks::after_deploy`]);
//! - a `.snupkg` pushed to `v3/<key>/symbols` is stored next to it;
//! - `DELETE <Id>/<Version>` deletes the stored file;
//! - an Artifactory-shaped V3 service index without `PackageBaseAddress`;
//! - SemVer 2 versions only appear in the V2 feed with `semVerLevel=2.0.0`;
//! - a remote's native upstream is its `v3FeedUrl`, else `url` +
//!   `feedContextPath`.

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::api::handlers::nuget as native_nuget;
use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::formats::urls::Bases;
use crate::compat::formats::{authz, selfupstream};

use super::{body_text, content_uri, deploy_bytes, sub_request, upload_bytes};

/// The largest package a push accepts.
const MAX_PACKAGE: usize = 1 << 30;

/// The NuGet normalized form of a version: no leading zeros, at least three
/// numeric parts, a zero fourth part dropped, no build metadata. A version
/// whose numeric part does not parse is returned unchanged.
pub fn normalize_version(version: &str) -> String {
    let version = version.trim();
    let no_meta = version.split('+').next().unwrap_or(version);
    let (numeric, pre) = match no_meta.split_once('-') {
        Some((n, p)) => (n, Some(p)),
        None => (no_meta, None),
    };
    let parts: Option<Vec<u64>> = numeric.split('.').map(|p| p.parse().ok()).collect();
    let Some(mut parts) = parts.filter(|p| (1..=4).contains(&p.len())) else {
        return version.to_string();
    };
    while parts.len() < 3 {
        parts.push(0);
    }
    if parts.len() == 4 && parts[3] == 0 {
        parts.pop();
    }
    let numeric: Vec<String> = parts.iter().map(u64::to_string).collect();
    match pre {
        Some(p) => format!("{}-{p}", numeric.join(".")),
        None => numeric.join("."),
    }
}

/// A SemVer 2.0.0 version in NuGet's sense: a dotted pre-release label or
/// build metadata.
pub fn is_semver2(version: &str) -> bool {
    version.contains('+')
        || version
            .split_once('-')
            .is_some_and(|(_, pre)| pre.contains('.'))
}

/// Whether a feed query asks for SemVer 2 versions (`semVerLevel=2.0.0`).
pub fn wants_semver2(query: Option<&str>) -> bool {
    query.unwrap_or("").split('&').any(|kv| {
        kv.split_once('=').is_some_and(|(k, v)| {
            k.eq_ignore_ascii_case("semVerLevel") && v.trim_start_matches('\'').starts_with('2')
        })
    })
}

/// An id or version that may be spliced into a file name.
fn valid_coordinate(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// The storage path of a package (`ext` = `nupkg` or `snupkg`) under the
/// optional `sub` folder. `None` for a coordinate or folder that cannot be
/// a path.
pub fn package_path(sub: &str, id: &str, version: &str, ext: &str) -> Option<String> {
    if !valid_coordinate(id) || !valid_coordinate(version) {
        return None;
    }
    let sub = sub.trim_matches('/');
    let mut path = String::new();
    for segment in sub.split('/').filter(|s| !s.is_empty()) {
        if matches!(segment, "." | "..") || segment.contains('\\') {
            return None;
        }
        path.push_str(segment);
        path.push('/');
    }
    path.push_str(&format!("{id}.{version}.{ext}"));
    Some(path)
}

/// A V2 client-API operation this module answers itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V2Op<'a> {
    /// `PUT <key>[/<sub/path>]` (or the NuGet.org-style `api/v2/package`)
    Push { sub: &'a str },
    /// `DELETE <key>/<Id>/<Version>` (or `api/v2/package/<Id>/<Version>`)
    Delete { id: &'a str, version: &'a str },
    /// A feed query whose SemVer 2 entries may have to be hidden.
    Feed,
}

/// The V2 operation `rest` (the path after the key) names.
pub fn parse_v2<'a>(method: &Method, rest: &'a str) -> Option<V2Op<'a>> {
    let rest = rest.trim_matches('/');
    let package = rest
        .strip_prefix("api/v2/package")
        .filter(|r| r.is_empty() || r.starts_with('/'))
        .map(|r| r.trim_start_matches('/'));
    match *method {
        Method::PUT => Some(V2Op::Push {
            sub: package.unwrap_or(rest),
        }),
        Method::DELETE => {
            let (id, version) = package.unwrap_or(rest).split_once('/')?;
            (valid_coordinate(id) && valid_coordinate(version))
                .then_some(V2Op::Delete { id, version })
        }
        Method::GET | Method::HEAD => ["FindPackagesById(", "Packages(", "Search("]
            .iter()
            .any(|p| rest.starts_with(p))
            .then_some(V2Op::Feed),
        _ => None,
    }
}

/// A V3 client-API operation this module answers itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3Op {
    /// `PUT v3/<key>`
    Push,
    /// `PUT v3/<key>/symbols`
    Symbols,
    /// `GET v3/<key>/index.json`
    ServiceIndex,
}

/// The V3 operation `rest` (the path after the key) names.
pub fn parse_v3(method: &Method, rest: &str) -> Option<V3Op> {
    match (method, rest.trim_matches('/')) {
        (&Method::PUT, "") => Some(V3Op::Push),
        (&Method::PUT, "symbols") => Some(V3Op::Symbols),
        (&Method::GET | &Method::HEAD, "index.json") => Some(V3Op::ServiceIndex),
        _ => None,
    }
}

/// The V3 service index Artifactory serves: search, registration and the
/// publish endpoints, no flat container (`PackageBaseAddress`).
pub fn service_index(af: &str, key: &str) -> Value {
    let v3 = format!("{af}/api/nuget/v3/{key}");
    let query = format!("{v3}/query");
    let registration = format!("{v3}/registration/");
    let resource =
        |id: &str, ty: &str, comment: &str| json!({"@id": id, "@type": ty, "comment": comment});
    json!({
        "version": "3.0.0",
        "resources": [
            resource(&query, "SearchQueryService", "Query endpoint of NuGet Search service"),
            resource(&query, "SearchQueryService/3.0.0-beta", "Query endpoint of NuGet Search service"),
            resource(&query, "SearchQueryService/3.0.0-rc", "Query endpoint of NuGet Search service"),
            resource(&registration, "RegistrationsBaseUrl", "Base URL of where NuGet packages are stored"),
            resource(&registration, "RegistrationsBaseUrl/3.0.0-beta", "Base URL of where NuGet packages are stored"),
            resource(&registration, "RegistrationsBaseUrl/3.0.0-rc", "Base URL of where NuGet packages are stored"),
            resource(&registration, "RegistrationsBaseUrl/3.6.0", "Base URL of where NuGet packages are stored, SemVer 2.0.0"),
            resource(&format!("{af}/api/nuget/{key}"), "PackagePublish/2.0.0", "Push endpoint"),
            resource(&format!("{v3}/symbols"), "SymbolPackagePublish/4.9.0", "Symbol package push endpoint"),
        ]
    })
}

/// An Atom feed without the entries whose `<d:Version>` is SemVer 2.
pub fn hide_semver2(feed: &str) -> String {
    let mut out = String::with_capacity(feed.len());
    let mut rest = feed;
    while let Some(start) = find_entry(rest) {
        let Some(len) = rest[start..].find("</entry>") else {
            break;
        };
        let end = start + len + "</entry>".len();
        out.push_str(&rest[..start]);
        let entry = &rest[start..end];
        let version = entry
            .split_once("<d:Version>")
            .and_then(|(_, v)| v.split_once('<'))
            .map(|(v, _)| v);
        if !version.is_some_and(is_semver2) {
            out.push_str(entry);
        } else {
            // Drop the entry's trailing newline with it.
            rest = rest[end..].strip_prefix('\n').unwrap_or(&rest[end..]);
            continue;
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The offset of the next `<entry>` / `<entry ...>` element.
fn find_entry(s: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = s[from..].find("<entry") {
        let at = from + i;
        if matches!(s[at + 6..].chars().next(), Some('>' | ' ' | '\n' | '\t')) {
            return Some(at);
        }
        from = at + 6;
    }
    None
}

/// The native upstream of a NuGet remote: `v3FeedUrl` when set, else `url`
/// joined with `feedContextPath`. `None` when the URL itself is the feed.
pub fn native_upstream(url: &str, config: &Value) -> Option<String> {
    let field = |k: &str| {
        config
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    if let Some(v3) = field("v3FeedUrl") {
        return Some(v3.to_string());
    }
    let feed = field("feedContextPath")?.trim_matches('/');
    (!feed.is_empty()).then(|| format!("{}/{feed}", url.trim_end_matches('/')))
}

/// `X-NuGet-ApiKey: <user>:<password>` (what Artifactory documents for
/// `nuget push -ApiKey`) or a bare access token, as an `Authorization`
/// header for the content layer. `None` when the caller already sends one.
pub fn api_key_authorization(headers: &HeaderMap) -> Option<HeaderValue> {
    if headers.contains_key(header::AUTHORIZATION) {
        return None;
    }
    let key = headers.get("x-nuget-apikey")?.to_str().ok()?.trim();
    if key.is_empty() {
        return None;
    }
    let value = if key.contains(':') {
        use base64::Engine as _;
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(key)
        )
    } else {
        format!("Bearer {key}")
    };
    HeaderValue::from_str(&value).ok()
}

fn hosted(repo: &FmtRepo) -> bool {
    matches!(repo.rclass.as_str(), "local" | "federated" | "virtual")
}

fn normalized(repo: &FmtRepo) -> bool {
    repo.config
        .get("enableNormalizedVersion")
        .and_then(Value::as_bool)
        == Some(true)
}

async fn nuget_repo(state: &SharedState, key: &str) -> Option<FmtRepo> {
    hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "nuget")
}

/// Serve `/artifactory/api/nuget/<key>/<rest>`, or hand the request back
/// for the native handler.
pub async fn serve_v2(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if let Some(extra) = parse_v2_extra(request.method(), rest) {
        return serve_v2_extra(state, key, extra, request).await;
    }
    if let Some((id, version)) = download_coordinates(request.method(), rest) {
        if let Some(repo) = nuget_repo(state, key).await {
            if repo.rclass == "remote"
                && crate::compat::formats::smart::is_smart(state, &repo).await
            {
                return Ok(smart_download(state, &repo, id, version, request).await);
            }
        }
        return Err(Box::new(request));
    }
    let Some(op) = parse_v2(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = nuget_repo(state, key).await else {
        return Err(Box::new(request));
    };
    match op {
        V2Op::Push { sub } if hosted(&repo) => {
            let sub = sub.to_string();
            Ok(push(&repo, request, &sub, "nupkg").await)
        }
        V2Op::Delete { id, version } if repo.rclass != "remote" => {
            let (id, version) = (id.to_string(), version.to_string());
            let headers = with_api_key(request.headers());
            // A repository the caller cannot see answers exactly like a
            // missing one: the native route decides (review finding 3).
            if authz::hidden(&headers, key).await {
                return Err(Box::new(request));
            }
            drop(request);
            Ok(delete(state, &repo, &headers, &id, &version).await)
        }
        _ => Err(Box::new(request)),
    }
}

/// `(id, version)` of a `GET|HEAD Download/<Id>/<Version>` package download.
pub fn download_coordinates<'a>(method: &Method, rest: &'a str) -> Option<(&'a str, &'a str)> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let tail = rest.trim_matches('/').strip_prefix("Download/")?;
    let (id, version) = tail.split_once('/')?;
    (valid_coordinate(id) && valid_coordinate(version)).then_some((id, version))
}

/// The cache path of a package a remote fetched: `<Id>.<Version>.nupkg`
/// at the cache root, as the original stores it.
pub fn remote_cache_path(id: &str, version: &str) -> String {
    format!("{id}.{version}.nupkg")
}

/// A smart remote's package download (LANG-060): fetched from the upstream
/// Artifactory's `<url>/<downloadContextPath>/<Id>/<Version>` and cached at
/// [`remote_cache_path`], behind the same curation gate as the native route.
async fn smart_download(
    state: &SharedState,
    repo: &FmtRepo,
    id: &str,
    version: &str,
    request: Request,
) -> Response {
    let headers = with_api_key(request.headers());
    if let Err(refused) = super::readable(&headers, &repo.key).await {
        return refused;
    }
    let is_head = request.method() == Method::HEAD;
    drop(request);
    if let Err(blocked) = proxy_helpers::enforce_curation_lookup(
        &state.db,
        repo.id,
        &repo.key,
        "remote",
        &id.to_lowercase(),
        Some(version),
    )
    .await
    {
        return blocked;
    }
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        crate::compat::formats::cloud::huggingface::upstream_url(state, repo).await,
    ) else {
        return ArtifactoryError::not_found("Not Found").into_response();
    };
    let context = repo
        .config
        .get("downloadContextPath")
        .and_then(Value::as_str)
        .map(|c| c.trim_matches('/'))
        .filter(|c| !c.is_empty())
        .unwrap_or("Download");
    let fetch = format!(
        "{upstream}/{context}/{}/{}",
        urlencoding::encode(id),
        urlencoding::encode(version)
    );
    let cache = remote_cache_path(id, version);
    let fetched = proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.id,
        &repo.key,
        &upstream,
        &fetch,
        &cache,
        crate::models::repository::RepositoryFormat::Nuget,
        is_head,
    )
    .await
    .and_then(|r| proxy_helpers::stream_fetch_result(r, "application/octet-stream", Some(&cache)));
    match fetched {
        Ok(resp) => resp,
        Err(resp) if resp.status().is_client_error() => {
            ArtifactoryError::not_found(format!("Unable to find item: {}/{cache}", repo.key))
                .into_response()
        }
        Err(resp) => content::translate(&Method::GET, resp).await,
    }
}

/// Serve `/artifactory/api/nuget/v3/<key>/<rest>`, or hand the request back.
pub async fn serve_v3(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if let Some(extra) = parse_v3_extra(request.method(), rest) {
        return serve_v3_extra(state, key, extra, request).await;
    }
    let Some(op) = parse_v3(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = nuget_repo(state, key).await else {
        return Err(Box::new(request));
    };
    match op {
        V3Op::Push if hosted(&repo) => Ok(push(&repo, request, "", "nupkg").await),
        V3Op::Symbols if hosted(&repo) => Ok(push(&repo, request, "", "snupkg").await),
        V3Op::ServiceIndex => {
            let gate = crate::compat::later::format_ops::nuget_index_gate(
                request.headers(),
                &repo.key,
                request.uri().path(),
            );
            if let Some(refused) = gate.await {
                return Ok(refused); // H25
            }
            let bases = Bases::of_request(request.headers(), request.uri());
            let body = service_index(&bases.af, &repo.key).to_string();
            Ok((
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                body,
            )
                .into_response())
        }
        _ => Err(Box::new(request)),
    }
}

/// Hide SemVer 2 entries from a V2 feed response unless the query asks for
/// them.
pub async fn filter_feed(
    method: &Method,
    rest: &str,
    query: Option<&str>,
    resp: Response,
) -> Response {
    if !matches!(parse_v2(method, rest), Some(V2Op::Feed))
        || wants_semver2(query)
        || resp.status() != StatusCode::OK
    {
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    let text = body_text(Response::new(body)).await;
    let filtered = hide_semver2(&text);
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(filtered))
}

/// The `.nuspec` of a package.
fn nuspec_of(bytes: &Bytes) -> Option<native_nuget::NuspecInfo> {
    native_nuget::parse_nuspec_from_reader(std::io::Cursor::new(bytes.as_ref()))
        .ok()
        .filter(|n| !n.id.is_empty() && !n.version.is_empty())
}

/// `nuget push` / `dotnet nuget push`: the package becomes a content deploy
/// of `[<sub>/]<Id>.<Version>.<ext>` with the caller's credentials. The
/// deploy's `after_deploy` indexes it before answering.
async fn push(repo: &FmtRepo, request: Request, sub: &str, ext: &str) -> Response {
    let mut headers = request.headers().clone();
    if let Some(auth) = api_key_authorization(&headers) {
        headers.insert(header::AUTHORIZATION, auth);
    }
    let bytes = match upload_bytes(request, None, MAX_PACKAGE).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(nuspec) = nuspec_of(&bytes) else {
        return ArtifactoryError::bad_request("The package has no valid .nuspec (id and version)")
            .into_response();
    };
    let version = if normalized(repo) {
        normalize_version(&nuspec.version)
    } else {
        nuspec.version.clone()
    };
    let Some(path) = package_path(sub, &nuspec.id, &version, ext) else {
        return ArtifactoryError::bad_request("Invalid package id, version or target path")
            .into_response();
    };
    if let Err(resp) = deploy_bytes(&headers, &repo.key, &path, bytes).await {
        return resp;
    }
    let message = if ext == "snupkg" {
        format!("Successfully uploaded symbol package {path}")
    } else {
        String::new()
    };
    (StatusCode::CREATED, message).into_response()
}

/// The caller's headers with an `X-NuGet-ApiKey` turned into the
/// `Authorization` the content layer resolves.
fn with_api_key(headers: &HeaderMap) -> HeaderMap {
    let mut headers = headers.clone();
    if let Some(auth) = api_key_authorization(&headers) {
        headers.insert(header::AUTHORIZATION, auth);
    }
    headers
}

/// `DELETE <Id>/<Version>`: delete the stored package with the caller's
/// credentials (`headers`, see [`with_api_key`]).
async fn delete(
    state: &SharedState,
    repo: &FmtRepo,
    headers: &HeaderMap,
    id: &str,
    version: &str,
) -> Response {
    let path: Option<String> = arsenal_store::query_scalar(
        "SELECT path FROM artifacts WHERE repository_id = $1 AND LOWER(name) = $2 \
         AND (version = $3 OR version = $4) AND is_deleted = false \
         AND path LIKE '%.nupkg' ORDER BY created_at LIMIT 1",
    )
    .bind(repo.id)
    .bind(id.to_lowercase())
    .bind(version)
    .bind(normalize_version(version))
    .fetch_optional(&state.db)
    .await
    .unwrap_or(None);
    let Some(path) = path else {
        return ArtifactoryError::not_found(format!("Package {id} {version} not found"))
            .into_response();
    };
    let Some(del) = sub_request(headers, &Method::DELETE, &content_uri(&repo.key, &path)) else {
        return ArtifactoryError::bad_request("Invalid package path").into_response();
    };
    let answered = selfupstream::oneshot(del)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
    if !answered.status().is_success() {
        return content::translate(&Method::DELETE, answered).await;
    }
    StatusCode::OK.into_response()
}

/// Make the `.nupkg` stored at `path` the package its `.nuspec` names: the
/// row's name/version, the native push metadata and the package catalog.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    if !path.ends_with(".nupkg") {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Some(mut nuspec) = nuspec_of(&bytes) else {
        return Ok(false);
    };
    if normalized(repo) {
        nuspec.version = normalize_version(&nuspec.version);
    }
    let id_lower = nuspec.id.to_lowercase();
    let row: Option<(uuid::Uuid, i64, String)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false \
         RETURNING id, size_bytes, btrim(checksum_sha256::text)",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&id_lower)
    .bind(&nuspec.version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id, size, sha256)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let metadata = native_nuget::build_nuget_push_metadata(&nuspec);
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, 'nuget', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let catalog_name = native_nuget::existing_catalog_name(&state.db, repo.id, &id_lower)
        .await
        .unwrap_or_else(|| nuspec.id.clone());
    let description = (!nuspec.description.is_empty()).then_some(nuspec.description.as_str());
    crate::services::package_service::PackageService::new(state.db.clone())
        .try_create_or_update_from_artifact(
            repo.id,
            &catalog_name,
            &nuspec.version,
            size,
            &sha256,
            description,
            Some(json!({ "format": "nuget" })),
        )
        .await;
    Ok(true)
}

/// H8 for NuGet remotes: point the native upstream at the feed the
/// Artifactory configuration names.
pub async fn on_created(state: &SharedState, key: &str) {
    let Some(repo) = nuget_repo(state, key).await else {
        return;
    };
    if repo.rclass != "remote" {
        return;
    }
    let url: Option<Option<String>> =
        arsenal_store::query_scalar("SELECT upstream_url FROM repositories WHERE id = $1")
            .bind(repo.id)
            .fetch_optional(&state.db)
            .await
            .unwrap_or(None);
    let Some(upstream) = url
        .flatten()
        .and_then(|u| native_upstream(&u, &repo.config))
    else {
        return;
    };
    if let Err(e) = arsenal_store::query("UPDATE repositories SET upstream_url = $2 WHERE id = $1")
        .bind(repo.id)
        .bind(&upstream)
        .execute(&state.db)
        .await
    {
        tracing::warn!(error = %e, key, "NuGet remote upstream not set");
    }
}

/// Hooks of `nuget` repositories.
pub struct NugetHooks;

#[async_trait]
impl FormatHooks for NugetHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "NuGet package not indexed");
        }
    }

    /// Index every stored package that has no NuGet metadata yet.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.path LIKE '%.nupkg' AND a.is_deleted = false \
               AND m.artifact_id IS NULL",
        )
        .bind(repo.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for path in &paths {
            index_stored(state, repo, path).await?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------ V2 extras ----

/// A V2 OData route this module answers on its own (LANG-047, LANG-069).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V2Extra {
    /// `<verb>/$count`: the number of entries `<verb>` answers.
    Count(String),
    /// `GetUpdates()`: the newer versions of the given packages.
    GetUpdates,
    /// `Packages(Id='..',Version='..')/<Property>`: one property of one entry.
    Property { entity: String, property: String },
    /// `<Id>.<Version>.nupkg` at the feed root: the package file.
    File(String),
    /// `POST $batch`: deprecated, never successful.
    Batch,
}

/// The OData verbs whose answer is a feed.
const FEED_VERBS: [&str; 4] = ["FindPackagesById(", "Packages(", "Search(", "GetUpdates("];

/// The V2 extra `<method> <rest>` names, `None` for anything else.
pub fn parse_v2_extra(method: &Method, rest: &str) -> Option<V2Extra> {
    let rest = rest.trim_matches('/').replace("%24", "$");
    if *method == Method::POST {
        return (rest == "$batch").then_some(V2Extra::Batch);
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    if let Some(verb) = rest.strip_suffix("/$count") {
        let feed = FEED_VERBS.iter().any(|v| verb.starts_with(v)) && verb.ends_with(')');
        return feed.then(|| V2Extra::Count(verb.to_string()));
    }
    if rest.starts_with("GetUpdates(") && rest.ends_with(')') {
        return Some(V2Extra::GetUpdates);
    }
    if let Some((entity, property)) = rest.rsplit_once(")/") {
        let property_name =
            !property.is_empty() && property.chars().all(|c| c.is_ascii_alphanumeric());
        return (entity.starts_with("Packages(") && property_name).then(|| V2Extra::Property {
            entity: format!("{entity})"),
            property: property.to_string(),
        });
    }
    let file = !rest.contains('/')
        && rest.to_ascii_lowercase().ends_with(".nupkg")
        && valid_coordinate(&rest);
    file.then_some(V2Extra::File(rest))
}

/// The text before the first entry of an Atom feed (without `</feed>`) and
/// its `<entry>` elements.
pub fn split_feed(feed: &str) -> (String, Vec<String>) {
    let mut entries = Vec::new();
    let mut head = None;
    let mut rest = feed;
    while let Some(start) = find_entry(rest) {
        let Some(len) = rest[start..].find("</entry>") else {
            break;
        };
        let end = start + len + "</entry>".len();
        if head.is_none() {
            head = Some(rest[..start].to_string());
        }
        entries.push(rest[start..end].to_string());
        rest = &rest[end..];
    }
    let head = head.unwrap_or_else(|| {
        feed.rfind("</feed>")
            .map(|i| feed[..i].to_string())
            .unwrap_or_default()
    });
    (head, entries)
}

/// A feed of `entries` below `head` (see [`split_feed`]).
pub fn join_feed(head: &str, entries: &[String]) -> String {
    let mut feed = head.to_string();
    for entry in entries {
        feed.push_str(entry);
        feed.push('\n');
    }
    feed.push_str("</feed>");
    feed
}

/// The raw (still XML-escaped) value of `<d:<property>>` in an entry.
pub fn entry_property<'a>(entry: &'a str, property: &str) -> Option<&'a str> {
    let open = format!("<d:{property}");
    let mut from = 0;
    while let Some(i) = entry[from..].find(&open) {
        let at = from + i + open.len();
        let after = &entry[at..];
        match after.chars().next() {
            Some('>' | ' ') => {
                let tag_end = after.find('>')?;
                if after[..tag_end].ends_with('/') {
                    return Some("");
                }
                let value = &after[tag_end + 1..];
                let close = value.find(&format!("</d:{property}>"))?;
                return Some(&value[..close]);
            }
            _ => from = at,
        }
    }
    None
}

/// The decoded value of OData argument `name` in a query (quotes removed).
fn odata_arg(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        if !k.eq_ignore_ascii_case(name) {
            return None;
        }
        let v = urlencoding::decode(&v.replace('+', " ")).ok()?.into_owned();
        Some(v.trim().trim_matches('\'').to_string())
    })
}

/// A `GetUpdates()` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updates {
    /// `(package id, installed version)` pairs.
    pub packages: Vec<(String, String)>,
    pub prerelease: bool,
    pub all_versions: bool,
}

/// The `GetUpdates()` arguments of `query`.
pub fn parse_updates(query: &str) -> Updates {
    let list = |name: &str| -> Vec<String> {
        odata_arg(query, name)
            .map(|v| v.split('|').map(|s| s.trim().to_string()).collect())
            .unwrap_or_default()
    };
    let flag = |name: &str| odata_arg(query, name).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let packages = list("packageIds")
        .into_iter()
        .zip(list("versions"))
        .filter(|(id, v)| !id.is_empty() && !v.is_empty())
        .collect();
    Updates {
        packages,
        prerelease: flag("includePrerelease"),
        all_versions: flag("includeAllVersions"),
    }
}

/// The entries of one package's feed that update `installed`: newer
/// versions (no pre-releases unless asked for), only the latest unless
/// `all_versions`.
pub fn select_updates(
    entries: Vec<String>,
    installed: &str,
    prerelease: bool,
    all_versions: bool,
) -> Vec<String> {
    use crate::services::curation_service::version_compare;
    let mut newer: Vec<(String, String)> = entries
        .into_iter()
        .filter_map(|e| {
            let v = entry_property(&e, "Version")?.to_string();
            (version_compare(&v, installed) > 0 && (prerelease || !v.contains('-')))
                .then_some((v, e))
        })
        .collect();
    newer.sort_by(|a, b| version_compare(&a.0, &b.0).cmp(&0));
    if !all_versions && newer.len() > 1 {
        newer.drain(..newer.len() - 1);
    }
    newer.into_iter().map(|(_, e)| e).collect()
}

/// `path` (an OData verb) with the query of the request, if any.
fn with_query(path: &str, query: &str) -> String {
    if query.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{query}")
    }
}

/// The feed `GET $AF/api/nuget/<key>/<path_and_query>` answers the caller.
async fn v2_feed(
    headers: &HeaderMap,
    key: &str,
    path_and_query: &str,
) -> Result<(String, Vec<String>), Response> {
    let uri = format!("/artifactory/api/nuget/{key}/{path_and_query}");
    let request = sub_request(headers, &Method::GET, &uri)
        .ok_or_else(|| ArtifactoryError::bad_request("Invalid OData request").into_response())?;
    let resp = selfupstream::oneshot(request)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
    if resp.status() != StatusCode::OK {
        return Err(resp);
    }
    Ok(split_feed(&body_text(resp).await))
}

/// The `GetUpdates()` feed: head and entries.
async fn updates(
    headers: &HeaderMap,
    key: &str,
    query: &str,
) -> Result<(String, Vec<String>), Response> {
    let request = parse_updates(query);
    let semver = odata_arg(query, "semVerLevel")
        .map(|v| format!("&semVerLevel={}", urlencoding::encode(&v)))
        .unwrap_or_default();
    let mut head = None;
    let mut selected = Vec::new();
    for (id, installed) in &request.packages {
        let path = format!(
            "FindPackagesById()?id='{}'{semver}",
            urlencoding::encode(id)
        );
        let (h, entries) = v2_feed(headers, key, &path).await?;
        head.get_or_insert(h);
        selected.extend(select_updates(
            entries,
            installed,
            request.prerelease,
            request.all_versions,
        ));
    }
    let head = match head {
        Some(h) => h,
        // No package asked about: an empty feed of the repository.
        None => v2_feed(headers, key, "Packages()?$top=0").await?.0,
    };
    Ok((head, selected))
}

fn atom(head: bool, body: String) -> Response {
    let body = if head { String::new() } else { body };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/atom+xml;charset=utf-8")],
        body,
    )
        .into_response()
}

/// Answer a [`V2Extra`]; `Err` hands the request to the native handler.
async fn serve_v2_extra(
    state: &SharedState,
    key: &str,
    extra: V2Extra,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = nuget_repo(state, key).await else {
        return Err(Box::new(request));
    };
    let headers = with_api_key(request.headers());
    let query = request.uri().query().unwrap_or("").to_string();
    let head = request.method() == Method::HEAD;
    let answer = |r: Result<Response, Response>| Ok(r.unwrap_or_else(|e| e));
    match extra {
        V2Extra::Batch => Ok(if request.headers().contains_key(header::CONTENT_TYPE) {
            ArtifactoryError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Unsupported Media Type",
            )
            .into_response()
        } else {
            ArtifactoryError::not_found("$batch request was deprecated.").into_response()
        }),
        V2Extra::Count(verb) => answer(
            async {
                let (_, entries) = if verb.starts_with("GetUpdates(") {
                    updates(&headers, key, &query).await?
                } else {
                    v2_feed(&headers, key, &with_query(&verb, &query)).await?
                };
                Ok((
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/plain;charset=utf-8")],
                    entries.len().to_string(),
                )
                    .into_response())
            }
            .await,
        ),
        V2Extra::GetUpdates => answer(
            updates(&headers, key, &query)
                .await
                .map(|(h, entries)| atom(head, join_feed(&h, &entries))),
        ),
        V2Extra::Property { entity, property } => answer(
            async {
                let (_, entries) = v2_feed(&headers, key, &with_query(&entity, &query)).await?;
                let value = entries
                    .first()
                    .and_then(|e| entry_property(e, &property))
                    .ok_or_else(|| {
                        ArtifactoryError::not_found(format!(
                            "Resource not found for the segment '{property}'."
                        ))
                        .into_response()
                    })?;
                let body = format!(
                    "<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?>\n\
                     <{property} xmlns=\"http://schemas.microsoft.com/ado/2007/08/dataservices\">{value}</{property}>"
                );
                Ok((
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "application/xml;charset=utf-8")],
                    body,
                )
                    .into_response())
            }
            .await,
        ),
        V2Extra::File(name) => {
            if repo.rclass == "remote" || authz::hidden(&headers, key).await {
                return Err(Box::new(request));
            }
            match stored_package(state, &repo, &name).await {
                Some(path) => Ok(super::stored(request, &content_uri(key, &path)).await),
                None => Ok(ArtifactoryError::not_found(format!("Could not find {name}"))
                    .into_response()),
            }
        }
    }
}

/// The path of the stored package whose file name is `name` (any case) in
/// a local, or in a virtual's local members (served through the virtual).
async fn stored_package(state: &SharedState, repo: &FmtRepo, name: &str) -> Option<String> {
    let ids: Vec<uuid::Uuid> = if repo.rclass == "virtual" {
        proxy_helpers::fetch_virtual_members(&state.db, repo.id)
            .await
            .ok()?
            .into_iter()
            .filter(|m| m.repo_type != crate::models::repository::RepositoryType::Remote)
            .map(|m| m.id)
            .collect()
    } else {
        vec![repo.id]
    };
    arsenal_store::query_scalar(
        "SELECT path FROM artifacts WHERE repository_id = ANY($1) AND is_deleted = false \
         AND LOWER(regexp_replace(path, '^.*/', '')) = LOWER($2) \
         ORDER BY (path = $2) DESC, created_at LIMIT 1",
    )
    .bind(&ids)
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .unwrap_or(None)
}

// ------------------------------------------------------------ V3 extras ----

/// A V3 route this module answers on its own (LANG-048).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3Extra {
    /// `<reg>/<id>/<version>.json`: a registration leaf.
    Leaf {
        reg: &'static str,
        id: String,
        version: String,
    },
    /// `<reg>/<id>/page/<lower>/<upper>.json`: a registration page.
    Page {
        reg: &'static str,
        id: String,
        lower: String,
        upper: String,
    },
    /// `registration-semver2/<id>/index.json`.
    Semver2Index(String),
    /// `<reg>/Download/<Id>/<version>`: the package bytes.
    Download { id: String, version: String },
    /// `v3-index/repository-signatures/<version>/index.json`.
    Signatures(String),
    /// `<file>.pdb/<GUID>/<file>.pdb`: a symbol server lookup.
    Symbol,
}

fn registration_base(segment: &str) -> Option<&'static str> {
    match segment {
        "registration" => Some("registration"),
        "registration-semver2" => Some("registration-semver2"),
        _ => None,
    }
}

/// The V3 extra `<method> <rest>` names, `None` for anything else.
pub fn parse_v3_extra(method: &Method, rest: &str) -> Option<V3Extra> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let segments: Vec<&str> = rest.trim_matches('/').split('/').collect();
    let owned = |s: &str| decode(s);
    match segments.as_slice() {
        ["v3-index", "repository-signatures", v, "index.json"]
            if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.') =>
        {
            Some(V3Extra::Signatures(v.to_string()))
        }
        [reg, "Download", id, version] if registration_base(reg).is_some() => {
            let (id, version) = (owned(id), owned(version));
            (valid_coordinate(&id) && valid_coordinate(&version))
                .then_some(V3Extra::Download { id, version })
        }
        [reg, id, "page", lower, upper] => Some(V3Extra::Page {
            reg: registration_base(reg)?,
            id: owned(id),
            lower: owned(lower),
            upper: owned(upper.strip_suffix(".json")?),
        }),
        ["registration-semver2", id, "index.json"] => Some(V3Extra::Semver2Index(owned(id))),
        [reg, id, leaf] if registration_base(reg).is_some() && *leaf != "index.json" => {
            Some(V3Extra::Leaf {
                reg: registration_base(reg)?,
                id: owned(id),
                version: owned(leaf.strip_suffix(".json")?),
            })
        }
        [file, guid, again]
            if file.eq_ignore_ascii_case(again)
                && file.to_ascii_lowercase().ends_with(".pdb")
                && guid.len() >= 32
                && guid.chars().all(|c| c.is_ascii_hexdigit()) =>
        {
            Some(V3Extra::Symbol)
        }
        _ => None,
    }
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

fn same_version(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || normalize_version(a).eq_ignore_ascii_case(&normalize_version(b))
}

/// The leaves of a registration index; `None` when a page does not inline
/// its leaves (an upstream's paged index).
pub fn index_leaves(index: &Value) -> Option<Vec<Value>> {
    let mut leaves = Vec::new();
    for page in index["items"].as_array()? {
        leaves.extend(page["items"].as_array()?.iter().cloned());
    }
    Some(leaves)
}

fn leaf_version(leaf: &Value) -> &str {
    leaf.pointer("/catalogEntry/version")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The registration leaf document of an index leaf; `v3` is the feed's
/// V3 base, `reg` the registration segment.
pub fn leaf_doc(v3: &str, reg: &str, id_lower: &str, leaf: &Value) -> Value {
    let entry = &leaf["catalogEntry"];
    let id = entry["id"].as_str().unwrap_or(id_lower);
    let version = leaf_version(leaf);
    let mut doc = json!({
        "@id": format!("{v3}/{reg}/{id_lower}/{version}.json"),
        "@type": ["Package", "http://schema.nuget.org/catalog#Permalink"],
        "catalogEntry": entry["@id"].clone(),
        "listed": entry["listed"].as_bool().unwrap_or(true),
        "packageContent": format!("{v3}/{reg}/Download/{id}/{version}"),
        "registration": format!("{v3}/{reg}/{id_lower}/index.json"),
    });
    if let Some(published) = entry.get("published") {
        doc["published"] = published.clone();
    }
    doc
}

/// The registration page of the index leaves between `lower` and `upper`.
pub fn page_doc(
    v3: &str,
    reg: &str,
    id_lower: &str,
    leaves: Vec<Value>,
    lower: &str,
    upper: &str,
) -> Value {
    use crate::services::curation_service::version_compare;
    let items: Vec<Value> = leaves
        .into_iter()
        .filter(|l| {
            let v = leaf_version(l);
            version_compare(v, lower) >= 0 && version_compare(v, upper) <= 0
        })
        .collect();
    json!({
        "@id": format!("{v3}/{reg}/{id_lower}/page/{lower}/{upper}.json"),
        "@type": "catalog:CatalogPage",
        "count": items.len(),
        "lower": lower,
        "upper": upper,
        "parent": format!("{v3}/{reg}/{id_lower}/index.json"),
        "items": items,
    })
}

fn json_ok(body: String) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}

/// The registration index of `id_lower` as the caller sees it (the native
/// document, merged over a virtual's members).
async fn registration_index(
    headers: &HeaderMap,
    key: &str,
    id_lower: &str,
) -> Result<String, Response> {
    let uri = format!(
        "/artifactory/api/nuget/v3/{key}/registration/{}/index.json",
        urlencoding::encode(id_lower)
    );
    let request = sub_request(headers, &Method::GET, &uri)
        .ok_or_else(|| ArtifactoryError::bad_request("Invalid package id").into_response())?;
    let resp = selfupstream::oneshot(request)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
    if resp.status() != StatusCode::OK {
        return Err(resp);
    }
    Ok(body_text(resp).await)
}

/// Answer a [`V3Extra`]; `Err` hands the request to the native handler.
async fn serve_v3_extra(
    state: &SharedState,
    key: &str,
    extra: V3Extra,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = nuget_repo(state, key).await else {
        return Err(Box::new(request));
    };
    let headers = with_api_key(request.headers());
    let v3 = format!(
        "{}/api/nuget/v3/{key}",
        Bases::of_request(request.headers(), request.uri()).af
    );
    let remote = repo.rclass == "remote";
    match extra {
        V3Extra::Symbol => {
            Ok(ArtifactoryError::not_found("Symbol file was not found").into_response())
        }
        V3Extra::Signatures(_) if !remote => Ok(ArtifactoryError::bad_request(
            "Repository signatures are only available on remote repositories",
        )
        .into_response()),
        V3Extra::Signatures(version) => {
            if authz::hidden(&headers, key).await {
                return Err(Box::new(request));
            }
            Ok(signatures(state, &repo, &version)
                .await
                .unwrap_or_else(|r| r))
        }
        V3Extra::Download { id, version } => {
            let uri = format!(
                "/artifactory/api/nuget/{key}/Download/{}/{}",
                urlencoding::encode(&id),
                urlencoding::encode(&version)
            );
            let Some(sub) = sub_request(&headers, request.method(), &uri) else {
                return Err(Box::new(request));
            };
            Ok(selfupstream::oneshot(sub)
                .await
                .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response()))
        }
        V3Extra::Semver2Index(id) => {
            let id_lower = id.to_lowercase();
            Ok(match registration_index(&headers, key, &id_lower).await {
                Ok(doc) => json_ok(doc.replace(
                    &format!("{v3}/registration/"),
                    &format!("{v3}/registration-semver2/"),
                )),
                Err(resp) => resp,
            })
        }
        V3Extra::Leaf { reg, id, version } => {
            let id_lower = id.to_lowercase();
            let leaves = match registration_index(&headers, key, &id_lower).await {
                Ok(doc) => index_leaves(&serde_json::from_str(&doc).unwrap_or(Value::Null)),
                Err(_) if remote => return Err(Box::new(request)),
                Err(resp) => return Ok(resp),
            };
            let leaves = match leaves {
                Some(l) => l,
                None if remote => return Err(Box::new(request)),
                None => Vec::new(),
            };
            match leaves
                .iter()
                .find(|l| same_version(leaf_version(l), &version))
            {
                Some(leaf) => Ok(json_ok(leaf_doc(&v3, reg, &id_lower, leaf).to_string())),
                None if remote => Err(Box::new(request)),
                None => Ok(ArtifactoryError::not_found(format!(
                    "Package {id} {version} not found"
                ))
                .into_response()),
            }
        }
        V3Extra::Page {
            reg,
            id,
            lower,
            upper,
        } => {
            let id_lower = id.to_lowercase();
            let leaves = match registration_index(&headers, key, &id_lower).await {
                Ok(doc) => index_leaves(&serde_json::from_str(&doc).unwrap_or(Value::Null)),
                Err(_) if remote => return Err(Box::new(request)),
                Err(resp) => return Ok(resp),
            };
            let leaves = match leaves {
                Some(l) => l,
                None if remote => return Err(Box::new(request)),
                None => Vec::new(),
            };
            let doc = page_doc(&v3, reg, &id_lower, leaves, &lower, &upper);
            Ok(json_ok(doc.to_string()))
        }
    }
}

/// The upstream's `RepositorySignatures/<version>` document of a remote.
async fn signatures(
    state: &SharedState,
    repo: &FmtRepo,
    version: &str,
) -> Result<Response, Response> {
    let not_found =
        || ArtifactoryError::not_found("Repository signatures not found").into_response();
    let proxy = state.proxy_service.as_ref().ok_or_else(not_found)?;
    let upstream: Option<String> =
        arsenal_store::query_scalar("SELECT upstream_url FROM repositories WHERE id = $1")
            .bind(repo.id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .flatten();
    let upstream = upstream.ok_or_else(not_found)?;
    let index_url = if upstream.ends_with("index.json") {
        upstream.clone()
    } else {
        format!("{}/index.json", upstream.trim_end_matches('/'))
    };
    let max = proxy_helpers::DEFAULT_METADATA_MAX_BYTES;
    let (index, _) = proxy_helpers::proxy_fetch_capped_with_cache_key(
        proxy,
        repo.id,
        &repo.key,
        &upstream,
        &index_url,
        "v3-index/index.json",
        max,
    )
    .await?;
    let index: Value = serde_json::from_slice(&index).map_err(|_| not_found())?;
    let wanted = format!("RepositorySignatures/{version}");
    let url = index["resources"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["@type"].as_str() == Some(wanted.as_str()))
        .and_then(|r| r["@id"].as_str())
        .ok_or_else(not_found)?
        .to_string();
    let (doc, _) = proxy_helpers::proxy_fetch_capped_with_cache_key(
        proxy,
        repo.id,
        &repo.key,
        &upstream,
        &url,
        &format!("v3-index/repository-signatures/{version}/index.json"),
        max,
    )
    .await?;
    Ok(json_ok(String::from_utf8_lossy(&doc).into_owned()))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_normalize_like_nuget() {
        for (raw, norm) in [
            ("01.2.0", "1.2.0"),
            ("1.0", "1.0.0"),
            ("1", "1.0.0"),
            ("1.2.3.0", "1.2.3"),
            ("1.2.3.4", "1.2.3.4"),
            ("1.02.3-beta.01", "1.2.3-beta.01"),
            ("1.0.0+build.5", "1.0.0"),
            ("not.a.version", "not.a.version"),
            ("1.2.3.4.5", "1.2.3.4.5"),
        ] {
            assert_eq!(normalize_version(raw), norm, "{raw}");
        }
    }

    #[test]
    fn semver2_is_a_dotted_prerelease_or_metadata() {
        assert!(is_semver2("1.1.0-beta.1"));
        assert!(is_semver2("1.0.0+abc"));
        assert!(!is_semver2("1.0.0-beta"));
        assert!(!is_semver2("1.0.0"));
        assert!(wants_semver2(Some("id='A'&semVerLevel=2.0.0")));
        assert!(wants_semver2(Some("semverlevel='2.0.0'")));
        assert!(!wants_semver2(Some("id='A'")));
        assert!(!wants_semver2(None));
    }

    #[test]
    fn package_paths() {
        assert_eq!(
            package_path("", "Ep.Lang", "1.0.0", "nupkg").as_deref(),
            Some("Ep.Lang.1.0.0.nupkg")
        );
        assert_eq!(
            package_path("/team/a/", "Ep.Sub", "1.0.0", "nupkg").as_deref(),
            Some("team/a/Ep.Sub.1.0.0.nupkg")
        );
        assert_eq!(
            package_path("", "Ep.Sub", "1.0.0", "snupkg").as_deref(),
            Some("Ep.Sub.1.0.0.snupkg")
        );
        assert_eq!(package_path("a/../b", "A", "1.0.0", "nupkg"), None);
        assert_eq!(package_path("", "../A", "1.0.0", "nupkg"), None);
        assert_eq!(package_path("", "A", "1/0", "nupkg"), None);
        assert_eq!(package_path("", "", "1.0", "nupkg"), None);
    }

    #[test]
    fn v2_operations() {
        assert_eq!(parse_v2(&Method::PUT, ""), Some(V2Op::Push { sub: "" }));
        assert_eq!(parse_v2(&Method::PUT, "/"), Some(V2Op::Push { sub: "" }));
        assert_eq!(
            parse_v2(&Method::PUT, "team/a"),
            Some(V2Op::Push { sub: "team/a" })
        );
        assert_eq!(
            parse_v2(&Method::PUT, "api/v2/package/"),
            Some(V2Op::Push { sub: "" })
        );
        assert_eq!(
            parse_v2(&Method::DELETE, "Ep.Lang/1.0.0"),
            Some(V2Op::Delete {
                id: "Ep.Lang",
                version: "1.0.0"
            })
        );
        assert_eq!(
            parse_v2(&Method::DELETE, "api/v2/package/Ep.Lang/1.0.0"),
            Some(V2Op::Delete {
                id: "Ep.Lang",
                version: "1.0.0"
            })
        );
        assert_eq!(parse_v2(&Method::DELETE, "Ep.Lang"), None);
        assert_eq!(parse_v2(&Method::DELETE, "a/b/c"), None);
        assert_eq!(
            parse_v2(&Method::GET, "FindPackagesById()"),
            Some(V2Op::Feed)
        );
        assert_eq!(
            parse_v2(&Method::GET, "Packages(Id='A',Version='1')"),
            Some(V2Op::Feed)
        );
        assert_eq!(parse_v2(&Method::GET, "Search()"), Some(V2Op::Feed));
        assert_eq!(parse_v2(&Method::GET, "Download/A/1.0"), None);
        assert_eq!(parse_v2(&Method::POST, ""), None);
    }

    #[test]
    fn v3_operations() {
        assert_eq!(parse_v3(&Method::PUT, ""), Some(V3Op::Push));
        assert_eq!(parse_v3(&Method::PUT, "/"), Some(V3Op::Push));
        assert_eq!(parse_v3(&Method::PUT, "symbols/"), Some(V3Op::Symbols));
        assert_eq!(
            parse_v3(&Method::GET, "index.json"),
            Some(V3Op::ServiceIndex)
        );
        assert_eq!(parse_v3(&Method::GET, "query"), None);
        assert_eq!(parse_v3(&Method::PUT, "other"), None);
    }

    #[test]
    fn the_service_index_has_no_flat_container() {
        let v = service_index("http://h/artifactory", "n");
        assert_eq!(v["version"], "3.0.0");
        let ids = |ty: &str| -> Vec<String> {
            v["resources"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["@type"] == ty)
                .map(|r| r["@id"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            ids("SearchQueryService"),
            ["http://h/artifactory/api/nuget/v3/n/query"]
        );
        assert_eq!(
            ids("RegistrationsBaseUrl"),
            ["http://h/artifactory/api/nuget/v3/n/registration/"]
        );
        assert_eq!(
            ids("PackagePublish/2.0.0"),
            ["http://h/artifactory/api/nuget/n"]
        );
        assert_eq!(
            ids("SymbolPackagePublish/4.9.0"),
            ["http://h/artifactory/api/nuget/v3/n/symbols"]
        );
        assert!(!v.to_string().contains("PackageBaseAddress"));
    }

    #[test]
    fn semver2_entries_are_hidden() {
        let feed = "<feed>\n  <title>P</title>\n  <entry>\n    <d:Version>1.0.0</d:Version>\n  </entry>\n  <entry>\n    <d:Version>1.1.0-beta.1</d:Version>\n  </entry>\n  <entry xml:base=\"x\"><d:Version>2.0.0+m</d:Version></entry>\n</feed>";
        let out = hide_semver2(feed);
        assert!(out.contains("<d:Version>1.0.0<"));
        assert!(!out.contains("beta.1"));
        assert!(!out.contains("2.0.0+m"));
        assert!(out.starts_with("<feed>\n  <title>P</title>\n  <entry>"));
        assert!(out.ends_with("</feed>"));
        // `<entryX>` is not an entry; an unterminated entry is kept.
        assert_eq!(hide_semver2("<entryX/>"), "<entryX/>");
        assert_eq!(
            hide_semver2("<entry><d:Version>1.0.0-a.1</d:Version>"),
            "<entry><d:Version>1.0.0-a.1</d:Version>"
        );
    }

    #[test]
    fn smart_download_coordinates() {
        assert_eq!(
            download_coordinates(&Method::GET, "Download/Ep.Smart/1.0.0"),
            Some(("Ep.Smart", "1.0.0"))
        );
        assert_eq!(
            download_coordinates(&Method::HEAD, "/Download/A/2.0/"),
            Some(("A", "2.0"))
        );
        assert_eq!(download_coordinates(&Method::PUT, "Download/A/2.0"), None);
        assert_eq!(download_coordinates(&Method::GET, "Download/A"), None);
        assert_eq!(download_coordinates(&Method::GET, "Packages()"), None);
        assert_eq!(
            remote_cache_path("Ep.Smart", "1.0.0"),
            "Ep.Smart.1.0.0.nupkg"
        );
    }

    #[test]
    fn remote_upstreams() {
        let url = "https://www.nuget.org/";
        assert_eq!(
            native_upstream(
                url,
                &json!({"feedContextPath": "api/v2", "v3FeedUrl": "https://api.nuget.org/v3/index.json"})
            )
            .as_deref(),
            Some("https://api.nuget.org/v3/index.json")
        );
        assert_eq!(
            native_upstream(
                url,
                &json!({"feedContextPath": "/api/v2/", "v3FeedUrl": ""})
            )
            .as_deref(),
            Some("https://www.nuget.org/api/v2")
        );
        assert_eq!(native_upstream(url, &json!({"feedContextPath": ""})), None);
        assert_eq!(native_upstream(url, &json!({})), None);
    }

    #[test]
    fn api_keys_become_credentials() {
        let mut h = HeaderMap::new();
        assert!(api_key_authorization(&h).is_none());
        h.insert("x-nuget-apikey", HeaderValue::from_static("u:p"));
        assert_eq!(api_key_authorization(&h).unwrap(), "Basic dTpw");
        h.insert("x-nuget-apikey", HeaderValue::from_static("tok"));
        assert_eq!(api_key_authorization(&h).unwrap(), "Bearer tok");
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic x"));
        assert!(api_key_authorization(&h).is_none());
    }
}
