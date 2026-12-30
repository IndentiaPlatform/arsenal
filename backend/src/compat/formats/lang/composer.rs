//! Composer (plan L5): the composer API `$AF/api/composer/<key>/...`.
//!
//! A zip deployed by path into a local repository (`PUT
//! $AF/<l>/<path>.zip;composer.version=<v>`) is indexed from its own
//! `composer.json` ([`ComposerHooks`]): the file gets `composer.name`, the
//! row the package name and the native composer metadata. The version is
//! the `composer.version` property (the deploy stores matrix parameters
//! after the deploy hooks ran, so it is read when the index is served),
//! else the row's or the `composer.json` version.
//!
//! For locals and virtuals (their readable local members) this module
//! serves Artifactory's documents: `packages.json` (`metadata-url`,
//! `search`, `list`, and `providers-lazy-url` with
//! `enableComposerV1Indexing`), `p2/<vendor>/<pkg>.json`, the v1
//! `p/<vendor>/<pkg>.json`, `packages/list.json`, `search.json?q=` and
//! `direct-dists/<path>` (the stored zip). A remote gets the same
//! `packages.json`; its `p2` documents come from the native proxy with
//! dist URLs rewritten (F0.5), and its native upstream is the
//! `composerRegistryUrl` (set on create).

use std::collections::BTreeMap;

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::urls::Bases;
use crate::formats::composer::ComposerHandler;
use crate::models::repository::RepositoryType;

use super::{readable, stored, upstream};

/// The property naming the package of an indexed zip.
pub const NAME_PROP: &str = "composer.name";
/// The property carrying the version of a deployed zip.
pub const VERSION_PROP: &str = "composer.version";

/// A composer API operation this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op<'a> {
    /// `packages.json`.
    Packages,
    /// `p2/<vendor>/<pkg>.json` (`~dev` variants included).
    P2(String),
    /// `p/<vendor>/<pkg>.json` (v1 provider).
    P1(String),
    /// `packages/list.json`.
    List,
    /// `search.json?q=`.
    Search,
    /// `direct-dists/<path>`.
    Dist(&'a str),
    /// `<vendor>/<pkg>.json`: the v1 lazy provider document.
    Lazy(String),
    /// `vcs-dists/zip/<owner>/<repo>/<reference>`: a VCS archive of a remote.
    VcsDist(VcsDist),
}

/// A VCS archive of a composer remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsDist {
    pub owner: String,
    pub repo: String,
    pub reference: String,
}

impl VcsDist {
    /// Where the remote's host serves the archive (GitHub's form).
    pub fn upstream_path(&self) -> String {
        format!(
            "{}/{}/archive/{}.zip",
            self.owner, self.repo, self.reference
        )
    }

    /// Where the archive is cached in `<remote>-cache`.
    pub fn cache_path(&self) -> String {
        format!(
            "{}/{}/commits/{}/{}-{}.zip",
            self.owner, self.repo, self.reference, self.repo, self.reference
        )
    }
}

/// A VCS path segment: alphanumerics, `-`, `_` and inner `.`.
fn vcs_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `zip/<owner>/<repo>/<reference>` (after `vcs-dists/`).
fn vcs_dist(p: &str) -> Option<VcsDist> {
    let parts: Vec<&str> = p.split('/').collect();
    let ["zip", owner, repo, reference] = parts.as_slice() else {
        return None;
    };
    [owner, repo, reference]
        .iter()
        .all(|s| vcs_segment(s))
        .then(|| VcsDist {
            owner: owner.to_string(),
            repo: repo.to_string(),
            reference: reference.to_string(),
        })
}

/// The operation of `<method> <rest>`, `None` for what the native handler
/// serves unchanged.
pub fn parse<'a>(method: &Method, rest: &'a str) -> Option<Op<'a>> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    match rest {
        "packages.json" | "" => Some(Op::Packages),
        "packages/list.json" => Some(Op::List),
        "search.json" => Some(Op::Search),
        _ => {
            if let Some(path) = rest.strip_prefix("direct-dists/") {
                return (!path.is_empty() && !path.split('/').any(|s| s == ".." || s.is_empty()))
                    .then_some(Op::Dist(path));
            }
            if let Some(p) = rest.strip_prefix("vcs-dists/") {
                return vcs_dist(p).map(Op::VcsDist);
            }
            if let Some(p) = rest.strip_prefix("p2/") {
                return package_of(p).map(Op::P2);
            }
            if let Some(p) = rest.strip_prefix("p/") {
                return package_of(p).map(Op::P1);
            }
            // The lazy provider URL: `<vendor>/<pkg>.json`, no `~dev` form.
            let reserved = ["packages", "dist", "direct-dists", "api"];
            (rest.matches('/').count() == 1
                && !rest.contains("~dev")
                && !reserved.iter().any(|r| rest.starts_with(&format!("{r}/"))))
            .then(|| package_of(rest))
            .flatten()
            .map(Op::Lazy)
        }
    }
}

/// `<vendor>/<pkg>[~dev].json` → `<vendor>/<pkg>`.
fn package_of(p: &str) -> Option<String> {
    let p = p.strip_suffix(".json")?;
    let p = p.strip_suffix("~dev").unwrap_or(p);
    let (vendor, pkg) = p.split_once('/')?;
    let ok = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (ok(vendor) && ok(pkg)).then(|| p.to_ascii_lowercase())
}

/// One indexed version.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Repository-relative path of the zip.
    pub path: String,
    pub name: String,
    pub version: String,
    pub sha1: String,
    /// The package's `composer.json`.
    pub composer: Value,
}

/// A row from what the database holds, `None` without a usable package name
/// or version.
pub fn row_of(
    path: &str,
    row_version: Option<&str>,
    sha1: &str,
    metadata: Option<&Value>,
    prop_version: Option<&str>,
) -> Option<Row> {
    let composer = metadata?.get("composer")?.clone();
    let name = composer.get("name")?.as_str()?.to_ascii_lowercase();
    let version = non_empty(prop_version)
        .or(non_empty(row_version))
        .or(non_empty(composer.get("version").and_then(Value::as_str)))?
        .to_string();
    Some(Row {
        path: path.trim_start_matches('/').to_string(),
        name,
        version,
        sha1: sha1.trim().to_string(),
        composer,
    })
}

fn non_empty(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|v| !v.is_empty())
}

/// `1.2` → `1.2.0.0`, `v1.2.3-beta` → `1.2.3.0-beta`; `dev-*` stays.
pub fn normalize_version(v: &str) -> String {
    let v = v.trim().trim_start_matches(['v', 'V']);
    if v.starts_with("dev-") || v.ends_with("-dev") {
        return v.to_string();
    }
    let (num, suffix) = match v.find(['-', '+']) {
        Some(i) => (&v[..i], &v[i..]),
        None => (v, ""),
    };
    if num.is_empty()
        || !num
            .split('.')
            .all(|p| p.chars().all(|c| c.is_ascii_digit()))
    {
        return v.to_string();
    }
    let mut parts: Vec<&str> = num.split('.').collect();
    while parts.len() < 4 {
        parts.push("0");
    }
    format!("{}{suffix}", parts.join("."))
}

/// The composer API base of `key`.
fn api_base(af: &str, key: &str) -> String {
    format!("{af}/api/composer/{key}")
}

/// The version entry of a row: its `composer.json` plus identity and dist.
pub fn version_entry(af: &str, key: &str, row: &Row) -> Value {
    let mut entry = match &row.composer {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    entry.insert("name".into(), json!(row.name));
    entry.insert("version".into(), json!(row.version));
    entry.insert(
        "version_normalized".into(),
        json!(normalize_version(&row.version)),
    );
    entry.insert(
        "dist".into(),
        json!({
            "type": "zip",
            "url": format!("{}/direct-dists/{}", api_base(af, key), row.path),
            "reference": row.sha1,
            "shasum": row.sha1,
        }),
    );
    entry.remove("source");
    Value::Object(entry)
}

/// Rows grouped by package name, versions in deploy order.
fn by_name(rows: &[Row]) -> BTreeMap<&str, Vec<&Row>> {
    let mut out: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for row in rows {
        let versions = out.entry(row.name.as_str()).or_default();
        // A version deployed twice: the later file wins.
        versions.retain(|r| r.version != row.version);
        versions.push(row);
    }
    out
}

/// `packages.json`.
pub fn packages_doc(af: &str, key: &str, v1: bool) -> Value {
    let base = api_base(af, key);
    let mut doc = json!({
        "packages": [],
        "metadata-url": format!("{base}/p2/%package%.json"),
        // A Composer URL template (`%query%`, `%type%` are client placeholders), not a LIKE pattern.
        "search": ([base.as_str(), "/search.json?q=%query%&type=%type%"].concat()),
        "list": format!("{base}/packages/list.json"),
    });
    if v1 {
        doc["providers-lazy-url"] = json!(format!("{base}/p/%package%.json"));
    }
    doc
}

/// `p2/<pkg>.json`: every version of `name`.
pub fn p2_doc(af: &str, key: &str, name: &str, rows: &[Row]) -> Option<Value> {
    let grouped = by_name(rows);
    let versions = grouped.get(name)?;
    let entries: Vec<Value> = versions.iter().map(|r| version_entry(af, key, r)).collect();
    Some(json!({ "packages": { name: entries } }))
}

/// `p/<pkg>.json`: the v1 version map of `name`.
pub fn p1_doc(af: &str, key: &str, name: &str, rows: &[Row]) -> Option<Value> {
    let grouped = by_name(rows);
    let versions = grouped.get(name)?;
    let map: Map<String, Value> = versions
        .iter()
        .map(|r| (r.version.clone(), version_entry(af, key, r)))
        .collect();
    Some(json!({ "packages": { name: map } }))
}

/// `packages/list.json`.
pub fn list_doc(rows: &[Row]) -> Value {
    let names: Vec<&str> = by_name(rows).into_keys().collect();
    json!({ "packageNames": names })
}

/// `search.json`: packages whose name or description contains `q`.
pub fn search_doc(af: &str, key: &str, q: &str, rows: &[Row]) -> Value {
    let q = q.to_lowercase();
    let results: Vec<Value> = by_name(rows)
        .into_iter()
        .filter_map(|(name, versions)| {
            let latest = versions.last()?;
            let description = latest
                .composer
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            (name.contains(&q) || description.to_lowercase().contains(&q)).then(|| {
                json!({
                    "name": name,
                    "description": description,
                    "url": format!("{}/p2/{name}.json", api_base(af, key)),
                })
            })
        })
        .collect();
    json!({ "results": results, "total": results.len() })
}

/// The `q` parameter of a search.
fn search_query(query: Option<&str>) -> String {
    query
        .unwrap_or("")
        .split('&')
        .find_map(|p| p.strip_prefix("q="))
        .map(|q| {
            urlencoding::decode(&q.replace('+', " "))
                .map(|d| d.into_owned())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

fn v1_enabled(repo: &FmtRepo) -> bool {
    repo.config
        .get("enableComposerV1Indexing")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

// ------------------------------------------------------------------ serve ----

/// Answer a composer request this module owns; `Err` hands it to the native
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
    let Some(repo) = hooks::repo(state, key).await else {
        return Err(Box::new(request));
    };
    if repo.package_type != "composer" {
        return Err(Box::new(request));
    }
    let remote = !hosted(&repo.rclass) && repo.rclass != "virtual";
    let headers = request.headers().clone();
    let head = request.method() == Method::HEAD;
    let af = Bases::of_request(&headers, request.uri()).af;
    let query = request.uri().query().map(str::to_string);
    let v1 = matches!(op, Op::P1(_) | Op::Lazy(_));
    let lazy = matches!(op, Op::Lazy(_));
    match op {
        Op::Packages => {
            if let Err(resp) = readable(&headers, key).await {
                return Ok(resp);
            }
            Ok(json_response(
                head,
                &packages_doc(&af, key, v1_enabled(&repo)),
            ))
        }
        Op::VcsDist(dist) if remote => {
            if let Err(resp) = readable(&headers, key).await {
                return Ok(resp);
            }
            Ok(vcs_archive(state, &repo, &dist, head).await)
        }
        Op::VcsDist(_) => {
            Ok(ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, "Not supported").into_response())
        }
        // A remote's package documents and archives come from the native proxy.
        _ if remote => Err(Box::new(request)),
        Op::Dist(path) => Ok(stored(request, &format!("/artifactory/{key}/{path}")).await),
        Op::P1(_) | Op::Lazy(_) if !v1_enabled(&repo) => {
            Ok(ArtifactoryError::not_found("Not Found").into_response())
        }
        Op::P2(name) | Op::P1(name) | Op::Lazy(name) => {
            let rows = match readable_rows(state, &headers, &repo, Some(&name)).await {
                Ok(r) => r,
                Err(resp) => return Ok(resp),
            };
            let doc = if v1 {
                p1_doc(&af, key, &name, &rows)
            } else {
                p2_doc(&af, key, &name, &rows)
            };
            match doc {
                Some(doc) if lazy => {
                    let mut resp = json_response(head, &doc);
                    if let Some(at) = last_modified(state, &repo, &name).await {
                        if let Ok(v) = header::HeaderValue::from_str(&at) {
                            resp.headers_mut().insert(header::LAST_MODIFIED, v);
                        }
                    }
                    Ok(resp)
                }
                Some(doc) => Ok(json_response(head, &doc)),
                // A virtual's remote members answer through the native proxy.
                None if repo.rclass == "virtual" => Err(Box::new(request)),
                None => Ok(ArtifactoryError::not_found("Package not found").into_response()),
            }
        }
        Op::List => match readable_rows(state, &headers, &repo, None).await {
            Ok(rows) => Ok(json_response(head, &list_doc(&rows))),
            Err(resp) => Ok(resp),
        },
        Op::Search => {
            let q = search_query(query.as_deref());
            match readable_rows(state, &headers, &repo, None).await {
                Ok(rows) => Ok(json_response(head, &search_doc(&af, key, &q, &rows))),
                Err(resp) => Ok(resp),
            }
        }
    }
}

/// The HTTP date of the newest change to package `name` of a local (now
/// for a virtual, whose members change independently).
async fn last_modified(state: &SharedState, repo: &FmtRepo, name: &str) -> Option<String> {
    let at: Option<chrono::DateTime<chrono::Utc>> = if hosted(&repo.rclass) {
        arsenal_store::query_scalar(
            "SELECT MAX(updated_at) FROM artifacts \
             WHERE repository_id = $1 AND is_deleted = false AND LOWER(name) = LOWER($2)",
        )
        .bind(repo.id)
        .bind(name)
        .fetch_one(&state.db)
        .await
        .ok()
        .flatten()
    } else {
        Some(chrono::Utc::now())
    };
    at.map(|t| t.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

/// The declared `url` of a composer remote: the VCS host its dists come
/// from (its native upstream is the `composerRegistryUrl`).
pub fn vcs_url(config: &Value) -> Option<String> {
    config
        .get("url")
        .and_then(Value::as_str)
        .map(|u| u.trim().trim_end_matches('/'))
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(str::to_string)
}

/// Whether a remote's VCS provider downloads archives in GitHub's form.
fn github_provider(config: &Value) -> bool {
    config
        .get("vcsGitProvider")
        .and_then(Value::as_str)
        .is_none_or(|p| p.eq_ignore_ascii_case("GITHUB"))
}

/// `GET vcs-dists/zip/<owner>/<repo>/<reference>`: the archive of a commit
/// from the remote's VCS host, cached in `<remote>-cache`.
async fn vcs_archive(state: &SharedState, repo: &FmtRepo, dist: &VcsDist, head: bool) -> Response {
    let Some(base) = vcs_url(&repo.config).filter(|_| github_provider(&repo.config)) else {
        return ArtifactoryError::bad_request("The remote has no VCS URL").into_response();
    };
    let remote = match upstream::remote(state, &repo.key).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match upstream::fetch_cached(
        state,
        &remote,
        &base,
        &dist.upstream_path(),
        &dist.cache_path(),
    )
    .await
    {
        Ok((body, _)) => {
            let len = body.len().to_string();
            let body = if head { Bytes::new() } else { body };
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "application/zip".to_string()),
                    (header::CONTENT_LENGTH, len),
                ],
                body,
            )
                .into_response()
        }
        Err(resp) => resp,
    }
}

/// `(owner, repo)` of a VCS URL on the host of `base`
/// (`https://github.com/php-fig/log.git` → `(php-fig, log)`).
pub fn vcs_repository(base: &str, url: &str) -> Option<(String, String)> {
    let host = |u: &str| {
        u.split_once("://")
            .map(|(_, r)| r.split('/').next().unwrap_or("").to_ascii_lowercase())
    };
    let wanted = host(base)?;
    let (_, after) = url.split_once("://")?;
    let (h, path) = after.split_once('/')?;
    if h.to_ascii_lowercase() != wanted {
        return None;
    }
    let mut parts = path.trim_end_matches('/').split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let name = name.strip_suffix(".git").unwrap_or(name);
    (parts.next().is_none() && vcs_segment(owner) && vcs_segment(name))
        .then(|| (owner.to_string(), name.to_string()))
}

/// Point the `dist` of every version hosted on the remote's VCS host at the
/// remote's `vcs-dists` route. `false` when nothing changed.
pub fn rewrite_vcs_dists(doc: &mut Value, api: &str, base: &str) -> bool {
    let mut changed = false;
    let Some(packages) = doc.get_mut("packages").and_then(Value::as_object_mut) else {
        return false;
    };
    for versions in packages.values_mut() {
        let Some(versions) = versions.as_array_mut() else {
            continue;
        };
        for v in versions {
            let source = v.get("source");
            let repository = source
                .and_then(|s| s.get("url"))
                .and_then(Value::as_str)
                .and_then(|u| vcs_repository(base, u));
            let reference = v
                .get("dist")
                .and_then(|d| d.get("reference"))
                .or_else(|| source.and_then(|s| s.get("reference")))
                .and_then(Value::as_str)
                .filter(|r| vcs_segment(r))
                .map(str::to_string);
            let (Some((owner, name)), Some(reference)) = (repository, reference) else {
                continue;
            };
            let url = format!("{api}/vcs-dists/zip/{owner}/{name}/{reference}");
            let dist = v
                .as_object_mut()
                .map(|o| o.entry("dist").or_insert_with(|| json!({})));
            if let Some(Value::Object(dist)) = dist {
                dist.insert("type".into(), json!("zip"));
                dist.insert("url".into(), json!(url));
                dist.insert("reference".into(), json!(reference));
                changed = true;
            }
        }
    }
    changed
}

/// After the native proxy answered a remote's `p2` document: rewrite the
/// dists hosted on the remote's VCS host to its `vcs-dists` route.
pub async fn after_forward(
    state: &SharedState,
    key: &str,
    method: &Method,
    rest: &str,
    af: &str,
    resp: Response,
) -> Response {
    if *method != Method::GET || resp.status() != StatusCode::OK || !rest.starts_with("p2/") {
        return resp;
    }
    if resp.headers().contains_key(header::CONTENT_ENCODING) {
        return resp;
    }
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "composer" && r.rclass == "remote")
    else {
        return resp;
    };
    let Some(base) = vcs_url(&repo.config).filter(|_| github_provider(&repo.config)) else {
        return resp;
    };
    let (mut parts, body) = resp.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: an upstream composer package document (JSON), capped at urls::BODY_CAP
    // (32 MiB); over-cap is 502 (#1608)
    let Ok(bytes) = axum::body::to_bytes(body, super::super::urls::BODY_CAP).await
    else {
        return ArtifactoryError::new(
            StatusCode::BAD_GATEWAY,
            "The upstream document is too large",
        )
        .into_response();
    };
    let mut doc: Value = match serde_json::from_slice(&bytes) {
        Ok(d) => d,
        Err(_) => return Response::from_parts(parts, axum::body::Body::from(bytes)),
    };
    if !rewrite_vcs_dists(&mut doc, &api_base(af, key), &base) {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    }
    let body = doc.to_string();
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::ETAG);
    Response::from_parts(parts, axum::body::Body::from(body))
}

fn json_response(head: bool, value: &Value) -> Response {
    let body = value.to_string();
    let len = body.len().to_string();
    let body = if head { String::new() } else { body };
    (
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::CONTENT_LENGTH, len),
        ],
        body,
    )
        .into_response()
}

/// The rows of a local, or of a virtual's readable local members.
async fn readable_rows(
    state: &SharedState,
    headers: &HeaderMap,
    repo: &FmtRepo,
    name: Option<&str>,
) -> Result<Vec<Row>, Response> {
    readable(headers, &repo.key).await?;
    let db_err =
        |e: String| ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    if hosted(&repo.rclass) {
        return local_rows(state, repo.id, name).await.map_err(db_err);
    }
    let members = proxy_helpers::fetch_virtual_members(&state.db, repo.id).await?;
    let mut rows = Vec::new();
    for member in members {
        if member.repo_type == RepositoryType::Remote
            || readable(headers, &member.key).await.is_err()
        {
            continue;
        }
        rows.extend(local_rows(state, member.id, name).await.map_err(db_err)?);
    }
    Ok(rows)
}

/// The indexed zips of one repository (all, or one package), in deploy order.
async fn local_rows(
    state: &SharedState,
    repo_id: Uuid,
    name: Option<&str>,
) -> Result<Vec<Row>, String> {
    type DbRow = (
        String,
        Option<String>,
        Option<String>,
        Option<Value>,
        Option<String>,
    );
    let rows: Vec<DbRow> = arsenal_store::query_as(
        "SELECT a.path, a.version, btrim(a.checksum_sha1::text), m.metadata, \
                (SELECT p.value FROM compat_properties p WHERE p.repository_id = a.repository_id \
                   AND p.path = a.path AND p.key = $3 ORDER BY p.value LIMIT 1) \
         FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false \
           AND m.metadata ? 'composer' \
           AND ($2::text IS NULL OR LOWER(a.name) = LOWER($2)) \
         ORDER BY a.created_at, a.path",
    )
    .bind(repo_id)
    .bind(name)
    .bind(VERSION_PROP)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .filter_map(|(path, version, sha1, meta, prop)| {
            row_of(
                path,
                version.as_deref(),
                sha1.as_deref().unwrap_or_default(),
                meta.as_ref(),
                prop.as_deref(),
            )
        })
        .filter(|r| name.is_none_or(|n| r.name.eq_ignore_ascii_case(n)))
        .collect())
}

// ------------------------------------------------------------------ hooks ----

/// Index a stored zip from its own `composer.json`: the row gets the package
/// name and the native composer metadata, the file `composer.name`.
/// `Ok(false)` for anything that is not a composer package.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    if !hosted(&repo.rclass) || !path.to_ascii_lowercase().ends_with(".zip") {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Ok(composer) = ComposerHandler::parse_composer_json(&bytes) else {
        return Ok(false);
    };
    let name = composer.name.to_ascii_lowercase();
    if package_of(&format!("{name}.json")).is_none() {
        return Ok(false);
    }
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = COALESCE($4, version) \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path.trim_start_matches('/'))
    .bind(&name)
    .bind(composer.version.as_deref())
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let metadata = json!({
        "name": name,
        "composer": serde_json::to_value(&composer).unwrap_or_default(),
    });
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'composer', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    props::set(
        state,
        &repo.key,
        path,
        &vec![(NAME_PROP.to_string(), vec![name])],
    )
    .await?;
    Ok(true)
}

/// H8: a remote's native upstream is its `composerRegistryUrl` (the `url`
/// is the VCS host the dists come from).
pub async fn on_created(state: &SharedState, key: &str) {
    let Some(repo) = hooks::repo(state, key).await else {
        return;
    };
    if repo.rclass != "remote" || repo.package_type != "composer" {
        return;
    }
    let Some(registry) = registry_url(&repo.config) else {
        return;
    };
    // The declared `url` (the VCS host) is kept in the compat row, as for
    // any remote whose native upstream is another URL.
    if let Err(e) = arsenal_store::query(
        "UPDATE compat_repo_config c SET config = c.config || jsonb_build_object('url', r.upstream_url) \
         FROM repositories r \
         WHERE c.repository_id = $1 AND r.id = $1 AND NOT (c.config ? 'url') \
           AND r.upstream_url IS NOT NULL AND r.upstream_url <> $2",
    )
    .bind(repo.id)
    .bind(&registry)
    .execute(&state.db)
    .await
    {
        tracing::warn!(error = %e, key, "Composer remote url not kept");
    }
    if let Err(e) = arsenal_store::query("UPDATE repositories SET upstream_url = $2 WHERE id = $1")
        .bind(repo.id)
        .bind(&registry)
        .execute(&state.db)
        .await
    {
        tracing::warn!(error = %e, key, "Composer remote upstream not set");
    }
    hooks::invalidate(key).await;
}

/// The registry a composer remote reads metadata from.
pub fn registry_url(config: &Value) -> Option<String> {
    config
        .get("composerRegistryUrl")
        .and_then(Value::as_str)
        .map(|u| u.trim().trim_end_matches('/'))
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(str::to_string)
}

/// Hooks of `composer` repositories.
pub struct ComposerHooks;

#[async_trait]
impl FormatHooks for ComposerHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Composer package not indexed");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        path.to_ascii_lowercase()
            .ends_with(".zip")
            .then(String::new)
    }

    /// Index every stored zip that has no composer metadata yet.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND LOWER(a.path) LIKE '%.zip' AND a.is_deleted = false \
               AND (m.artifact_id IS NULL OR NOT (m.metadata ? 'composer'))",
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

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const AF: &str = "http://h/artifactory";

    fn row(path: &str, version: &str) -> Row {
        row_of(
            path,
            None,
            "ab12",
            Some(
                &json!({"composer": {"name": "Ep/Pkg", "description": "Nice thing",
                "type": "library", "source": {"type": "git"}}}),
            ),
            Some(version),
        )
        .unwrap()
    }

    #[test]
    fn operations() {
        let get = Method::GET;
        assert_eq!(parse(&get, "packages.json"), Some(Op::Packages));
        assert_eq!(parse(&get, ""), Some(Op::Packages));
        assert_eq!(parse(&get, "packages/list.json"), Some(Op::List));
        assert_eq!(parse(&get, "search.json"), Some(Op::Search));
        assert_eq!(parse(&get, "p2/ep/x.json"), Some(Op::P2("ep/x".into())));
        assert_eq!(parse(&get, "p2/Ep/X~dev.json"), Some(Op::P2("ep/x".into())));
        assert_eq!(parse(&get, "p/ep/x.json"), Some(Op::P1("ep/x".into())));
        assert_eq!(
            parse(&get, "direct-dists/ep/x-1.zip"),
            Some(Op::Dist("ep/x-1.zip"))
        );
        assert_eq!(parse(&get, "direct-dists/../x.zip"), None);
        assert_eq!(parse(&get, "direct-dists/"), None);
        assert_eq!(parse(&get, "p2/x.json"), None);
        assert_eq!(parse(&get, "p2/a/.b.json"), None);
        assert_eq!(parse(&get, "dist/a/b/1/x.zip"), None);
        assert_eq!(parse(&get, "ep/x.json"), Some(Op::Lazy("ep/x".into())));
        assert_eq!(parse(&get, "ep/x~dev.json"), None);
        assert_eq!(parse(&get, "packages/x.json"), None);
        assert_eq!(parse(&get, "a/b/c.json"), None);
        let d = parse(&get, "vcs-dists/zip/php-fig/log/f16e").unwrap();
        let Op::VcsDist(d) = d else { panic!("{d:?}") };
        assert_eq!(d.upstream_path(), "php-fig/log/archive/f16e.zip");
        assert_eq!(d.cache_path(), "php-fig/log/commits/f16e/log-f16e.zip");
        assert_eq!(parse(&get, "vcs-dists/zip/a/../b"), None);
        assert_eq!(parse(&get, "vcs-dists/tar/a/b/c"), None);
        assert_eq!(parse(&Method::PUT, "packages.json"), None);
        assert_eq!(parse(&Method::HEAD, "packages.json"), Some(Op::Packages));
    }

    #[test]
    fn github_dists_point_at_vcs_dists() {
        let base = "https://github.com";
        assert_eq!(
            vcs_repository(base, "https://github.com/php-fig/log.git"),
            Some(("php-fig".into(), "log".into()))
        );
        assert_eq!(vcs_repository(base, "https://gitlab.com/a/b.git"), None);
        assert_eq!(vcs_repository(base, "https://github.com/a/b/c"), None);
        let mut doc = json!({"packages": {"psr/log": [
            {"version": "3.0.2",
             "source": {"type": "git", "url": "https://github.com/php-fig/log.git", "reference": "f16e"},
             "dist": {"type": "zip", "url": "http://h/x", "reference": "f16e", "shasum": ""}},
            {"version": "1.0.0", "source": {"url": "https://example.org/a/b.git", "reference": "aa"},
             "dist": {"type": "zip", "url": "http://h/y"}}
        ]}});
        assert!(rewrite_vcs_dists(
            &mut doc,
            "http://h/artifactory/api/composer/r",
            base
        ));
        let v = &doc["packages"]["psr/log"];
        assert_eq!(
            v[0]["dist"]["url"],
            "http://h/artifactory/api/composer/r/vcs-dists/zip/php-fig/log/f16e"
        );
        assert_eq!(v[0]["dist"]["type"], "zip");
        assert_eq!(v[1]["dist"]["url"], "http://h/y");
        assert!(!rewrite_vcs_dists(&mut json!({}), "x", base));
        assert_eq!(
            vcs_url(&json!({"url": "https://github.com/"})).as_deref(),
            Some("https://github.com")
        );
        assert!(github_provider(&json!({})));
        assert!(!github_provider(&json!({"vcsGitProvider": "BITBUCKET"})));
    }

    #[test]
    fn rows_take_the_property_version_first() {
        let meta = json!({"composer": {"name": "a/b", "version": "3.0"}});
        let r = row_of("/x.zip", Some("2.0"), " s ", Some(&meta), Some("1.0")).unwrap();
        assert_eq!((r.version.as_str(), r.path.as_str()), ("1.0", "x.zip"));
        assert_eq!(r.sha1, "s");
        let r = row_of("x.zip", Some("2.0"), "", Some(&meta), Some(" ")).unwrap();
        assert_eq!(r.version, "2.0");
        let r = row_of("x.zip", None, "", Some(&meta), None).unwrap();
        assert_eq!(r.version, "3.0");
        let nover = json!({"composer": {"name": "a/b"}});
        assert!(row_of("x.zip", None, "", Some(&nover), None).is_none());
        assert!(row_of("x.zip", None, "", Some(&json!({})), Some("1")).is_none());
        assert!(row_of("x.zip", None, "", None, Some("1")).is_none());
    }

    #[test]
    fn versions_normalize_like_composer() {
        assert_eq!(normalize_version("1.0.0"), "1.0.0.0");
        assert_eq!(normalize_version("v1.2"), "1.2.0.0");
        assert_eq!(normalize_version("1.2.3-beta1"), "1.2.3.0-beta1");
        assert_eq!(normalize_version("dev-main"), "dev-main");
        assert_eq!(normalize_version("1.x-dev"), "1.x-dev");
        assert_eq!(normalize_version("abc"), "abc");
    }

    #[test]
    fn packages_json_advertises_the_api() {
        let doc = packages_doc(AF, "c", false);
        assert_eq!(
            doc["metadata-url"],
            "http://h/artifactory/api/composer/c/p2/%package%.json"
        );
        assert!(doc["search"].as_str().unwrap().contains("search.json"));
        assert!(doc["list"]
            .as_str()
            .unwrap()
            .ends_with("packages/list.json"));
        assert!(doc.get("providers-lazy-url").is_none());
        let doc = packages_doc(AF, "c", true);
        assert_eq!(
            doc["providers-lazy-url"],
            "http://h/artifactory/api/composer/c/p/%package%.json"
        );
    }

    #[test]
    fn p2_lists_every_version_with_direct_dists() {
        let rows = vec![
            row("ep/pkg-1.0.0.zip", "1.0.0"),
            row("ep/pkg-1.1.0.zip", "1.1.0"),
            row("ep/pkg-1.1.0b.zip", "1.1.0"),
        ];
        let doc = p2_doc(AF, "c", "ep/pkg", &rows).unwrap();
        let versions = doc["packages"]["ep/pkg"].as_array().unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0]["version"], "1.0.0");
        assert_eq!(versions[0]["version_normalized"], "1.0.0.0");
        assert_eq!(versions[0]["dist"]["type"], "zip");
        assert_eq!(
            versions[0]["dist"]["url"],
            "http://h/artifactory/api/composer/c/direct-dists/ep/pkg-1.0.0.zip"
        );
        assert_eq!(versions[0]["dist"]["shasum"], "ab12");
        assert_eq!(versions[0]["type"], "library");
        assert!(versions[0].get("source").is_none());
        assert_eq!(
            versions[1]["dist"]["url"],
            "http://h/artifactory/api/composer/c/direct-dists/ep/pkg-1.1.0b.zip"
        );
        assert!(p2_doc(AF, "c", "ep/none", &rows).is_none());
    }

    #[test]
    fn p1_maps_versions() {
        let rows = vec![row("a.zip", "2.0.0")];
        let doc = p1_doc(AF, "c", "ep/pkg", &rows).unwrap();
        assert_eq!(doc["packages"]["ep/pkg"]["2.0.0"]["version"], "2.0.0");
        assert!(p1_doc(AF, "c", "x/y", &rows).is_none());
    }

    #[test]
    fn list_and_search() {
        let rows = vec![row("a.zip", "1.0.0")];
        assert_eq!(list_doc(&rows), json!({"packageNames": ["ep/pkg"]}));
        let hits = search_doc(AF, "c", "PKG", &rows);
        assert_eq!(hits["results"][0]["name"], "ep/pkg");
        assert_eq!(hits["total"], 1);
        assert_eq!(search_doc(AF, "c", "nice", &rows)["total"], 1);
        assert_eq!(search_doc(AF, "c", "zzz", &rows)["total"], 0);
        assert_eq!(search_query(Some("q=a+b&type=x")), "a b");
        assert_eq!(search_query(Some("type=x")), "");
        assert_eq!(search_query(None), "");
    }

    #[test]
    fn registry_urls() {
        assert_eq!(
            registry_url(&json!({"composerRegistryUrl": "https://packagist.org/"})),
            Some("https://packagist.org".into())
        );
        assert_eq!(
            registry_url(&json!({"composerRegistryUrl": "ftp://x"})),
            None
        );
        assert_eq!(registry_url(&json!({})), None);
    }

    #[test]
    fn only_zips_feed_the_index() {
        assert_eq!(ComposerHooks.index_scope("a/b.ZIP"), Some(String::new()));
        assert_eq!(ComposerHooks.index_scope("a/b.tgz"), None);
    }
}
