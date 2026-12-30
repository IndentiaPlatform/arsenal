//! LuaRocks (plan L12): the rocks server and upload API at
//! `$AF/api/luarocks/<key>/...`. The fork has no native LuaRocks handler,
//! so the whole segment is answered here.
//!
//! Files are ordinary repository items stored in a folder per module, as
//! the original does: `<name>/<name>-<ver>.rockspec`,
//! `<name>/<name>-<ver>.src.rock` and `<name>/<name>-<ver>.<arch>.rock`.
//! A deploy or delete of one of them rewrites the generated
//! `.luarocks/manifest` ([`LuarocksHooks`]).
//!
//! The API (as the `luarocks upload` command drives it):
//! - `api/tool_version` → `{"version": ...}`;
//! - `api/1/<apikey>/check_rockspec?package=&version=` → `{}` for an
//!   unknown version, else `{module, version}`;
//! - `api/1/<apikey>/upload` (multipart `rockspec_file`) → `{is_new, module,
//!   version, module_url}`;
//! - `api/1/<apikey>/upload_rock/<version_id>` (multipart `rock_file`) →
//!   `{rock: {arch, ...}, module_url}`.
//!
//! The API key segment is not a credential: uploads are content deploys with
//! the caller's own credentials. Version ids come from
//! `compat_fmt_luarocks_uploads`. An upload through a virtual lands in its
//! `defaultDeploymentRepo`.
//!
//! Reads: `manifest`, `manifest-5.x` (built from the stored rows, for a
//! virtual from its readable local members) and `<file>` (the stored item
//! `<name>/<file>` through the content path). A remote proxies the same
//! paths unchanged.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::formats::selfupstream;
use crate::models::repository::RepositoryType;

use super::{content_uri, deploy_bytes, readable, stored, upload_part};

/// The upload API version `tool_version` reports.
const TOOL_VERSION: &str = "1.0.0";

/// The largest rockspec or rock an upload accepts.
const MAX_UPLOAD: usize = 512 << 20;

/// The generated manifest.
pub const MANIFEST: &str = ".luarocks/manifest";

/// The `arch` of a rockspec in the manifest.
const ROCKSPEC: &str = "rockspec";

/// A LuaRocks request this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    ToolVersion,
    CheckRockspec,
    Upload,
    UploadRock(i64),
    /// `manifest` or `manifest-5.x`.
    Manifest,
    /// A rockspec or rock by file name.
    File(String),
    /// `PUT <file>`: deploy a rockspec or rock by file name.
    Deploy(String),
    /// `GET api/1/<key>/status`: the client's login check of an API key.
    Status(String),
}

/// The answer to an `api/1/<key>/status` with a key that is no access token.
pub const INVALID_KEY: &str = "Invalid key (use the --api-key flag to change)";

/// The operation of `<method> <rest>`; `None` answers 404.
pub fn parse(method: &Method, rest: &str) -> Option<Op> {
    let rest = rest.trim_matches('/');
    let read = matches!(*method, Method::GET | Method::HEAD);
    if let Some(api) = rest.strip_prefix("api/") {
        if api == "tool_version" {
            return read.then_some(Op::ToolVersion);
        }
        let parts: Vec<&str> = api.split('/').collect();
        return match parts.as_slice() {
            ["1", _, "check_rockspec"] if read => Some(Op::CheckRockspec),
            ["1", key, "status"] if read && !key.is_empty() => Some(Op::Status(key.to_string())),
            ["1", _, "upload"] if *method == Method::POST => Some(Op::Upload),
            ["1", _, "upload_rock", id] if *method == Method::POST => {
                id.parse().ok().map(Op::UploadRock)
            }
            _ => None,
        };
    }
    if *method == Method::PUT && !rest.contains('/') {
        return file_entry(rest).map(|_| Op::Deploy(rest.to_string()));
    }
    if !read || rest.contains('/') {
        return None;
    }
    if is_manifest(rest) {
        return Some(Op::Manifest);
    }
    file_entry(rest).map(|_| Op::File(rest.to_string()))
}

/// `manifest` and `manifest-<lua version>` (the zipped forms are not
/// offered: the client falls back to the plain ones).
pub fn is_manifest(name: &str) -> bool {
    name == "manifest"
        || name.strip_prefix("manifest-").is_some_and(|v| {
            !v.is_empty() && v.split('.').all(|p| p.chars().all(|c| c.is_ascii_digit()))
        })
}

/// A LuaRocks module name: lowercase letters, digits, `-`, `_` and `.`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

/// A rock version `<version>-<revision>`: no `-` in the version, a numeric
/// revision.
pub fn valid_version(version: &str) -> bool {
    let Some((v, rev)) = version.rsplit_once('-') else {
        return false;
    };
    !v.is_empty()
        && !rev.is_empty()
        && rev.chars().all(|c| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '~'))
}

/// One file of the manifest: module, version and arch (`rockspec` for a
/// rockspec).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    pub name: String,
    pub version: String,
    pub arch: String,
}

/// `<name>-<ver>-<rev>.rockspec` or `<name>-<ver>-<rev>.<arch>.rock`.
pub fn file_entry(file: &str) -> Option<Entry> {
    let (stem, arch) = if let Some(stem) = file.strip_suffix(".rockspec") {
        (stem, ROCKSPEC)
    } else {
        let (stem, arch) = file.strip_suffix(".rock")?.rsplit_once('.')?;
        let arch_ok = !arch.is_empty()
            && arch != ROCKSPEC
            && arch
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        if !arch_ok {
            return None;
        }
        (stem, arch)
    };
    let (rest, rev) = stem.rsplit_once('-')?;
    let (name, ver) = rest.rsplit_once('-')?;
    let version = format!("{ver}-{rev}");
    (valid_name(name) && valid_version(&version)).then(|| Entry {
        name: name.to_string(),
        version,
        arch: arch.to_string(),
    })
}

/// The file name of an entry.
pub fn file_name(e: &Entry) -> String {
    if e.arch == ROCKSPEC {
        format!("{}-{}.rockspec", e.name, e.version)
    } else {
        format!("{}-{}.{}.rock", e.name, e.version, e.arch)
    }
}

/// Where an entry is stored: `<name>/<file>`.
pub fn stored_path(e: &Entry) -> String {
    format!("{}/{}", e.name, file_name(e))
}

/// The entry of a stored path, `None` outside the `<name>/<file>` layout.
pub fn path_entry(path: &str) -> Option<Entry> {
    let (folder, file) = path.trim_start_matches('/').split_once('/')?;
    file_entry(file).filter(|e| e.name == folder)
}

/// `package` and `version` of a rockspec: the top-level string
/// assignments.
pub fn rockspec_identity(text: &str) -> Option<(String, String)> {
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let line = line.trim_start();
            let rest = line.strip_prefix(key)?.trim_start().strip_prefix('=')?;
            let rest = rest.trim();
            let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            let inner = &rest[1..];
            inner.find(quote).map(|end| inner[..end].to_string())
        })
    };
    Some((field("package")?, field("version")?))
}

/// Quote a string as a Lua literal.
fn lua_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The manifest in the layout `luarocks-admin make_manifest` writes: every
/// module, its versions and the arches of each version.
pub fn manifest_doc(entries: &[Entry]) -> String {
    let mut tree: BTreeMap<&str, BTreeMap<&str, BTreeSet<&str>>> = BTreeMap::new();
    for e in entries {
        tree.entry(&e.name)
            .or_default()
            .entry(&e.version)
            .or_default()
            .insert(&e.arch);
    }
    let mut out = String::from("commands = {}\nmodules = {}\nrepository = {\n");
    for (name, versions) in &tree {
        out.push_str(&format!("   [{}] = {{\n", lua_str(name)));
        for (version, arches) in versions {
            out.push_str(&format!("      [{}] = {{\n", lua_str(version)));
            for arch in arches {
                out.push_str(&format!(
                    "         {{\n            arch = {}\n         }},\n",
                    lua_str(arch)
                ));
            }
            out.push_str("      },\n");
        }
        out.push_str("   },\n");
    }
    out.push_str("}\n");
    out
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

fn json_ok(v: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        v.to_string(),
    )
        .into_response()
}

fn internal(e: String) -> Response {
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response()
}

// ------------------------------------------------------------------ serve ----

/// Answer a LuaRocks request.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "luarocks")
    else {
        return Err(Box::new(request));
    };
    if let Some(dist) = rest.trim_matches('/').strip_prefix("source-dists/") {
        if !matches!(*request.method(), Method::GET | Method::HEAD) {
            return Ok(ArtifactoryError::not_found("Not Found").into_response());
        }
        return Ok(source_dist(state, &repo, dist, request).await);
    }
    let Some(op) = parse(request.method(), rest) else {
        return Ok(ArtifactoryError::not_found("Not Found").into_response());
    };
    if repo.rclass == "remote" {
        // The upstream is a rocks server: same paths, proxied as items.
        return Ok(match op {
            Op::Manifest | Op::File(_) => {
                stored(request, &content_uri(key, rest.trim_matches('/'))).await
            }
            Op::ToolVersion => json_ok(json!({ "version": TOOL_VERSION })),
            Op::Status(api_key) => status(&api_key).await,
            _ => ArtifactoryError::bad_request("Uploads are not supported by remote repositories")
                .into_response(),
        });
    }
    let query = request.uri().query().unwrap_or("").to_string();
    Ok(match op {
        Op::ToolVersion => json_ok(json!({ "version": TOOL_VERSION })),
        Op::Manifest => manifest(state, request.headers(), &repo).await,
        Op::File(file) => match file_entry(&file) {
            Some(e) => stored(request, &content_uri(key, &stored_path(&e))).await,
            None => ArtifactoryError::not_found("Not Found").into_response(),
        },
        Op::CheckRockspec => check_rockspec(state, request.headers(), &repo, &query).await,
        Op::Upload => upload(state, &repo, request).await,
        Op::UploadRock(id) => upload_rock(state, &repo, id, request).await,
        Op::Status(api_key) => status(&api_key).await,
        Op::Deploy(file) => match (file_entry(&file), deploy_target(state, &repo).await) {
            (Some(e), Ok(target)) => {
                stored(request, &content_uri(&target.key, &stored_path(&e))).await
            }
            (None, _) => ArtifactoryError::not_found("Not Found").into_response(),
            (_, Err(resp)) => resp,
        },
    })
}

/// A `source-dists/<module>/<host>/<owner>/<project>/<tag>.tar.gz` path:
/// the git host's tag archive the rockspec's `source.url` names.
#[derive(Debug, PartialEq, Eq)]
pub struct SourceDist {
    pub owner: String,
    pub project: String,
    pub tag: String,
}

/// The git hosts a remote fetches source archives from (lowercase only).
const SOURCE_HOSTS: &[&str] = &["github"];

/// Parse the path below `source-dists/`: `Err(400)` for an unknown host,
/// `Err(404)` for a malformed path.
pub fn source_dist_path(path: &str) -> Result<SourceDist, StatusCode> {
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    let [module, host, owner, project, file] = segs.as_slice() else {
        return Err(StatusCode::NOT_FOUND);
    };
    let ok = |s: &str| !s.is_empty() && s != "." && s != ".." && !s.contains(['\\', '?', '#']);
    if ![module, owner, project].iter().all(|s| ok(s)) {
        return Err(StatusCode::NOT_FOUND);
    }
    if !SOURCE_HOSTS.contains(host) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let tag = file
        .strip_suffix(".tar.gz")
        .filter(|t| ok(t))
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(SourceDist {
        owner: owner.to_string(),
        project: project.to_string(),
        tag: tag.to_string(),
    })
}

/// The upstream URL of a source archive.
pub fn source_dist_url(d: &SourceDist) -> String {
    format!(
        "https://github.com/{}/{}/archive/{}.tar.gz",
        urlencoding::encode(&d.owner),
        urlencoding::encode(&d.project),
        urlencoding::encode(&d.tag)
    )
}

/// `GET source-dists/...`: a remote serves the git host's tag archive and
/// caches it at the path below `source-dists/`; other classes answer 501.
async fn source_dist(
    state: &SharedState,
    repo: &FmtRepo,
    path: &str,
    request: Request,
) -> Response {
    if let Err(refused) = readable(request.headers(), &repo.key).await {
        return refused;
    }
    if repo.rclass != "remote" {
        return (
            StatusCode::NOT_IMPLEMENTED,
            [(header::CONTENT_TYPE, "application/json")],
            json!({"errors": [{"status": 501, "message": "Not supported for this repository type"}]})
                .to_string(),
        )
            .into_response();
    }
    let dist = match source_dist_path(path) {
        Ok(d) => d,
        Err(StatusCode::BAD_REQUEST) => {
            return ArtifactoryError::bad_request("Unsupported source host").into_response()
        }
        Err(_) => return ArtifactoryError::not_found("Not Found").into_response(),
    };
    let Some(proxy) = state.proxy_service.as_deref() else {
        return ArtifactoryError::not_found("Not Found").into_response();
    };
    let is_head = request.method() == Method::HEAD;
    drop(request);
    let cache = path.trim_matches('/').to_string();
    let name = cache.rsplit('/').next().unwrap_or(&cache).to_string();
    let fetched = proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.id,
        &repo.key,
        "https://github.com",
        &source_dist_url(&dist),
        &cache,
        crate::models::repository::RepositoryFormat::Generic,
        is_head,
    )
    .await
    .and_then(|r| proxy_helpers::stream_fetch_result(r, "application/x-gzip", Some(&name)));
    match fetched {
        Ok(resp) => resp,
        Err(resp) if resp.status().is_client_error() => {
            ArtifactoryError::not_found(format!("Could not find {cache}")).into_response()
        }
        Err(resp) => crate::compat::content::translate(&Method::GET, resp).await,
    }
}

/// `api/1/<key>/status`: `<key>` is the value of an access token. Only the
/// key itself is checked (never the request's own credentials), as a bearer
/// token through the served application.
async fn status(api_key: &str) -> Response {
    let invalid = || {
        (
            StatusCode::UNAUTHORIZED,
            [(header::CONTENT_TYPE, "application/json")],
            json!({ "errors": [INVALID_KEY] }).to_string(),
        )
            .into_response()
    };
    let Ok(token) = urlencoding::decode(api_key) else {
        return invalid();
    };
    let Ok(bearer) = header::HeaderValue::from_str(&format!("Bearer {token}")) else {
        return invalid();
    };
    let Ok(mut me) = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/auth/me")
        .body(axum::body::Body::empty())
    else {
        return invalid();
    };
    me.headers_mut().insert(header::AUTHORIZATION, bearer);
    let Some(resp) = selfupstream::oneshot(me).await else {
        return invalid();
    };
    if !resp.status().is_success() {
        return invalid();
    }
    let user: Value = serde_json::from_str(&super::body_text(resp).await).unwrap_or_default();
    match user.get("username").and_then(Value::as_str) {
        Some(name) => json_ok(status_doc(name)),
        None => invalid(),
    }
}

/// The `status` document of a valid key.
pub fn status_doc(user: &str) -> Value {
    json!({ "user_id": user, "created_at": "1970-01-01 00:00:00" })
}

/// The manifest of a local, or merged over a virtual's readable local
/// members.
async fn manifest(state: &SharedState, headers: &HeaderMap, repo: &FmtRepo) -> Response {
    if let Err(resp) = readable(headers, &repo.key).await {
        return resp;
    }
    let mut entries = Vec::new();
    if hosted(&repo.rclass) {
        match entries_of(state, repo.id).await {
            Ok(e) => entries = e,
            Err(e) => return internal(e),
        }
    } else {
        let members = match proxy_helpers::fetch_virtual_members(&state.db, repo.id).await {
            Ok(m) => m,
            Err(resp) => return resp,
        };
        for member in members {
            if member.repo_type == RepositoryType::Remote
                || readable(headers, &member.key).await.is_err()
            {
                continue;
            }
            match entries_of(state, member.id).await {
                Ok(e) => entries.extend(e),
                Err(e) => return internal(e),
            }
        }
    }
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/x-lua")],
        manifest_doc(&entries),
    )
        .into_response()
}

/// The rockspecs and rocks stored at the layout of one repository.
async fn entries_of(state: &SharedState, repo_id: Uuid) -> Result<Vec<Entry>, String> {
    let paths: Vec<String> = arsenal_store::query_scalar(
        "SELECT path FROM artifacts \
         WHERE repository_id = $1 AND is_deleted = false \
           AND (path LIKE '%.rockspec' OR path LIKE '%.rock')",
    )
    .bind(repo_id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(paths.iter().filter_map(|p| path_entry(p)).collect())
}

/// The local an upload lands in: the repository itself, or a virtual's
/// `defaultDeploymentRepo`.
async fn deploy_target(state: &SharedState, repo: &FmtRepo) -> Result<FmtRepo, Response> {
    if hosted(&repo.rclass) {
        return Ok(repo.clone());
    }
    let refuse = || {
        ArtifactoryError::bad_request("No default deployment repository is configured")
            .into_response()
    };
    let key = repo
        .config
        .get("defaultDeploymentRepo")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(refuse)?;
    hooks::repo(state, key)
        .await
        .filter(|r| hosted(&r.rclass))
        .ok_or_else(refuse)
}

/// Whether a file is stored (live) at `path` of `repo_id`.
async fn is_stored(state: &SharedState, repo_id: Uuid, path: &str) -> Result<bool, String> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false)",
    )
    .bind(repo_id)
    .bind(path)
    .fetch_one(&state.db)
    .await
    .map_err(|e| e.to_string())
}

/// The upload id of `name`/`version` in `repo_id`, created on first use,
/// with the module id (the smallest id of the module's versions).
async fn version_id(
    state: &SharedState,
    repo_id: Uuid,
    name: &str,
    version: &str,
) -> Result<(i64, i64), String> {
    let id: i64 = arsenal_store::query_scalar(
        "INSERT INTO compat_fmt_luarocks_uploads (repository_id, name, version) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (repository_id, name, version) DO UPDATE SET name = EXCLUDED.name \
         RETURNING id",
    )
    .bind(repo_id)
    .bind(name)
    .bind(version)
    .fetch_one(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let module_id: i64 = arsenal_store::query_scalar(
        "SELECT min(id) FROM compat_fmt_luarocks_uploads \
         WHERE repository_id = $1 AND name = $2",
    )
    .bind(repo_id)
    .bind(name)
    .fetch_one(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok((id, module_id))
}

/// The `module` and `version` objects of the API.
pub fn module_json(
    key: &str,
    name: &str,
    version: &str,
    module_id: i64,
    id: i64,
) -> (Value, Value) {
    (
        json!({
            "id": module_id,
            "name": name,
            "current_version_id": id,
        }),
        json!({
            "id": id,
            "module_id": module_id,
            "version_name": version,
            "rockspec_url": format!("{name}-{version}.rockspec"),
            "repository": key,
        }),
    )
}

fn query_param(query: &str, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

/// `check_rockspec`: `{}` for an unknown version, else its ids.
async fn check_rockspec(
    state: &SharedState,
    headers: &HeaderMap,
    repo: &FmtRepo,
    query: &str,
) -> Response {
    let target = match deploy_target(state, repo).await {
        Ok(t) => t,
        Err(resp) => return resp,
    };
    if let Err(resp) = readable(headers, &target.key).await {
        return resp;
    }
    let (Some(name), Some(version)) =
        (query_param(query, "package"), query_param(query, "version"))
    else {
        return json_ok(json!({}));
    };
    let entry = Entry {
        name,
        version,
        arch: ROCKSPEC.into(),
    };
    if !valid_name(&entry.name) || !valid_version(&entry.version) {
        return json_ok(json!({}));
    }
    match is_stored(state, target.id, &stored_path(&entry)).await {
        Ok(false) => json_ok(json!({})),
        Ok(true) => match version_id(state, target.id, &entry.name, &entry.version).await {
            Ok((id, module_id)) => {
                let (module, version) =
                    module_json(&target.key, &entry.name, &entry.version, module_id, id);
                json_ok(json!({ "module": module, "version": version }))
            }
            Err(e) => internal(e),
        },
        Err(e) => internal(e),
    }
}

/// `upload`: store the rockspec at `<name>/<name>-<ver>.rockspec`.
async fn upload(state: &SharedState, repo: &FmtRepo, request: Request) -> Response {
    let target = match deploy_target(state, repo).await {
        Ok(t) => t,
        Err(resp) => return resp,
    };
    let headers = request.headers().clone();
    let bytes = match upload_part(request, Some("rockspec_file"), MAX_UPLOAD).await {
        Ok((_, b)) => b,
        Err(resp) => return resp,
    };
    let Some((name, version)) = rockspec_identity(&String::from_utf8_lossy(&bytes)) else {
        return ArtifactoryError::bad_request("The rockspec has no package or version")
            .into_response();
    };
    if !valid_name(&name) || !valid_version(&version) {
        return ArtifactoryError::bad_request("Invalid rockspec package name or version")
            .into_response();
    }
    let entry = Entry {
        name,
        version,
        arch: ROCKSPEC.into(),
    };
    let path = stored_path(&entry);
    let existed = match is_stored(state, target.id, &path).await {
        Ok(b) => b,
        Err(e) => return internal(e),
    };
    if let Err(resp) = deploy_bytes(&headers, &target.key, &path, bytes).await {
        return resp;
    }
    match version_id(state, target.id, &entry.name, &entry.version).await {
        Ok((id, module_id)) => {
            let (module, version) =
                module_json(&target.key, &entry.name, &entry.version, module_id, id);
            json_ok(json!({
                "is_new": !existed,
                "module": module,
                "version": version,
                "module_url": format!("{}/", entry.name),
                "manifests": ["root"],
            }))
        }
        Err(e) => internal(e),
    }
}

/// `upload_rock/<id>`: store the rock of that version at
/// `<name>/<file>`; the arch comes from the file name.
async fn upload_rock(state: &SharedState, repo: &FmtRepo, id: i64, request: Request) -> Response {
    let target = match deploy_target(state, repo).await {
        Ok(t) => t,
        Err(resp) => return resp,
    };
    let row: Result<Option<(String, String)>, _> = arsenal_store::query_as(
        "SELECT name, version FROM compat_fmt_luarocks_uploads \
         WHERE id = $1 AND repository_id = $2",
    )
    .bind(id)
    .bind(target.id)
    .fetch_optional(&state.db)
    .await;
    let (name, version) = match row {
        Ok(Some(r)) => r,
        Ok(None) => return ArtifactoryError::not_found("Unknown version id").into_response(),
        Err(e) => return internal(e.to_string()),
    };
    let headers = request.headers().clone();
    let (file, bytes) = match upload_part(request, Some("rock_file"), MAX_UPLOAD).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let entry = match rock_entry(file.as_deref(), &name, &version) {
        Ok(e) => e,
        Err(msg) => return ArtifactoryError::bad_request(msg).into_response(),
    };
    let path = stored_path(&entry);
    if let Err(resp) = deploy_bytes(&headers, &target.key, &path, bytes).await {
        return resp;
    }
    json_ok(json!({
        "rock": {
            "version_id": id,
            "arch": entry.arch,
            "rock_fname": file_name(&entry),
        },
        "module_url": format!("{name}/"),
    }))
}

/// The entry of an uploaded rock: its file name must be a rock of
/// `name`/`version`.
pub fn rock_entry(file: Option<&str>, name: &str, version: &str) -> Result<Entry, &'static str> {
    let file = file
        .map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f))
        .ok_or("The rock file has no file name")?;
    let entry = file_entry(file)
        .filter(|e| e.arch != ROCKSPEC)
        .ok_or("Invalid rock file name")?;
    if entry.name != name || entry.version != version {
        return Err("The rock does not belong to this version");
    }
    Ok(entry)
}

// ------------------------------------------------------------------ hooks ----

/// Rewrite `.luarocks/manifest` of a hosted repository.
async fn write_manifest(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let entries = entries_of(state, repo.id).await?;
    store::write(
        state,
        &repo.key,
        MANIFEST,
        Bytes::from(manifest_doc(&entries)),
        "text/x-lua",
    )
    .await
}

/// Whether storing or deleting `path` can change the manifest.
pub fn touches_manifest(path: &str) -> bool {
    let path = path.trim_matches('/');
    !path.starts_with(".luarocks") && (!path.contains('.') || path_entry(path).is_some())
}

/// Hooks of `luarocks` repositories.
pub struct LuarocksHooks;

#[async_trait]
impl FormatHooks for LuarocksHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if !hosted(&repo.rclass) || path_entry(path).is_none() {
            return;
        }
        if let Err(e) = write_manifest(state, repo).await {
            tracing::warn!(error = %e, key = %repo.key, path, "LuaRocks manifest not rewritten");
        }
    }

    async fn after_delete(&self, state: &SharedState, repo: &FmtRepo, path: &str) {
        if !hosted(&repo.rclass) || !touches_manifest(path) {
            return;
        }
        if let Err(e) = write_manifest(state, repo).await {
            tracing::warn!(error = %e, key = %repo.key, path, "LuaRocks manifest not rewritten");
        }
    }

    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        if !hosted(&repo.rclass) {
            return Ok(());
        }
        write_manifest(state, repo).await
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, version: &str, arch: &str) -> Entry {
        Entry {
            name: name.into(),
            version: version.into(),
            arch: arch.into(),
        }
    }

    #[test]
    fn operations() {
        assert_eq!(
            parse(&Method::GET, "api/tool_version"),
            Some(Op::ToolVersion)
        );
        assert_eq!(parse(&Method::POST, "api/tool_version"), None);
        assert_eq!(
            parse(&Method::GET, "api/1/KEY/check_rockspec"),
            Some(Op::CheckRockspec)
        );
        assert_eq!(parse(&Method::POST, "api/1/KEY/upload"), Some(Op::Upload));
        assert_eq!(
            parse(&Method::GET, "api/1/KEY/status"),
            Some(Op::Status("KEY".into()))
        );
        assert_eq!(parse(&Method::POST, "api/1/KEY/status"), None);
        assert_eq!(
            parse(&Method::PUT, "a-1.0-1.rockspec"),
            Some(Op::Deploy("a-1.0-1.rockspec".into()))
        );
        assert_eq!(parse(&Method::PUT, "manifest"), None);
        assert_eq!(parse(&Method::PUT, "x/a-1.0-1.rockspec"), None);
        assert_eq!(status_doc("u")["created_at"], "1970-01-01 00:00:00");
        assert_eq!(status_doc("u")["user_id"], "u");
        assert_eq!(parse(&Method::GET, "api/1/KEY/upload"), None);
        assert_eq!(
            parse(&Method::POST, "api/1/KEY/upload_rock/42"),
            Some(Op::UploadRock(42))
        );
        assert_eq!(parse(&Method::POST, "api/1/KEY/upload_rock/x"), None);
        assert_eq!(parse(&Method::GET, "api/2/KEY/upload"), None);
        assert_eq!(parse(&Method::GET, "manifest"), Some(Op::Manifest));
        assert_eq!(parse(&Method::HEAD, "manifest-5.1"), Some(Op::Manifest));
        assert_eq!(parse(&Method::GET, "manifest-5.4.zip"), None);
        assert_eq!(parse(&Method::PUT, "manifest"), None);
        assert_eq!(
            parse(&Method::GET, "a-1.0-1.rockspec"),
            Some(Op::File("a-1.0-1.rockspec".into()))
        );
        assert_eq!(parse(&Method::GET, "a/a-1.0-1.rockspec"), None);
        assert_eq!(parse(&Method::GET, "readme.txt"), None);
    }

    #[test]
    fn manifest_names() {
        assert!(is_manifest("manifest"));
        assert!(is_manifest("manifest-5.1"));
        assert!(is_manifest("manifest-5.4"));
        assert!(!is_manifest("manifest-"));
        assert!(!is_manifest("manifest-5.x"));
        assert!(!is_manifest("manifests"));
    }

    #[test]
    fn names_and_versions() {
        assert!(valid_name("lua-cjson"));
        assert!(valid_name("lpeg_2.x"));
        assert!(!valid_name("Lpeg"));
        assert!(!valid_name(""));
        assert!(!valid_name(".x"));
        assert!(valid_version("1.0-1"));
        assert!(valid_version("scm-1"));
        assert!(valid_version("2.1.0-12"));
        assert!(!valid_version("1.0"));
        assert!(!valid_version("1.0-x"));
        assert!(!valid_version("-1"));
        assert!(!valid_version("1.0-"));
    }

    #[test]
    fn file_names_round_trip() {
        assert_eq!(
            file_entry("lua-cjson-2.1.0-1.rockspec"),
            Some(e("lua-cjson", "2.1.0-1", "rockspec"))
        );
        assert_eq!(
            file_entry("lua-cjson-2.1.0-1.src.rock"),
            Some(e("lua-cjson", "2.1.0-1", "src"))
        );
        assert_eq!(
            file_entry("x-1.0-1.macosx-aarch64.rock"),
            Some(e("x", "1.0-1", "macosx-aarch64"))
        );
        assert_eq!(
            file_entry("x-1.0-1.linux-x86_64.rock"),
            Some(e("x", "1.0-1", "linux-x86_64"))
        );
        assert_eq!(file_entry("x-1.0-1.rockspec.rock"), None);
        assert_eq!(file_entry("x-1.0.rockspec"), None);
        assert_eq!(file_entry("x-1.0-1.tar.gz"), None);
        assert_eq!(file_entry("x-1.0-1.rock"), None);
        for f in ["a-1.0-1.rockspec", "a-b-1.0-1.all.rock"] {
            assert_eq!(file_name(&file_entry(f).unwrap()), f);
        }
        let entry = e("x", "1.0-1", "src");
        assert_eq!(stored_path(&entry), "x/x-1.0-1.src.rock");
        assert_eq!(path_entry("x/x-1.0-1.src.rock"), Some(entry));
        assert_eq!(path_entry("/x/x-1.0-1.rockspec").unwrap().arch, "rockspec");
        assert_eq!(path_entry("y/x-1.0-1.src.rock"), None);
        assert_eq!(path_entry("x-1.0-1.src.rock"), None);
        assert_eq!(path_entry("x/sub/x-1.0-1.src.rock"), None);
    }

    #[test]
    fn rockspec_identity_reads_top_level_strings() {
        let spec = "package = \"foo\"\nversion = '1.0-1'\nsource = { url = \"x\" }\n";
        assert_eq!(
            rockspec_identity(spec),
            Some(("foo".into(), "1.0-1".into()))
        );
        assert_eq!(
            rockspec_identity("  package=\"a\"\n  version  =  \"2-1\""),
            Some(("a".into(), "2-1".into()))
        );
        assert_eq!(rockspec_identity("package = \"a\"\n"), None);
        assert_eq!(rockspec_identity("package = a\nversion = \"1-1\""), None);
    }

    #[test]
    fn manifest_lists_modules_versions_and_arches() {
        let doc = manifest_doc(&[
            e("b", "1.0-1", "rockspec"),
            e("a", "2.0-1", "src"),
            e("a", "2.0-1", "rockspec"),
            e("a", "1.0-1", "rockspec"),
            e("a", "2.0-1", "src"),
        ]);
        assert_eq!(
            doc,
            "commands = {}\nmodules = {}\nrepository = {\n   \
             [\"a\"] = {\n      [\"1.0-1\"] = {\n         {\n            arch = \"rockspec\"\n         },\n      },\n      \
             [\"2.0-1\"] = {\n         {\n            arch = \"rockspec\"\n         },\n         {\n            arch = \"src\"\n         },\n      },\n   },\n   \
             [\"b\"] = {\n      [\"1.0-1\"] = {\n         {\n            arch = \"rockspec\"\n         },\n      },\n   },\n}\n"
        );
        assert_eq!(
            manifest_doc(&[]),
            "commands = {}\nmodules = {}\nrepository = {\n}\n"
        );
        assert_eq!(lua_str("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
    }

    #[test]
    fn rocks_must_match_their_version() {
        assert_eq!(
            rock_entry(Some("x-1.0-1.src.rock"), "x", "1.0-1"),
            Ok(e("x", "1.0-1", "src"))
        );
        assert_eq!(
            rock_entry(Some("C:\\tmp\\x-1.0-1.macosx-aarch64.rock"), "x", "1.0-1")
                .unwrap()
                .arch,
            "macosx-aarch64"
        );
        assert!(rock_entry(None, "x", "1.0-1").is_err());
        assert!(rock_entry(Some("x-1.0-1.rockspec"), "x", "1.0-1").is_err());
        assert!(rock_entry(Some("x-1.0-2.src.rock"), "x", "1.0-1").is_err());
        assert!(rock_entry(Some("y-1.0-1.src.rock"), "x", "1.0-1").is_err());
    }

    #[test]
    fn source_dist_paths() {
        let d = source_dist_path("inspect/github/kikito/inspect.lua/v3.1.3.tar.gz").unwrap();
        assert_eq!(
            d,
            SourceDist {
                owner: "kikito".into(),
                project: "inspect.lua".into(),
                tag: "v3.1.3".into()
            }
        );
        assert_eq!(
            source_dist_url(&d),
            "https://github.com/kikito/inspect.lua/archive/v3.1.3.tar.gz"
        );
        assert_eq!(
            source_dist_path("inspect/GITHUB/kikito/inspect.lua/v3.1.3.tar.gz"),
            Err(StatusCode::BAD_REQUEST)
        );
        for bad in [
            "inspect/github/kikito/v3.1.3.tar.gz",
            "inspect/github/kikito/inspect.lua/v3.1.3.zip",
            "inspect/github/../inspect.lua/v3.1.3.tar.gz",
        ] {
            assert_eq!(source_dist_path(bad), Err(StatusCode::NOT_FOUND), "{bad}");
        }
    }

    #[test]
    fn manifest_scope() {
        assert!(touches_manifest("x/x-1.0-1.rockspec"));
        assert!(touches_manifest("x"));
        assert!(touches_manifest(""));
        assert!(!touches_manifest(".luarocks/manifest"));
        assert!(!touches_manifest("x/readme.txt"));
    }

    #[test]
    fn api_objects() {
        let (m, v) = module_json("k", "x", "1.0-1", 3, 5);
        assert_eq!(m["current_version_id"], 5);
        assert_eq!(m["id"], 3);
        assert_eq!(v["version_name"], "1.0-1");
        assert_eq!(v["id"], 5);
        assert_eq!(
            query_param("package=a%2Db&version=1.0-1", "package").as_deref(),
            Some("a-b")
        );
        assert_eq!(query_param("x=1", "package"), None);
    }
}
