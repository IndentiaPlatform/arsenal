//! Chef Supermarket (plan C6) under `$AF/api/chef/<key>/...`.
//!
//! The native `handlers::chef` serves a cookbook list and documents built
//! from its own multipart upload, with relative URLs and no maintainer,
//! license, universe or search. The original answers the Supermarket API
//! knife and Berkshelf call from cookbooks deployed anywhere in the
//! repository, so hosted and virtual repositories are answered here:
//!
//! - **Indexing:** any `.tgz`/`.tar.gz` stored in a hosted chef repository
//!   (path `PUT`, share, copy/move) is read for its `metadata.json`
//!   ([`ChefHooks`]); the row gets the cookbook's name and version, the
//!   document as `chef` metadata and the `chef.name`/`chef.version`
//!   properties.
//! - **Read API:** `api/v1/cookbooks` (paginated by `start`/`items`), the
//!   cookbook, the version, `download` (`301` to the stored file),
//!   `universe` and `api/v1/search?q=`, all with absolute URLs. A virtual
//!   answers from its readable hosted members.
//! - **Share:** a raw `POST api/v1/cookbooks/<name>[.tgz]` is stored at
//!   `<name>/<version>/<name>-<version>.tgz`; `DELETE
//!   api/v1/cookbooks/<name>/<version>` unshares (deletes) that version.
//! - **Files:** any other `GET <path>` serves the stored file by repository
//!   path (CLOUD-049).
//!
//! Remote repositories stay with the native handler;
//! `X-Artifactory-Override-Base-Url` is ignored (CLOUD-027 [LATER]).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::io::Read;

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::lang::{
    content_uri, deploy_bytes, readable, stored, sub_request, upload_bytes,
};
use crate::compat::formats::selfupstream;
use crate::compat::formats::urls;
use crate::models::repository::RepositoryType;

/// Largest cookbook accepted by a share.
const MAX_COOKBOOK: usize = 512 << 20;

/// Largest `metadata.json` read from a cookbook.
const MAX_METADATA: u64 = 4 << 20;

/// Default page size of the cookbook list (Supermarket's).
const PAGE: usize = 10;

/// The coordinates of a cookbook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cookbook {
    pub name: String,
    pub version: String,
}

impl Cookbook {
    fn valid(self) -> Option<Self> {
        let name_ok = |n: &str| {
            !n.is_empty()
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                && !n.starts_with('.')
        };
        let version_ok = |v: &str| {
            v.starts_with(|c: char| c.is_ascii_digit())
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        };
        (name_ok(&self.name) && version_ok(&self.version)).then_some(self)
    }

    /// Where a share stores the cookbook.
    pub fn storage_path(&self) -> String {
        format!("{n}/{v}/{n}-{v}.tgz", n = self.name, v = self.version)
    }
}

/// Whether a hosted class (the only ones holding cookbooks).
pub(crate) fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

/// Whether a stored path may be a cookbook archive.
pub fn is_archive(path: &str) -> bool {
    path.ends_with(".tgz") || path.ends_with(".tar.gz")
}

/// Coordinates from a file name `<name>-<version>.tgz` (the version is the
/// part after the last `-` that starts with a digit).
pub fn from_file_name(file: &str) -> Option<Cookbook> {
    let stem = file
        .strip_suffix(".tgz")
        .or_else(|| file.strip_suffix(".tar.gz"))?;
    let i = stem
        .match_indices('-')
        .map(|(i, _)| i)
        .find(|&i| stem[i + 1..].starts_with(|c: char| c.is_ascii_digit()))?;
    Cookbook {
        name: stem[..i].to_string(),
        version: stem[i + 1..].to_string(),
    }
    .valid()
}

/// The `metadata.json` of a cookbook archive (at the root or one folder
/// down, as knife packs it), `None` when there is none.
pub fn metadata(bytes: &[u8]) -> Option<Value> {
    archive_json(bytes, "metadata.json")
}

/// The JSON document `file` of a `.tar.gz` (at the root or one folder down),
/// `None` when there is none or it does not parse.
pub fn archive_json(bytes: &[u8], file: &str) -> Option<Value> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    for entry in archive.entries().ok()? {
        let entry = entry.ok()?;
        let path = entry.path().ok()?.to_string_lossy().into_owned();
        let path = path.trim_start_matches("./");
        let depth = path.matches('/').count();
        if depth <= 1 && store::file_name(path) == file {
            let mut text = String::new();
            entry.take(MAX_METADATA).read_to_string(&mut text).ok()?;
            return serde_json::from_str(&text).ok();
        }
    }
    None
}

/// The coordinates a `metadata.json` declares.
pub fn metadata_cookbook(metadata: &Value) -> Option<Cookbook> {
    let field = |k: &str| metadata.get(k).and_then(Value::as_str).map(str::to_string);
    Cookbook {
        name: field("name")?,
        version: field("version")?,
    }
    .valid()
}

/// The `chef.*` properties of a cookbook.
pub fn properties(c: &Cookbook) -> Properties {
    vec![
        ("chef.name".into(), vec![c.name.clone()]),
        ("chef.version".into(), vec![c.version.clone()]),
    ]
}

/// Compare versions numerically by dot-separated parts (`1.10.0` >
/// `1.9.0`); non-numeric parts compare as text.
pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    let mut x = a.split(['.', '-', '+']);
    let mut y = b.split(['.', '-', '+']);
    loop {
        match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) => {
                let o = match (p.parse::<u64>(), q.parse::<u64>()) {
                    (Ok(m), Ok(n)) => m.cmp(&n),
                    _ => p.cmp(q),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

// --------------------------------------------------------------- documents ----

/// A stored cookbook version as the API sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The repository holding the file (a member for a virtual).
    pub key: String,
    pub path: String,
    pub name: String,
    pub version: String,
    pub size: i64,
    pub metadata: Value,
}

impl Entry {
    fn text(&self, field: &str) -> &str {
        self.metadata
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or("")
    }
}

/// Entries grouped by cookbook name, versions newest first.
pub fn by_name(entries: Vec<Entry>) -> BTreeMap<String, Vec<Entry>> {
    let mut map: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for e in entries {
        let versions = map.entry(e.name.clone()).or_default();
        // The first member wins for a version several members hold.
        if !versions.iter().any(|v| v.version == e.version) {
            versions.push(e);
        }
    }
    for versions in map.values_mut() {
        versions.sort_by(|a, b| cmp_versions(&b.version, &a.version));
    }
    map
}

/// URLs of one repository's API (`{af}/api/chef/<key>`).
pub struct Links<'a> {
    pub base: &'a str,
    pub af: &'a str,
}

impl Links<'_> {
    fn cookbook(&self, name: &str) -> String {
        format!("{}/api/v1/cookbooks/{name}", self.base)
    }
    fn version(&self, name: &str, version: &str) -> String {
        format!("{}/versions/{version}", self.cookbook(name))
    }
    fn download(&self, name: &str, version: &str) -> String {
        format!("{}/download", self.version(name, version))
    }
    /// The stored file a download redirects to.
    fn stored(&self, e: &Entry) -> String {
        format!(
            "{}{}",
            self.af,
            content_uri(&e.key, &e.path).trim_start_matches("/artifactory")
        )
    }
}

fn list_item(links: &Links<'_>, latest: &Entry) -> Value {
    json!({
        "cookbook_name": latest.name,
        "cookbook_description": latest.text("description"),
        "cookbook_maintainer": latest.text("maintainer"),
        "cookbook": links.cookbook(&latest.name),
    })
}

/// `{start, total, items}` of the cookbooks whose name matches `filter`.
pub fn list_doc(
    links: &Links<'_>,
    cookbooks: &BTreeMap<String, Vec<Entry>>,
    filter: Option<&str>,
    start: usize,
    items: usize,
) -> Value {
    let matching: Vec<&Vec<Entry>> = cookbooks
        .iter()
        .filter(|(n, _)| filter.is_none_or(|q| n.to_lowercase().contains(&q.to_lowercase())))
        .map(|(_, v)| v)
        .collect();
    let page: Vec<Value> = matching
        .iter()
        .skip(start)
        .take(items)
        .map(|v| list_item(links, &v[0]))
        .collect();
    json!({ "start": start, "total": matching.len(), "items": page })
}

/// The cookbook document.
pub fn cookbook_doc(links: &Links<'_>, versions: &[Entry]) -> Value {
    let latest = &versions[0];
    json!({
        "name": latest.name,
        "maintainer": latest.text("maintainer"),
        "description": latest.text("description"),
        "category": "Other",
        "external_url": latest.metadata.get("source_url").cloned().unwrap_or(Value::Null),
        "source_url": latest.metadata.get("source_url").cloned().unwrap_or(Value::Null),
        "issues_url": latest.metadata.get("issues_url").cloned().unwrap_or(Value::Null),
        "average_rating": Value::Null,
        "deprecated": false,
        "latest_version": links.version(&latest.name, &latest.version),
        "versions": versions
            .iter()
            .map(|e| links.version(&e.name, &e.version))
            .collect::<Vec<_>>(),
    })
}

/// The cookbook version document.
pub fn version_doc(links: &Links<'_>, e: &Entry) -> Value {
    let object = |k: &str| {
        e.metadata
            .get(k)
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}))
    };
    json!({
        "version": e.version,
        "license": e.text("license"),
        "tarball_file_size": e.size,
        "average_rating": Value::Null,
        "cookbook": links.cookbook(&e.name),
        "file": links.download(&e.name, &e.version),
        "dependencies": object("dependencies"),
        "platforms": object("platforms"),
    })
}

/// The Berkshelf universe: name → version → location.
pub fn universe_doc(links: &Links<'_>, cookbooks: &BTreeMap<String, Vec<Entry>>) -> Value {
    let mut out = serde_json::Map::new();
    for (name, versions) in cookbooks {
        let mut vs = serde_json::Map::new();
        for e in versions {
            let deps = e
                .metadata
                .get("dependencies")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            vs.insert(
                e.version.clone(),
                json!({
                    "location_type": "opscode",
                    "location_path": format!("{}/api/v1", links.base),
                    "download_url": links.download(name, &e.version),
                    "dependencies": deps,
                }),
            );
        }
        out.insert(name.clone(), Value::Object(vs));
    }
    Value::Object(out)
}

// ------------------------------------------------------------------- routes ----

/// A request of the Supermarket API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    List,
    Search,
    Universe,
    Cookbook(String),
    Version(String, String),
    Download(String, String),
    Share(String),
    /// `DELETE api/v1/cookbooks/<name>/<version>`.
    Unshare(String, String),
    /// A stored file by repository path.
    File(String),
}

/// The route of `rest` (decoded, below the key), `None` for the native
/// handler.
pub fn route(method: &Method, rest: &str) -> Option<Route> {
    let rest = rest.trim_matches('/');
    let read = matches!(*method, Method::GET | Method::HEAD);
    if *method == Method::POST {
        let name = rest.strip_prefix("api/v1/cookbooks/")?;
        let name = name
            .strip_suffix(".tgz")
            .or_else(|| name.strip_suffix(".tar.gz"))
            .unwrap_or(name);
        return (!name.is_empty() && !name.contains('/')).then(|| Route::Share(name.to_string()));
    }
    if *method == Method::DELETE {
        let (n, v) = rest.strip_prefix("api/v1/cookbooks/")?.split_once('/')?;
        return (!n.is_empty() && !v.is_empty() && !v.contains('/'))
            .then(|| Route::Unshare(n.to_string(), v.replace('_', ".")));
    }
    if !read {
        return None;
    }
    let parts: Vec<&str> = rest.split('/').collect();
    let route = match parts.as_slice() {
        ["universe"] | ["api", "v1", "universe"] => Route::Universe,
        ["api", "v1", "search"] => Route::Search,
        ["api", "v1", "cookbooks"] => Route::List,
        ["api", "v1", "cookbooks", n] => Route::Cookbook(n.to_string()),
        ["api", "v1", "cookbooks", n, "versions", v] => {
            Route::Version(n.to_string(), v.replace('_', "."))
        }
        ["api", "v1", "cookbooks", n, "versions", v, "download"] => {
            Route::Download(n.to_string(), v.replace('_', "."))
        }
        ["api", ..] | [""] => return None,
        segments
            if segments
                .iter()
                .all(|s| !s.is_empty() && *s != "." && *s != "..") =>
        {
            Route::File(rest.to_string())
        }
        _ => return None,
    };
    Some(route)
}

/// One query parameter.
pub(crate) fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    query?
        .split('&')
        .filter_map(|kv| kv.split_once('=').or(Some((kv, ""))))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| {
            urlencoding::decode(&v.replace('+', " "))
                .map(|s| s.into_owned())
                .unwrap_or_default()
        })
}

/// The Supermarket API of a hosted or virtual chef repository; `Err` hands
/// anything else (remotes, the native multipart upload) to the native
/// handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let decoded = urlencoding::decode(rest)
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let Some(route) = route(request.method(), &decoded) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "chef")
    else {
        return Err(Box::new(request));
    };
    let virtual_read =
        repo.rclass == "virtual" && !matches!(route, Route::Share(_) | Route::Unshare(_, _));
    if !hosted(&repo.rclass) && !virtual_read {
        return Err(Box::new(request));
    }
    let bases = urls::Bases::of_request(request.headers(), request.uri());
    let base = format!("{}/api/chef/{key}", bases.af);
    let links = Links {
        base: &base,
        af: &bases.af,
    };
    let result = match route {
        Route::Share(name) => share(&repo, &name, request).await,
        Route::File(path) => Ok(stored(request, &content_uri(key, &path)).await),
        Route::Unshare(name, version) => {
            let headers = request.headers().clone();
            drop(request);
            unshare(state, &repo, &name, &version, &headers).await
        }
        read => {
            let headers = request.headers().clone();
            let query = request.uri().query().map(str::to_string);
            drop(request);
            answer(state, &repo, &links, read, &headers, query.as_deref()).await
        }
    };
    Ok(result.unwrap_or_else(|resp| resp))
}

fn not_found(what: &str) -> Response {
    ArtifactoryError::not_found(what).into_response()
}

async fn answer(
    state: &SharedState,
    repo: &FmtRepo,
    links: &Links<'_>,
    route: Route,
    headers: &HeaderMap,
    query: Option<&str>,
) -> Result<Response, Response> {
    let name = match &route {
        Route::Cookbook(n) | Route::Version(n, _) | Route::Download(n, _) => Some(n.as_str()),
        _ => None,
    };
    let cookbooks = by_name(readable_entries(state, headers, repo, "chef", name).await?);
    let one = |n: &str| {
        cookbooks
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n))
            .map(|(_, v)| v)
            .ok_or_else(|| not_found(&format!("Cookbook {n} not found")))
    };
    let version = |n: &str, v: &str| -> Result<&Entry, Response> {
        one(n)?
            .iter()
            .find(|e| e.version == v || (v == "latest"))
            .ok_or_else(|| not_found(&format!("Cookbook {n} version {v} not found")))
    };
    let doc = match route {
        Route::List | Route::Search => {
            let start = query_param(query, "start")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let items = query_param(query, "items")
                .and_then(|s| s.parse().ok())
                .unwrap_or(if route == Route::List {
                    usize::MAX
                } else {
                    PAGE
                });
            let q = (route == Route::Search).then(|| query_param(query, "q").unwrap_or_default());
            list_doc(links, &cookbooks, q.as_deref(), start, items)
        }
        Route::Universe => universe_doc(links, &cookbooks),
        Route::Cookbook(n) => cookbook_doc(links, one(&n)?),
        Route::Version(n, v) => version_doc(links, version(&n, &v)?),
        Route::Download(n, v) => {
            let e = version(&n, &v)?;
            return Ok((
                StatusCode::MOVED_PERMANENTLY,
                [(header::LOCATION, links.stored(e))],
            )
                .into_response());
        }
        Route::Share(_) | Route::Unshare(_, _) | Route::File(_) => {
            unreachable!("not an API read")
        }
    };
    Ok(axum::Json(doc).into_response())
}

/// The indexed packages of a hosted repository, or of a virtual's readable
/// hosted members (in member order).
pub(crate) async fn readable_entries(
    state: &SharedState,
    headers: &HeaderMap,
    repo: &FmtRepo,
    format: &str,
    name: Option<&str>,
) -> Result<Vec<Entry>, Response> {
    readable(headers, &repo.key).await?;
    let db_err =
        |e: String| ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    if hosted(&repo.rclass) {
        return entries(state, repo.id, &repo.key, format, name)
            .await
            .map_err(db_err);
    }
    let members = proxy_helpers::fetch_virtual_members(&state.db, repo.id).await?;
    let mut out = Vec::new();
    for member in members {
        if member.repo_type == RepositoryType::Remote
            || readable(headers, &member.key).await.is_err()
        {
            continue;
        }
        out.extend(
            entries(state, member.id, &member.key, format, name)
                .await
                .map_err(db_err)?,
        );
    }
    Ok(out)
}

/// The indexed packages of `format` in one repository (all, or one name).
async fn entries(
    state: &SharedState,
    repo_id: Uuid,
    key: &str,
    format: &str,
    name: Option<&str>,
) -> Result<Vec<Entry>, String> {
    type Row = (String, String, Option<String>, i64, Option<Value>);
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT a.path, a.name, a.version, a.size_bytes, am.metadata \
         FROM artifacts a JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND am.format = $3 \
           AND ($2::text IS NULL OR LOWER(a.name) = LOWER($2)) \
         ORDER BY a.created_at DESC",
    )
    .bind(repo_id)
    .bind(name)
    .bind(format)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|(path, name, version, size, metadata)| {
            Some(Entry {
                key: key.to_string(),
                path,
                name,
                version: version?,
                size,
                metadata: metadata.unwrap_or_else(|| json!({})),
            })
        })
        .collect())
}

/// A share: the raw archive stored at `<name>/<version>/<name>-<version>.tgz`.
async fn share(repo: &FmtRepo, name: &str, request: Request) -> Result<Response, Response> {
    let bad = |m: &str| ArtifactoryError::bad_request(m).into_response();
    let headers = request.headers().clone();
    let bytes = upload_bytes(request, None, MAX_COOKBOOK).await?;
    if bytes.is_empty() {
        return Err(bad("Empty cookbook archive"));
    }
    let cookbook = cookbook_of(bytes.clone()).await.ok_or_else(|| {
        bad("Not a cookbook archive: metadata.json with name and version required")
    })?;
    if !cookbook.name.eq_ignore_ascii_case(name) {
        return Err(bad(&format!(
            "Cookbook name {} does not match {name}",
            cookbook.name
        )));
    }
    let path = cookbook.storage_path();
    deploy_bytes(&headers, &repo.key, &path, bytes).await?;
    Ok((
        StatusCode::CREATED,
        axum::Json(json!({
            "uri": format!("/{}/{path}", repo.key),
            "name": cookbook.name,
            "version": cookbook.version,
        })),
    )
        .into_response())
}

/// The Supermarket error answer (`error_code`, `error_messages`).
pub fn supermarket_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        axum::Json(json!({ "error_code": code, "error_messages": [message] })),
    )
        .into_response()
}

/// An unshare: delete the stored version through the content layer.
async fn unshare(
    state: &SharedState,
    repo: &FmtRepo,
    name: &str,
    version: &str,
    headers: &HeaderMap,
) -> Result<Response, Response> {
    let found = entries(state, repo.id, &repo.key, "chef", Some(name))
        .await
        .map_err(|e| ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response())?
        .into_iter()
        .find(|e| e.version == version);
    let Some(entry) = found else {
        return Err(supermarket_error(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            &format!("Cookbook {name} version {version} not found"),
        ));
    };
    let Some(delete) = sub_request(
        headers,
        &Method::DELETE,
        &content_uri(&repo.key, &entry.path),
    ) else {
        return Err(ArtifactoryError::bad_request("Invalid cookbook path").into_response());
    };
    let resp = selfupstream::oneshot(delete)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
    if !resp.status().is_success() {
        return Err(crate::compat::content::translate(&Method::DELETE, resp).await);
    }
    Ok(axum::Json(json!({
        "name": entry.name,
        "version": entry.version,
        "uri": format!("/{}/{}", repo.key, entry.path),
    }))
    .into_response())
}

/// The coordinates an archive's `metadata.json` declares.
async fn cookbook_of(bytes: Bytes) -> Option<Cookbook> {
    tokio::task::spawn_blocking(move || metadata(&bytes))
        .await
        .ok()
        .flatten()
        .as_ref()
        .and_then(metadata_cookbook)
}

// ------------------------------------------------------------------- index ----

/// Register the cookbook stored at `path` and set its properties.
/// `Ok(false)` for anything that is not a cookbook archive.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    if !hosted(&repo.rclass) || !is_archive(path) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let document = tokio::task::spawn_blocking(move || metadata(&bytes))
        .await
        .map_err(|e| e.to_string())?;
    let Some(cookbook) = document
        .as_ref()
        .and_then(metadata_cookbook)
        .or_else(|| from_file_name(store::file_name(path)))
    else {
        return Ok(false);
    };
    let document =
        document.unwrap_or_else(|| json!({ "name": cookbook.name, "version": cookbook.version }));
    store::register(
        state,
        repo.id,
        path,
        &cookbook.name,
        &cookbook.version,
        "chef",
        &document,
    )
    .await?;
    props::set(state, &repo.key, path, &properties(&cookbook)).await?;
    Ok(true)
}

/// Hooks of `chef` repositories.
pub struct ChefHooks;

#[async_trait]
impl FormatHooks for ChefHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Chef cookbook not indexed");
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn cb(n: &str, v: &str) -> Cookbook {
        Cookbook {
            name: n.into(),
            version: v.into(),
        }
    }

    fn entry(key: &str, n: &str, v: &str) -> Entry {
        Entry {
            key: key.into(),
            path: format!("{n}-{v}.tgz"),
            name: n.into(),
            version: v.into(),
            size: 42,
            metadata: json!({"name": n, "version": v, "maintainer": "ep",
                "description": "d", "license": "MIT", "dependencies": {"x": ">= 1.0"}}),
        }
    }

    const BASE: &str = "http://h/artifactory/api/chef/k";
    fn links() -> Links<'static> {
        Links {
            base: BASE,
            af: "http://h/artifactory",
        }
    }

    #[test]
    fn share_layout_and_file_names() {
        assert_eq!(
            cb("fccook", "1.3.0").storage_path(),
            "fccook/1.3.0/fccook-1.3.0.tgz"
        );
        assert_eq!(
            from_file_name("fccook-1.2.0.tgz"),
            Some(cb("fccook", "1.2.0"))
        );
        assert_eq!(
            from_file_name("my-cook-2.0.0.tar.gz"),
            Some(cb("my-cook", "2.0.0"))
        );
        assert_eq!(from_file_name("fccook.tgz"), None);
        assert_eq!(from_file_name("fccook-1.0.zip"), None);
        assert_eq!(from_file_name("-1.0.tgz"), None);
        assert!(is_archive("a/b.tgz") && is_archive("b.tar.gz") && !is_archive("b.zip"));
        assert_eq!(
            properties(&cb("a", "1"))[0],
            ("chef.name".to_string(), vec!["a".to_string()])
        );
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(cmp_versions("1.10.0", "1.9.0"), Ordering::Greater);
        assert_eq!(cmp_versions("1.2", "1.2.0"), Ordering::Less);
        assert_eq!(cmp_versions("1.2.0", "1.2.0"), Ordering::Equal);
        assert_eq!(cmp_versions("1.0.0-b", "1.0.0-a"), Ordering::Greater);
    }

    #[test]
    fn routes() {
        let g = Method::GET;
        assert_eq!(route(&g, "api/v1/cookbooks"), Some(Route::List));
        assert_eq!(route(&g, "api/v1/cookbooks/"), Some(Route::List));
        assert_eq!(route(&g, "universe"), Some(Route::Universe));
        assert_eq!(route(&g, "api/v1/universe"), Some(Route::Universe));
        assert_eq!(route(&g, "api/v1/search"), Some(Route::Search));
        assert_eq!(
            route(&g, "api/v1/cookbooks/a"),
            Some(Route::Cookbook("a".into()))
        );
        assert_eq!(
            route(&g, "api/v1/cookbooks/a/versions/1_2_0"),
            Some(Route::Version("a".into(), "1.2.0".into()))
        );
        assert_eq!(
            route(&Method::HEAD, "api/v1/cookbooks/a/versions/1.2.0/download"),
            Some(Route::Download("a".into(), "1.2.0".into()))
        );
        assert_eq!(
            route(&Method::POST, "api/v1/cookbooks/a.tgz"),
            Some(Route::Share("a".into()))
        );
        assert_eq!(
            route(&Method::POST, "api/v1/cookbooks/a"),
            Some(Route::Share("a".into()))
        );
        assert_eq!(route(&Method::POST, "api/v1/cookbooks"), None);
        assert_eq!(route(&Method::POST, "api/v1/cookbooks/a/b.tgz"), None);
        assert_eq!(route(&Method::POST, "reindex"), None);
        assert_eq!(
            route(&Method::DELETE, "api/v1/cookbooks/a/1.0_1"),
            Some(Route::Unshare("a".into(), "1.0.1".into()))
        );
        assert_eq!(
            route(&Method::DELETE, "api/v1/cookbooks/a/versions/1.0"),
            None
        );
        assert_eq!(route(&g, "other"), Some(Route::File("other".into())));
        assert_eq!(
            route(&g, "a/1.0.0/a-1.0.0.tgz"),
            Some(Route::File("a/1.0.0/a-1.0.0.tgz".into()))
        );
        assert_eq!(route(&g, "api/v1/other"), None);
        assert_eq!(route(&g, "a/../b"), None);
    }

    #[test]
    fn query_params() {
        let q = Some("q=fc+cook&start=2&flag");
        assert_eq!(query_param(q, "q").as_deref(), Some("fc cook"));
        assert_eq!(query_param(q, "start").as_deref(), Some("2"));
        assert_eq!(query_param(q, "flag").as_deref(), Some(""));
        assert_eq!(query_param(q, "x"), None);
        assert_eq!(query_param(None, "q"), None);
    }

    #[test]
    fn grouping_keeps_the_first_member_and_sorts_newest_first() {
        let map = by_name(vec![
            entry("a", "c", "1.2.0"),
            entry("a", "c", "1.10.0"),
            entry("b", "c", "1.2.0"),
            entry("b", "d", "0.1.0"),
        ]);
        let c = &map["c"];
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].version, "1.10.0");
        assert_eq!(c[1].key, "a");
        assert_eq!(map["d"][0].key, "b");
    }

    #[test]
    fn documents_carry_absolute_urls() {
        let map = by_name(vec![entry("k", "c", "1.2.0"), entry("k", "other", "2.0")]);
        let l = links();
        let list = list_doc(&l, &map, None, 0, usize::MAX);
        assert_eq!(list["total"], 2);
        assert_eq!(list["items"][0]["cookbook_name"], "c");
        assert_eq!(list["items"][0]["cookbook_maintainer"], "ep");
        assert_eq!(
            list["items"][0]["cookbook"],
            format!("{BASE}/api/v1/cookbooks/c")
        );
        let page = list_doc(&l, &map, None, 1, 1);
        assert_eq!(page["items"][0]["cookbook_name"], "other");
        assert_eq!(page["start"], 1);
        let found = list_doc(&l, &map, Some("OTH"), 0, PAGE);
        assert_eq!(found["total"], 1);
        assert_eq!(found["items"][0]["cookbook_name"], "other");

        let doc = cookbook_doc(&l, &map["c"]);
        assert_eq!(doc["name"], "c");
        assert_eq!(doc["maintainer"], "ep");
        assert_eq!(
            doc["versions"][0],
            format!("{BASE}/api/v1/cookbooks/c/versions/1.2.0")
        );
        assert_eq!(doc["latest_version"], doc["versions"][0]);

        let v = version_doc(&l, &map["c"][0]);
        assert_eq!(v["version"], "1.2.0");
        assert_eq!(v["license"], "MIT");
        assert_eq!(v["tarball_file_size"], 42);
        assert_eq!(v["dependencies"]["x"], ">= 1.0");
        assert_eq!(v["platforms"], json!({}));
        assert!(v["file"]
            .as_str()
            .unwrap()
            .ends_with("/versions/1.2.0/download"));

        let u = universe_doc(&l, &map);
        assert_eq!(u["c"]["1.2.0"]["location_type"], "opscode");
        assert_eq!(
            u["c"]["1.2.0"]["download_url"],
            format!("{BASE}/api/v1/cookbooks/c/versions/1.2.0/download")
        );
        assert_eq!(u["c"]["1.2.0"]["location_path"], format!("{BASE}/api/v1"));

        let mut e = entry("k", "c", "1.2.0");
        e.path = "c/1.2.0/c 1.tgz".into();
        assert_eq!(l.stored(&e), "http://h/artifactory/k/c/1.2.0/c%201.tgz");
    }

    fn archive(files: &[(&str, &str)]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, data.as_bytes()).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    #[tokio::test]
    async fn metadata_json_names_the_cookbook() {
        let m = r#"{"name":"fccook","version":"1.2.0","license":"MIT"}"#;
        let bytes = archive(&[("fccook/README.md", "r"), ("fccook/metadata.json", m)]);
        let doc = metadata(&bytes).unwrap();
        assert_eq!(metadata_cookbook(&doc), Some(cb("fccook", "1.2.0")));
        assert_eq!(
            cookbook_of(Bytes::from(bytes)).await,
            Some(cb("fccook", "1.2.0"))
        );
        // Root-level metadata is accepted; deeper files are not the cookbook's.
        let root = archive(&[("metadata.json", m)]);
        assert!(metadata(&root).is_some());
        let deep = archive(&[("a/b/metadata.json", m)]);
        assert!(metadata(&deep).is_none());
        assert!(metadata(b"junk").is_none());
        assert!(metadata_cookbook(&json!({"name": "x"})).is_none());
        assert!(metadata_cookbook(&json!({"name": "x/y", "version": "1"})).is_none());
        assert_eq!(cookbook_of(Bytes::from_static(b"junk")).await, None);
    }
}
