//! Skills repositories (plan C11) under `$AF/api/skills/<key>/...`.
//!
//! - **Indexing:** a zip stored at `<slug>/<version>/<slug>-<version>.zip`
//!   in a hosted skills repository (path `PUT`, copy/move) is read for its
//!   `SKILL.md` (at the root or one folder down). The frontmatter gives the
//!   `skill.name`, `skill.version`, `skill.description`, `skill.author`,
//!   `skill.tags` and `skill.fingerprint` properties and registers the row
//!   (`skills` metadata). A frontmatter `name` that differs from the slug
//!   sets `skill.indexingFailureReason` instead, and the zip is not listed.
//! - **Registry:** the ClawHub-shaped API `jf agent skills` calls:
//!   `api/v1/skills/<slug>` (the skill and its latest version),
//!   `api/v1/skills/<slug>/versions` (`{items, nextCursor}`) and
//!   `api/v1/skills/<slug>/versions/<v>`, the catalogue
//!   `api/v1/skills` (`{items, nextCursor}`, one page) and the search
//!   `api/v1/search?q=&offset=&limit=` (`{results, total, offset, limit}`, a case-insensitive substring match on
//!   slug and summary); a virtual answers from its readable hosted members. The client picks the highest SemVer itself and
//!   downloads the zip with `jf rt dl` (AQL plus a content read).
//! - **ClawHub registry (CLOUD-053):** `.well-known/clawhub.json`,
//!   `api/v1/search?q=`, the `api/v1/skills` list, `.../versions/<v>` with
//!   its `files[]`, `.../file?path=&version=`, `api/v1/download?slug=&version=`
//!   and `api/v1/resolve?slug=&hash=`.
//! - **Publish (CLOUD-066/067):** `POST api/v1/skills` takes a multipart form
//!   with a JSON `payload` (`slug`, `version` required, slug validated) and
//!   named `files[]` parts, packs the files into
//!   `<slug>/<version>/<slug>-<version>.zip` and sets `skill.fingerprint`;
//!   a non-multipart body is `415`, a malformed form `400`.

use std::io::Read;

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::chef::{self, query_param, Entry};
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::lang::{content_uri, deploy_bytes, stored, upload_form};
use crate::compat::formats::urls;

/// The metadata format of an indexed skill.
const FORMAT: &str = "skills";
/// Largest `SKILL.md` read.
const MAX_SKILL_MD: u64 = 256 << 10;
/// Every property the indexer owns (cleared before a re-index).
const PROPERTY_KEYS: [&str; 7] = [
    "skill.name",
    "skill.version",
    "skill.description",
    "skill.author",
    "skill.tags",
    "skill.fingerprint",
    "skill.indexingFailureReason",
];

/// `(slug, version)` of a canonical skill path
/// `<slug>/<version>/<slug>-<version>.zip`.
pub fn coordinates(path: &str) -> Option<(String, String)> {
    let mut parts = path.trim_matches('/').split('/');
    let (slug, version, file) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || slug.is_empty() || version.is_empty() {
        return None;
    }
    (file == format!("{slug}-{version}.zip")).then(|| (slug.to_string(), version.to_string()))
}

/// The YAML frontmatter of a `SKILL.md`, as JSON.
pub fn frontmatter(text: &str) -> Option<Value> {
    let text = text.trim_start_matches('\u{feff}');
    let rest = text.strip_prefix("---")?;
    let rest = rest.strip_prefix('\r').unwrap_or(rest).strip_prefix('\n')?;
    let end = rest
        .match_indices("\n---")
        .map(|(i, _)| i)
        .find(|&i| {
            let after = &rest[i + 4..];
            after.is_empty() || after.starts_with('\n') || after.starts_with('\r')
        })
        .unwrap_or(rest.len());
    let value: Value = serde_yaml::from_str(&rest[..end]).ok()?;
    value.is_object().then_some(value)
}

/// The `SKILL.md` of a zip (at the root or one folder down).
pub fn skill_md(bytes: &[u8]) -> Option<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let name = (0..zip.len())
        .filter_map(|i| zip.name_for_index(i).and_then(|n| n.ok()))
        .map(|n| n.into_owned())
        .filter(|n| n.matches('/').count() <= 1 && store::file_name(n) == "SKILL.md")
        .min_by_key(|n| n.len())?;
    let file = zip.by_name(&name).ok()?;
    let mut text = String::new();
    file.take(MAX_SKILL_MD).read_to_string(&mut text).ok()?;
    Some(text)
}

fn scalar(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Object(o) => scalar(o.get("name")),
        _ => None,
    }
}

fn tags(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(|t| scalar(Some(t))).collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// The outcome of indexing one skill zip.
#[derive(Debug, Clone, PartialEq)]
pub enum Indexed {
    /// The metadata document (`name`, `version`, `description`, ...).
    Skill(Value),
    /// Why the zip is not a valid skill.
    Failed(String),
}

/// Index a skill zip at `<slug>/<version>/...` from its `SKILL.md` text
/// (`None` when there is none) and the zip's SHA-256.
pub fn index(slug: &str, version: &str, skill_md: Option<&str>, sha256: &str) -> Indexed {
    let Some(text) = skill_md else {
        return Indexed::Failed("SKILL.md not found in the skill archive".into());
    };
    let Some(fm) = frontmatter(text) else {
        return Indexed::Failed("SKILL.md has no valid YAML frontmatter".into());
    };
    let Some(name) = text_field(&fm, "name") else {
        return Indexed::Failed("SKILL.md frontmatter has no name".into());
    };
    if name != slug {
        return Indexed::Failed(format!(
            "Skill name '{name}' in SKILL.md does not match path slug '{slug}'"
        ));
    }
    Indexed::Skill(json!({
        "name": name,
        "version": version,
        "description": text_field(&fm, "description"),
        "author": scalar(fm.get("author")).or_else(|| scalar(fm.pointer("/metadata/author"))),
        "tags": tags(fm.get("tags")),
        "fingerprint": sha256,
    }))
}

fn text_field(v: &Value, k: &str) -> Option<String> {
    scalar(v.get(k))
}

/// The `skill.*` properties of an indexing outcome.
pub fn properties(outcome: &Indexed) -> Properties {
    let doc = match outcome {
        Indexed::Failed(reason) => {
            return vec![("skill.indexingFailureReason".into(), vec![reason.clone()])]
        }
        Indexed::Skill(doc) => doc,
    };
    let mut out: Properties = Vec::new();
    for (prop, field) in [
        ("skill.name", "name"),
        ("skill.version", "version"),
        ("skill.description", "description"),
        ("skill.author", "author"),
        ("skill.fingerprint", "fingerprint"),
    ] {
        if let Some(v) = doc.get(field).and_then(Value::as_str) {
            out.push((prop.into(), vec![v.to_string()]));
        }
    }
    let tags = tags(doc.get("tags"));
    if !tags.is_empty() {
        out.push(("skill.tags".into(), tags));
    }
    out
}

// ------------------------------------------------------------------- routes ----

/// Largest publish form.
const MAX_PUBLISH: usize = 256 << 20;
/// The lowest `clawhub` CLI the discovery document asks for.
const MIN_CLI_VERSION: &str = "0.1.0";
/// Default page size of a search.
const SEARCH_LIMIT: usize = 20;

/// A request answered here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Skill(String),
    Versions(String),
    Version(String, String),
    /// `.well-known/clawhub.json`.
    Discovery,
    /// `api/v1/search?q=`.
    Search,
    /// `GET api/v1/skills`.
    List,
    /// `api/v1/skills/<slug>/file?path=&version=`.
    File(String),
    /// `api/v1/download?slug=&version=`.
    Download,
    /// `api/v1/resolve?slug=&hash=`.
    Resolve,
    /// `POST api/v1/skills`.
    Publish,
}

/// The route of `rest` (decoded, below the key).
pub fn route(method: &Method, rest: &str) -> Option<Route> {
    let rest = rest.trim_matches('/');
    if *method == Method::POST {
        return (rest == "api/v1/skills").then_some(Route::Publish);
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let rest = rest.trim_matches('/');
    match rest {
        ".well-known/clawhub.json" => return Some(Route::Discovery),
        "api/v1/search" => return Some(Route::Search),
        "api/v1/skills" => return Some(Route::List),
        "api/v1/download" => return Some(Route::Download),
        "api/v1/resolve" => return Some(Route::Resolve),
        _ => {}
    }
    let rest = rest.strip_prefix("api/v1/skills/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        [slug] if !slug.is_empty() => Some(Route::Skill(slug.to_string())),
        [slug, "versions"] if !slug.is_empty() => Some(Route::Versions(slug.to_string())),
        [slug, "file"] if !slug.is_empty() => Some(Route::File(slug.to_string())),
        [slug, "versions", v] if !slug.is_empty() && !v.is_empty() => {
            Some(Route::Version(slug.to_string(), v.to_string()))
        }
        _ => None,
    }
}

/// Whether `slug` is a valid skill slug: lower-case letters, digits and
/// inner hyphens.
pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 128
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !slug.starts_with('-')
        && !slug.ends_with('-')
}

/// The discovery document of the registry at `base`.
pub fn discovery_doc(base: &str) -> Value {
    json!({
        "apiBase": base,
        "authBase": base,
        "registry": base,
        "minCliVersion": MIN_CLI_VERSION,
    })
}

/// One search hit (the newest version of a skill).
fn search_hit(newest: &Entry) -> Value {
    let field = |k: &str| newest.metadata.get(k).cloned().unwrap_or(Value::Null);
    let tags = newest
        .metadata
        .get("tags")
        .filter(|t| t.is_array())
        .cloned()
        .unwrap_or_else(|| json!([]));
    json!({
        "name": newest.name,
        "version": newest.version,
        "description": field("description"),
        "author": field("author"),
        "tags": tags,
    })
}

/// The search answer over skills (versions newest first) for `q`.
pub fn search_doc(
    skills: &std::collections::BTreeMap<String, Vec<Entry>>,
    q: &str,
    offset: usize,
    limit: usize,
) -> Value {
    let q = q.to_lowercase();
    let matching: Vec<&Entry> = skills
        .values()
        .filter_map(|v| v.first())
        .filter(|e| {
            let description = e
                .metadata
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            q.is_empty()
                || e.name.to_lowercase().contains(&q)
                || description.to_lowercase().contains(&q)
        })
        .collect();
    json!({
        "results": matching.iter().skip(offset).take(limit).map(|e| search_hit(e)).collect::<Vec<_>>(),
        "total": matching.len(),
        "offset": offset,
        "limit": limit,
    })
}

/// The `api/v1/skills` list.
pub fn list_doc(skills: &std::collections::BTreeMap<String, Vec<Entry>>) -> Value {
    let items: Vec<Value> = skills
        .iter()
        .filter_map(|(slug, v)| {
            let newest = v.first()?;
            let mut doc = skill_doc(slug, newest);
            doc["latestVersion"] = version_doc(newest);
            Some(doc)
        })
        .collect();
    json!({ "items": items, "nextCursor": Value::Null })
}

/// A validated publish form: the payload and the `(file name, bytes)` files.
#[derive(Debug, Clone, PartialEq)]
pub struct Publish {
    pub slug: String,
    pub version: String,
    pub payload: Value,
    pub files: Vec<(String, Bytes)>,
}

/// Validate a publish form (CLOUD-066): `Err` is the `400` message.
pub fn publish_form(parts: Vec<(String, Option<String>, Bytes)>) -> Result<Publish, String> {
    let mut payload = None;
    let mut files = Vec::new();
    for (name, file_name, bytes) in parts {
        match name.as_str() {
            "payload" => payload = Some(bytes),
            "files[]" | "files" => {
                let Some(file) = file_name.filter(|f| !f.trim().is_empty()) else {
                    return Err("Every files[] part needs a file name".into());
                };
                let file = file.replace('\\', "/");
                if file
                    .split('/')
                    .any(|s| s.is_empty() || s == "." || s == "..")
                {
                    return Err(format!("Invalid file name: {file}"));
                }
                files.push((file, bytes));
            }
            _ => {}
        }
    }
    let payload = payload.ok_or("The publish form needs a payload part")?;
    if files.is_empty() {
        return Err("The publish form needs at least one files[] part".into());
    }
    let payload: Value =
        serde_json::from_slice(&payload).map_err(|_| "The payload is not valid JSON")?;
    let text = |k: &str| {
        payload
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let slug = text("slug").ok_or("The payload needs a slug")?;
    let version = text("version").ok_or("The payload needs a version")?;
    if !valid_slug(&slug) {
        return Err(format!(
            "Invalid slug '{slug}': lower-case letters, digits and hyphens only"
        ));
    }
    if version.contains(['/', '\\']) || version == "." || version == ".." {
        return Err(format!("Invalid version '{version}'"));
    }
    Ok(Publish {
        slug,
        version,
        payload,
        files,
    })
}

/// The deterministic fingerprint of a file set: SHA-256 over the sorted
/// `<path>\0<sha256>\n` lines.
pub fn fingerprint(files: &[(String, Bytes)]) -> String {
    let mut lines: Vec<String> = files
        .iter()
        .map(|(p, b)| format!("{p}\0{}\n", hex::encode(Sha256::digest(b))))
        .collect();
    lines.sort();
    hex::encode(Sha256::digest(lines.concat().as_bytes()))
}

/// The files packed into one zip under their names (fixed timestamps, in
/// name order, so the same files give the same bytes).
pub fn pack(files: &[(String, Bytes)]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut sorted: Vec<&(String, Bytes)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    for (name, bytes) in sorted {
        w.start_file(name.as_str(), options)
            .map_err(|e| e.to_string())?;
        w.write_all(bytes).map_err(|e| e.to_string())?;
    }
    w.finish()
        .map(|c| c.into_inner())
        .map_err(|e| e.to_string())
}

fn version_doc(e: &Entry) -> Value {
    json!({ "version": e.version, "changelog": "" })
}

/// The stored files of a version.
fn files_doc(e: &Entry) -> Value {
    json!([{ "path": store::file_name(&e.path), "size": e.size }])
}

fn skill_doc(slug: &str, newest: &Entry) -> Value {
    let field = |k: &str| newest.metadata.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "slug": slug,
        "displayName": slug,
        "summary": field("description"),
        "tags": { "latest": newest.version },
    })
}

/// Default and largest page of the catalogue and the search.
const DEFAULT_LIMIT: usize = 200;
const MAX_LIMIT: usize = 1000;

/// A query parameter of a raw query string, percent-decoded.
/// Whether a skill matches a search text (case-insensitive substring of the
/// slug or the summary; an empty text matches everything).
fn matches(slug: &str, newest: &Entry, q: &str) -> bool {
    let q = q.trim().to_lowercase();
    q.is_empty()
        || slug.to_lowercase().contains(&q)
        || newest
            .metadata
            .get("description")
            .and_then(Value::as_str)
            .is_some_and(|d| d.to_lowercase().contains(&q))
}

/// The catalogue (`List`) or search (`Search`) document over every skill
/// (versions newest first), given the request's raw query string.
pub fn catalogue(
    route: &Route,
    skills: &std::collections::BTreeMap<String, Vec<Entry>>,
    query: Option<&str>,
) -> Option<Value> {
    let limit = query_param(query, "limit")
        .and_then(|l| l.parse::<usize>().ok())
        .filter(|l| *l > 0)
        .unwrap_or(DEFAULT_LIMIT)
        .min(MAX_LIMIT);
    let newest = skills
        .iter()
        .filter_map(|(slug, versions)| versions.first().map(|e| (slug, e)));
    match route {
        Route::List => {
            let items: Vec<Value> = newest
                .take(limit)
                .map(|(slug, e)| {
                    let mut doc = skill_doc(slug, e);
                    doc["latestVersion"] = version_doc(e);
                    doc
                })
                .collect();
            Some(json!({ "items": items, "nextCursor": Value::Null }))
        }
        Route::Search => {
            let q = query_param(query, "q").unwrap_or_default();
            let offset = query_param(query, "offset")
                .and_then(|o| o.parse::<usize>().ok())
                .unwrap_or(0);
            let hits: Vec<(&String, &Entry)> =
                newest.filter(|(slug, e)| matches(slug, e, &q)).collect();
            let results: Vec<Value> = hits
                .iter()
                .skip(offset)
                .take(limit)
                .map(|(slug, e)| {
                    let field = |k: &str| e.metadata.get(k).cloned().unwrap_or(Value::Null);
                    // The documented row (name/version/description/author/tags)
                    // plus the ClawHub keys (slug/summary) other clients read.
                    json!({
                        "name": slug,
                        "slug": slug,
                        "version": e.version,
                        "description": field("description"),
                        "summary": field("description"),
                        "author": field("author"),
                        "tags": e.metadata.get("tags").cloned().unwrap_or_else(|| json!([])),
                    })
                })
                .collect();
            Some(json!({
                "results": results,
                "total": hits.len(),
                "offset": offset,
                "limit": limit,
            }))
        }
        _ => None,
    }
}

/// The document a route answers from the skill's versions (newest first).
pub fn document(route: &Route, versions: &[Entry]) -> Option<Value> {
    match route {
        Route::List | Route::Search => None,
        Route::Versions(_) => Some(json!({
            "items": versions.iter().map(version_doc).collect::<Vec<_>>(),
            "nextCursor": Value::Null,
        })),
        Route::Skill(slug) => {
            let newest = versions.first()?;
            Some(json!({
                "skill": skill_doc(slug, newest),
                "latestVersion": version_doc(newest),
            }))
        }
        Route::Version(slug, v) => {
            let e = versions.iter().find(|e| &e.version == v)?;
            Some(json!({
                "skill": skill_doc(slug, versions.first().unwrap_or(e)),
                "version": version_doc(e),
                "files": files_doc(e),
            }))
        }
        _ => None,
    }
}

/// The skills API of a repository; `Err` hands anything else on.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "skills")
    else {
        return Err(Box::new(request));
    };
    let decoded = urlencoding::decode(rest)
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let Some(route) = route(request.method(), &decoded) else {
        return Err(Box::new(request));
    };
    Ok(answer(state, &repo, route, request)
        .await
        .unwrap_or_else(|resp| resp))
}

fn not_found(what: String) -> Response {
    ArtifactoryError::not_found(what).into_response()
}

async fn answer(
    state: &SharedState,
    repo: &FmtRepo,
    route: Route,
    request: Request,
) -> Result<Response, Response> {
    let headers = request.headers().clone();
    let query = request.uri().query().map(str::to_string);
    let q = |k: &str| query_param(query.as_deref(), k).filter(|v| !v.is_empty());
    match route {
        Route::Publish => return publish(state, repo, request).await,
        Route::Discovery => {
            let af = urls::Bases::of_request(&headers, request.uri()).af;
            crate::compat::formats::lang::readable(&headers, &repo.key).await?;
            let base = format!("{af}/api/skills/{}", repo.key);
            return Ok(axum::Json(discovery_doc(&base)).into_response());
        }
        Route::Search | Route::List => {
            let skills =
                chef::by_name(chef::readable_entries(state, &headers, repo, FORMAT, None).await?);
            let doc = if route == Route::List {
                list_doc(&skills)
            } else {
                let offset = q("offset").and_then(|o| o.parse().ok()).unwrap_or(0);
                let limit = q("limit")
                    .and_then(|l| l.parse().ok())
                    .filter(|l| *l > 0)
                    .unwrap_or(SEARCH_LIMIT);
                search_doc(&skills, &q("q").unwrap_or_default(), offset, limit)
            };
            return Ok(axum::Json(doc).into_response());
        }
        _ => {}
    }
    let slug = match &route {
        Route::Skill(s) | Route::Versions(s) | Route::Version(s, _) | Route::File(s) => s.clone(),
        _ => q("slug").ok_or_else(|| {
            ArtifactoryError::bad_request("The slug parameter is required").into_response()
        })?,
    };
    if route == Route::Resolve && q("hash").is_none() {
        return Err(
            ArtifactoryError::bad_request("The hash parameter is required").into_response(),
        );
    }
    let entries = chef::readable_entries(state, &headers, repo, FORMAT, Some(&slug)).await?;
    let mut by_name = chef::by_name(entries);
    let versions = by_name.remove(&slug).unwrap_or_default();
    let newest = versions
        .first()
        .ok_or_else(|| not_found(format!("Skill {slug} not found")))?;
    let pick = |v: Option<String>| -> Result<&Entry, Response> {
        match v {
            None => Ok(newest),
            Some(v) => versions
                .iter()
                .find(|e| e.version == v)
                .ok_or_else(|| not_found(format!("Skill {slug} version {v} not found"))),
        }
    };
    match route {
        Route::File(_) | Route::Download => {
            let e = pick(q("version"))?;
            if let Some(path) = q("path") {
                if path.trim_start_matches('/') != store::file_name(&e.path) {
                    return Err(not_found(format!(
                        "File {path} not found in {slug} {}",
                        e.version
                    )));
                }
            }
            Ok(stored(request, &content_uri(&e.key, &e.path)).await)
        }
        Route::Resolve => {
            let hash = q("hash").unwrap_or_default().to_ascii_lowercase();
            let matched = versions.iter().find(|e| {
                e.metadata.get("fingerprint").and_then(Value::as_str) == Some(hash.as_str())
            });
            Ok(axum::Json(json!({
                "slug": slug,
                "match": matched.map(version_doc),
                "latestVersion": version_doc(newest),
            }))
            .into_response())
        }
        other => document(&other, &versions)
            .map(|doc| axum::Json(doc).into_response())
            .ok_or_else(|| not_found(format!("Skill {slug} not found"))),
    }
}

/// `POST api/v1/skills`: validate, pack, deploy, fingerprint.
async fn publish(
    state: &SharedState,
    repo: &FmtRepo,
    request: Request,
) -> Result<Response, Response> {
    let multipart = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.to_ascii_lowercase().starts_with("multipart/form-data"));
    if !multipart {
        return Err(ArtifactoryError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "A skill publish is a multipart/form-data form",
        )
        .into_response());
    }
    let headers: HeaderMap = request.headers().clone();
    let form = upload_form(request, MAX_PUBLISH).await?;
    let publish =
        publish_form(form).map_err(|m| ArtifactoryError::bad_request(m).into_response())?;
    let fingerprint = fingerprint(&publish.files);
    let files = publish.files;
    let zip = tokio::task::spawn_blocking(move || pack(&files))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r)
        .map_err(|e| ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response())?;
    let (slug, version) = (&publish.slug, &publish.version);
    let path = format!("{slug}/{version}/{slug}-{version}.zip");
    let size = zip.len();
    deploy_bytes(&headers, &repo.key, &path, Bytes::from(zip)).await?;
    let mut all = props::get(state, repo.id, &path).await.unwrap_or_default();
    all.retain(|(k, _)| k != "skill.fingerprint");
    all.push(("skill.fingerprint".into(), vec![fingerprint]));
    for (prop, field) in [
        ("skill.displayName", "displayName"),
        ("skill.summary", "summary"),
        ("skill.changelog", "changelog"),
    ] {
        if let Some(v) = publish.payload.get(field).and_then(Value::as_str) {
            all.retain(|(k, _)| k != prop);
            all.push((prop.into(), vec![v.to_string()]));
        }
    }
    if let Err(e) = props::set(state, &repo.key, &path, &all).await {
        tracing::warn!(error = %e, key = %repo.key, path, "Skill properties not set");
    }
    Ok((
        StatusCode::CREATED,
        axum::Json(json!({
            "repo": repo.key,
            "path": format!("/{path}"),
            "uri": format!("/{}/{path}", repo.key),
            "size": size.to_string(),
        })),
    )
        .into_response())
}

// ------------------------------------------------------------------- index ----

async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<(), String> {
    let path = path.trim_start_matches('/');
    if !chef::hosted(&repo.rclass) {
        return Ok(());
    }
    let Some((slug, version)) = coordinates(path) else {
        return Ok(());
    };
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(());
    };
    let sha256 = crate::services::artifact_service::ArtifactService::calculate_sha256(&bytes);
    let md = tokio::task::spawn_blocking(move || skill_md(&bytes))
        .await
        .map_err(|e| e.to_string())?;
    let outcome = index(&slug, &version, md.as_deref(), &sha256);
    if let Indexed::Skill(doc) = &outcome {
        store::register(state, repo.id, path, &slug, &version, FORMAT, doc).await?;
    }
    let mut all = props::get(state, repo.id, path).await?;
    all.retain(|(k, _)| !PROPERTY_KEYS.contains(&k.as_str()));
    all.extend(properties(&outcome));
    props::set(state, &repo.key, path, &all).await
}

/// Hooks of `skills` repositories.
pub struct SkillsHooks;

#[async_trait]
impl FormatHooks for SkillsHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Skill not indexed");
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    pub(crate) fn zip_of(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    const MD: &str =
        "---\nname: fcskill\ndescription: entrepot skill\nauthor: ep\ntags: [alpha, beta]\n---\n# x\n";

    #[test]
    fn coordinates_follow_the_layout() {
        assert_eq!(
            coordinates("fcskill/1.0.0/fcskill-1.0.0.zip"),
            Some(("fcskill".into(), "1.0.0".into()))
        );
        assert_eq!(coordinates("/a/2/a-2.zip"), Some(("a".into(), "2".into())));
        assert_eq!(coordinates("a/2/b-2.zip"), None);
        assert_eq!(coordinates("a/2/x/a-2.zip"), None);
        assert_eq!(coordinates("a/a-2.zip"), None);
    }

    #[test]
    fn frontmatter_is_parsed() {
        let fm = frontmatter(MD).unwrap();
        assert_eq!(fm["name"], "fcskill");
        assert_eq!(fm["tags"], json!(["alpha", "beta"]));
        assert_eq!(
            frontmatter("---\r\nname: a\r\n---\r\n").unwrap()["name"],
            "a"
        );
        assert_eq!(frontmatter("---\nname: a\n").unwrap()["name"], "a");
        assert_eq!(frontmatter("# no frontmatter"), None);
        assert_eq!(frontmatter("---\n- a list\n---\n"), None);
    }

    #[test]
    fn skill_md_is_found_at_the_root_or_one_folder_down() {
        assert_eq!(skill_md(&zip_of(&[("SKILL.md", MD)])).as_deref(), Some(MD));
        assert_eq!(
            skill_md(&zip_of(&[("x/README", "r"), ("x/SKILL.md", "nested")])).as_deref(),
            Some("nested")
        );
        assert_eq!(skill_md(&zip_of(&[("a/b/SKILL.md", MD)])), None);
        assert_eq!(skill_md(b"not a zip"), None);
    }

    #[test]
    fn indexing_outcomes_and_properties() {
        let ok = index("fcskill", "1.0.0", Some(MD), "abc");
        let Indexed::Skill(doc) = &ok else {
            panic!("{ok:?}")
        };
        assert_eq!(doc["author"], "ep");
        let p = properties(&ok);
        let get = |k: &str| p.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("skill.name"), Some(vec!["fcskill".into()]));
        assert_eq!(get("skill.version"), Some(vec!["1.0.0".into()]));
        assert_eq!(
            get("skill.description"),
            Some(vec!["entrepot skill".into()])
        );
        assert_eq!(get("skill.tags"), Some(vec!["alpha".into(), "beta".into()]));
        assert_eq!(get("skill.fingerprint"), Some(vec!["abc".into()]));

        let other = properties(&index("other", "1.0.0", Some(MD), "abc"));
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].0, "skill.indexingFailureReason");
        assert!(other[0].1[0].contains("does not match path"));
        assert!(matches!(index("a", "1", None, ""), Indexed::Failed(_)));
        assert!(matches!(index("a", "1", Some("x"), ""), Indexed::Failed(_)));
        assert!(matches!(
            index("a", "1", Some("---\ndescription: d\n---\n"), ""),
            Indexed::Failed(_)
        ));
        let structured = "---\nname: a\nauthor: {name: Ann}\ntags: 'x, y'\n---\n";
        let Indexed::Skill(doc) = index("a", "1", Some(structured), "") else {
            panic!()
        };
        assert_eq!(doc["author"], "Ann");
        assert_eq!(doc["tags"], json!(["x", "y"]));
    }

    fn entry(v: &str) -> Entry {
        Entry {
            key: "k".into(),
            path: format!("s/{v}/s-{v}.zip"),
            name: "s".into(),
            version: v.into(),
            size: 1,
            metadata: json!({"description": "d"}),
        }
    }

    #[test]
    fn routes_and_documents() {
        let g = Method::GET;
        assert_eq!(
            route(&g, "api/v1/skills/s/versions"),
            Some(Route::Versions("s".into()))
        );
        assert_eq!(route(&g, "api/v1/skills/s"), Some(Route::Skill("s".into())));
        assert_eq!(
            route(&Method::HEAD, "/api/v1/skills/s/versions/1.0.0"),
            Some(Route::Version("s".into(), "1.0.0".into()))
        );
        // The bare collection is the list (CLOUD-053); an empty slug is no route.
        assert_eq!(route(&g, "api/v1/skills/"), Some(Route::List));
        assert_eq!(route(&g, "api/v1/skills"), Some(Route::List));
        assert_eq!(route(&g, "/api/v1/search"), Some(Route::Search));
        assert_eq!(route(&g, "api/v1/skills//versions"), None);
        assert_eq!(route(&g, "s/1/s-1.zip"), None);
        assert_eq!(route(&Method::PUT, "api/v1/skills/s"), None);

        let versions = chef::by_name(vec![entry("1.2.0"), entry("1.10.0"), entry("1.0.0")])
            .remove("s")
            .unwrap();
        let list = document(&Route::Versions("s".into()), &versions).unwrap();
        assert_eq!(list["items"][0]["version"], "1.10.0");
        assert_eq!(list["items"].as_array().unwrap().len(), 3);
        assert!(list["nextCursor"].is_null());
        let skill = document(&Route::Skill("s".into()), &versions).unwrap();
        assert_eq!(skill["latestVersion"]["version"], "1.10.0");
        assert_eq!(skill["skill"]["summary"], "d");
        let one = document(&Route::Version("s".into(), "1.2.0".into()), &versions).unwrap();
        assert_eq!(one["version"]["version"], "1.2.0");
        assert_eq!(
            document(&Route::Version("s".into(), "9".into()), &versions),
            None
        );
        assert_eq!(document(&Route::Skill("s".into()), &[]), None);
    }

    fn named(name: &str, v: &str, description: &str) -> Entry {
        Entry {
            name: name.into(),
            metadata: json!({ "description": description }),
            ..entry(v)
        }
    }

    #[test]
    fn catalogue_lists_and_searches_the_newest_versions() {
        let skills = chef::by_name(vec![
            named("alpha", "1.0.0", "Formats code"),
            named("alpha", "1.2.0", "Formats code"),
            named("beta", "0.1.0", "Writes TESTS"),
        ]);
        let list = catalogue(
            &Route::List,
            &skills,
            Some("limit=200&cursor=&sort=updated"),
        )
        .unwrap();
        let items = list["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["slug"], "alpha");
        assert_eq!(items[0]["summary"], "Formats code");
        assert_eq!(items[0]["latestVersion"]["version"], "1.2.0");
        assert!(list["nextCursor"].is_null());
        let one = catalogue(&Route::List, &skills, Some("limit=1")).unwrap();
        assert_eq!(one["items"].as_array().unwrap().len(), 1);

        let hits = |q: &str| {
            catalogue(&Route::Search, &skills, Some(q)).unwrap()["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["slug"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(hits("q=alp&limit=50"), ["alpha"]);
        assert_eq!(hits("q=tests"), ["beta"]);
        assert_eq!(hits("q=writes+tests"), ["beta"]);
        assert_eq!(hits("q=%41LPHA"), ["alpha"]);
        assert_eq!(hits("q="), ["alpha", "beta"]);
        assert!(hits("q=zzz").is_empty());
        let page = catalogue(&Route::Search, &skills, Some("q=&offset=1&limit=5")).unwrap();
        assert_eq!(page["total"], 2);
        assert_eq!(page["offset"], 1);
        assert_eq!(page["limit"], 5);
        assert_eq!(page["results"][0]["name"], "beta");
        assert!(page["results"][0]["tags"].is_array());
        let r = &catalogue(&Route::Search, &skills, Some("q=alpha")).unwrap()["results"][0];
        assert_eq!(r["version"], "1.2.0");
        assert_eq!(r["summary"], "Formats code");
        assert_eq!(r["name"], "alpha");
        assert_eq!(r["description"], "Formats code");
        assert_eq!(catalogue(&Route::Skill("a".into()), &skills, None), None);
        assert_eq!(document(&Route::List, &[]), None);
    }
}
