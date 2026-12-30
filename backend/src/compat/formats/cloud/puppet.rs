//! Puppet Forge v3 (plan C7) under `$AF/api/puppet/<key>/...`.
//!
//! The native `handlers::puppet` answers `v3/releases?module=`, the release
//! document of a hosted repository and `v3/files/<file>` (hosted, remote and
//! virtual), all for modules published through its multipart upload. The
//! original also answers for modules deployed by path and lists them, which
//! is what r10k and librarian-puppet call:
//!
//! - **Indexing:** any `.tar.gz`/`.tgz` stored in a hosted puppet repository
//!   (path `PUT`, copy/move) is read for its `metadata.json`
//!   ([`PuppetHooks`]); the row gets the module slug (`<owner>-<name>`) and
//!   version, the native `puppet` metadata (so the native routes serve it)
//!   and the `puppet.name`/`puppet.version` properties.
//! - **Read API:** `v3/modules` (paged, `owner`/`query` filters) and
//!   `v3/modules/<owner>-<name>` for hosted and virtual repositories, and
//!   `v3/releases/<owner>-<name>-<version>` for virtual ones, from the
//!   readable hosted members. Everything else stays native.

use async_trait::async_trait;
use axum::extract::Request;
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::chef::{self, query_param, Entry};
use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};

/// Default and largest page of `v3/modules` (the Forge's).
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;

/// The coordinates of a module release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub owner: String,
    pub name: String,
    pub version: String,
}

impl Module {
    /// `<owner>-<name>`.
    pub fn slug(&self) -> String {
        format!("{}-{}", self.owner, self.name)
    }
}

fn word_ok(w: &str) -> bool {
    !w.is_empty()
        && w.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

/// `(owner, name)` of a module slug `<owner>-<name>` or `<owner>/<name>`.
pub fn split_slug(slug: &str) -> Option<(String, String)> {
    let (owner, name) = slug.split_once(['-', '/'])?;
    (word_ok(owner) && !name.is_empty() && name.split('-').all(word_ok))
        .then(|| (owner.to_string(), name.to_string()))
}

/// `(module slug, version)` of a release slug `<owner>-<name>-<version>`.
pub fn split_release(slug: &str) -> Option<(String, String)> {
    let (module, version) = slug.rsplit_once('-')?;
    let (owner, name) = split_slug(module)?;
    version
        .starts_with(|c: char| c.is_ascii_digit())
        .then(|| (format!("{owner}-{name}"), version.to_string()))
}

fn module_of(slug: &str, version: &str) -> Option<Module> {
    let (owner, name) = split_slug(slug)?;
    let version_ok = version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
    version_ok.then(|| Module {
        owner,
        name,
        version: version.to_string(),
    })
}

/// The release a `metadata.json` declares (`name` is `owner-name` or
/// `owner/name`).
pub fn metadata_module(metadata: &Value) -> Option<Module> {
    let field = |k: &str| metadata.get(k).and_then(Value::as_str);
    module_of(field("name")?, field("version")?)
}

/// The release a file name `<owner>-<name>-<version>.tar.gz` names.
pub fn file_name_module(file: &str) -> Option<Module> {
    let c = chef::from_file_name(file)?;
    module_of(&c.name, &c.version)
}

/// The `puppet.*` properties of a release.
pub fn properties(m: &Module) -> Properties {
    vec![
        ("puppet.name".into(), vec![m.slug()]),
        ("puppet.version".into(), vec![m.version.clone()]),
    ]
}

/// The artifact metadata the native handler stores for a release.
pub fn stored_metadata(m: &Module, file: &str, module_json: Value) -> Value {
    json!({
        "owner": m.owner,
        "module_name": m.name,
        "version": m.version,
        "filename": file,
        "module_json": module_json,
    })
}

// --------------------------------------------------------------- documents ----

/// `(owner, name)` of an indexed release.
fn owner_name(e: &Entry) -> (String, String) {
    let field = |k: &str| e.metadata.get(k).and_then(Value::as_str).map(String::from);
    match (field("owner"), field("module_name")) {
        (Some(o), Some(n)) => (o, n),
        _ => split_slug(&e.name).unwrap_or_else(|| (e.name.clone(), String::new())),
    }
}

fn owner_doc(owner: &str) -> Value {
    json!({ "uri": format!("/v3/users/{owner}"), "slug": owner, "username": owner, "gravatar_id": null })
}

fn file_uri(e: &Entry) -> String {
    let file = proxy_helpers::advertised_download_filename(
        &e.path,
        &format!("{}-{}.tar.gz", e.name, e.version),
    );
    format!("/v3/files/{file}")
}

/// The Forge `metadata` of a release: its `metadata.json` with the
/// coordinates pinned.
fn release_metadata(e: &Entry) -> Value {
    let mut meta = e
        .metadata
        .get("module_json")
        .filter(|m| m.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    meta["name"] = json!(e.name);
    meta["version"] = json!(e.version);
    if !meta.get("dependencies").is_some_and(Value::is_array) {
        meta["dependencies"] = json!([]);
    }
    meta
}

/// A release in the abbreviated shape of a module's `releases`.
fn release_short(e: &Entry) -> Value {
    let slug = format!("{}-{}", e.name, e.version);
    json!({
        "uri": format!("/v3/releases/{slug}"),
        "slug": slug,
        "version": e.version,
        "file_uri": file_uri(e),
        "file_size": e.size,
        "supported": false,
    })
}

/// The release document (`v3/releases/<slug>`, a module's `current_release`).
pub fn release_doc(e: &Entry) -> Value {
    let (owner, name) = owner_name(e);
    let mut doc = release_short(e);
    doc["module"] = json!({
        "uri": format!("/v3/modules/{}", e.name),
        "slug": e.name,
        "name": name,
        "deprecated_at": null,
        "owner": owner_doc(&owner),
    });
    doc["metadata"] = release_metadata(e);
    doc["tags"] = json!([]);
    doc["pdk"] = json!(false);
    doc["downloads"] = json!(0);
    doc["deleted_at"] = Value::Null;
    doc
}

/// The module document (versions newest first).
pub fn module_doc(versions: &[Entry]) -> Value {
    let latest = &versions[0];
    let (owner, name) = owner_name(latest);
    let meta = release_metadata(latest);
    json!({
        "uri": format!("/v3/modules/{}", latest.name),
        "slug": latest.name,
        "name": name,
        "downloads": 0,
        "deprecated_at": null,
        "deprecated_for": null,
        "superseded_by": null,
        "endorsement": null,
        "module_group": "base",
        "premium": false,
        "owner": owner_doc(&owner),
        "current_release": release_doc(latest),
        "releases": versions.iter().map(release_short).collect::<Vec<_>>(),
        "homepage_url": meta.get("project_page").cloned().unwrap_or(Value::Null),
        "issues_url": meta.get("issues_url").cloned().unwrap_or(Value::Null),
    })
}

/// The `v3/modules` query.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ListQuery {
    pub limit: usize,
    pub offset: usize,
    pub owner: Option<String>,
    pub query: Option<String>,
}

impl ListQuery {
    pub fn parse(query: Option<&str>) -> Self {
        let num = |k: &str| query_param(query, k).and_then(|s| s.parse::<usize>().ok());
        Self {
            limit: num("limit").unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
            offset: num("offset").unwrap_or(0),
            owner: query_param(query, "owner").filter(|s| !s.is_empty()),
            query: query_param(query, "query").filter(|s| !s.is_empty()),
        }
    }

    fn page(&self, offset: usize) -> String {
        let mut uri = format!("/v3/modules?limit={}&offset={offset}", self.limit);
        for (k, v) in [("owner", &self.owner), ("query", &self.query)] {
            if let Some(v) = v {
                uri.push_str(&format!("&{k}={}", urlencoding::encode(v)));
            }
        }
        uri
    }
}

/// `{pagination, results}` of the modules matching `q`.
pub fn list_doc(modules: &[Vec<Entry>], q: &ListQuery) -> Value {
    let matching: Vec<&Vec<Entry>> = modules
        .iter()
        .filter(|v| {
            let (owner, _) = owner_name(&v[0]);
            q.owner
                .as_ref()
                .is_none_or(|o| o.eq_ignore_ascii_case(&owner))
                && q.query
                    .as_ref()
                    .is_none_or(|s| v[0].name.to_lowercase().contains(&s.to_lowercase()))
        })
        .collect();
    let total = matching.len();
    let results: Vec<Value> = matching
        .iter()
        .skip(q.offset)
        .take(q.limit)
        .map(|v| module_doc(v))
        .collect();
    json!({
        "pagination": {
            "limit": q.limit,
            "offset": q.offset,
            "first": q.page(0),
            "previous": (q.offset > 0).then(|| q.page(q.offset.saturating_sub(q.limit))),
            "current": q.page(q.offset),
            "next": (q.offset + q.limit < total).then(|| q.page(q.offset + q.limit)),
            "total": total,
        },
        "results": results,
    })
}

/// Entries grouped by module slug (first member wins per version), versions
/// newest first.
pub fn by_module(entries: Vec<Entry>) -> Vec<Vec<Entry>> {
    chef::by_name(entries).into_values().collect()
}

// ------------------------------------------------------------------- routes ----

/// A request answered here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    List,
    Module(String),
    Release(String, String),
}

/// The route of `rest` (decoded, below the key) for a repository of class
/// `rclass`; `None` for the native handler.
pub fn route(method: &Method, rclass: &str, rest: &str) -> Option<Route> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let hosted = matches!(rclass, "local" | "federated");
    if !hosted && rclass != "virtual" {
        return None;
    }
    let parts: Vec<&str> = rest.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        ["v3", "modules"] => Some(Route::List),
        ["v3", "modules", slug] => {
            let (owner, name) = split_slug(slug)?;
            Some(Route::Module(format!("{owner}-{name}")))
        }
        ["v3", "releases", slug] if !hosted => {
            split_release(slug).map(|(m, v)| Route::Release(m, v))
        }
        _ => None,
    }
}

/// The Forge API of a hosted or virtual puppet repository; `Err` hands
/// anything else to the native handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "puppet")
    else {
        return Err(Box::new(request));
    };
    let decoded = urlencoding::decode(rest)
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let Some(route) = route(request.method(), &repo.rclass, &decoded) else {
        return Err(Box::new(request));
    };
    let headers = request.headers().clone();
    let query = request.uri().query().map(str::to_string);
    drop(request);
    Ok(answer(state, &repo, route, &headers, query.as_deref())
        .await
        .unwrap_or_else(|resp| resp))
}

async fn answer(
    state: &SharedState,
    repo: &FmtRepo,
    route: Route,
    headers: &HeaderMap,
    query: Option<&str>,
) -> Result<Response, Response> {
    let name = match &route {
        Route::Module(m) | Route::Release(m, _) => Some(m.as_str()),
        Route::List => None,
    };
    let modules = by_module(chef::readable_entries(state, headers, repo, "puppet", name).await?);
    let not_found = |what: String| ArtifactoryError::not_found(&what).into_response();
    let doc = match route {
        Route::List => list_doc(&modules, &ListQuery::parse(query)),
        Route::Module(m) => module_doc(
            modules
                .first()
                .ok_or_else(|| not_found(format!("Module {m} not found")))?,
        ),
        Route::Release(m, v) => release_doc(
            modules
                .iter()
                .flatten()
                .find(|e| e.version == v)
                .ok_or_else(|| not_found(format!("Release {m}-{v} not found")))?,
        ),
    };
    Ok(axum::Json(doc).into_response())
}

// ------------------------------------------------------------------- index ----

/// Register the module release stored at `path` and set its properties.
/// `Ok(false)` for anything that is not a module archive.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    if !matches!(repo.rclass.as_str(), "local" | "federated") || !chef::is_archive(path) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let document = tokio::task::spawn_blocking(move || chef::metadata(&bytes))
        .await
        .map_err(|e| e.to_string())?;
    let file = store::file_name(path);
    let Some(module) = document
        .as_ref()
        .and_then(metadata_module)
        .or_else(|| file_name_module(file))
    else {
        return Ok(false);
    };
    let document = document.unwrap_or_else(|| json!({}));
    store::register(
        state,
        repo.id,
        path,
        &module.slug(),
        &module.version,
        "puppet",
        &stored_metadata(&module, file, document),
    )
    .await?;
    props::set(state, &repo.key, path, &properties(&module)).await?;
    Ok(true)
}

/// Hooks of `puppet` repositories.
pub struct PuppetHooks;

#[async_trait]
impl FormatHooks for PuppetHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Puppet module not indexed");
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn m(o: &str, n: &str, v: &str) -> Module {
        Module {
            owner: o.into(),
            name: n.into(),
            version: v.into(),
        }
    }

    fn entry(key: &str, slug: &str, v: &str) -> Entry {
        let (o, n) = split_slug(slug).unwrap();
        Entry {
            key: key.into(),
            path: format!("{o}/{n}/{slug}-{v}.tar.gz"),
            name: slug.into(),
            version: v.into(),
            size: 7,
            metadata: stored_metadata(
                &m(&o, &n, v),
                &format!("{slug}-{v}.tar.gz"),
                json!({"name": slug, "version": v, "summary": "s",
                    "project_page": "https://p", "dependencies": "bad"}),
            ),
        }
    }

    #[test]
    fn slugs_and_coordinates() {
        assert_eq!(
            split_slug("fcuser-fcmod"),
            Some(("fcuser".into(), "fcmod".into()))
        );
        assert_eq!(
            split_slug("fcuser/fcmod"),
            Some(("fcuser".into(), "fcmod".into()))
        );
        assert_eq!(split_slug("a-b-c"), Some(("a".into(), "b-c".into())));
        assert_eq!(split_slug("nohyphen"), None);
        assert_eq!(split_slug("-x"), None);
        assert_eq!(split_slug("a-"), None);
        assert_eq!(
            split_release("fcuser-fcmod-1.0.0"),
            Some(("fcuser-fcmod".into(), "1.0.0".into()))
        );
        assert_eq!(split_release("fcuser-fcmod"), None);
        assert_eq!(split_release("fcuser-1.0.0"), None);
        assert_eq!(
            metadata_module(&json!({"name": "fcuser/fcmod", "version": "1.0.0"})),
            Some(m("fcuser", "fcmod", "1.0.0"))
        );
        assert_eq!(
            metadata_module(&json!({"name": "fcmod", "version": "1"})),
            None
        );
        assert_eq!(
            metadata_module(&json!({"name": "a-b", "version": "x"})),
            None
        );
        assert_eq!(
            file_name_module("fcuser-fcmod-1.0.0.tar.gz"),
            Some(m("fcuser", "fcmod", "1.0.0"))
        );
        assert_eq!(file_name_module("fcmod-1.0.0.tar.gz"), None);
        let p = properties(&m("a", "b", "1.0"));
        assert_eq!(p[0], ("puppet.name".into(), vec!["a-b".into()]));
        assert_eq!(p[1], ("puppet.version".into(), vec!["1.0".into()]));
    }

    #[test]
    fn routes() {
        let g = Method::GET;
        assert_eq!(route(&g, "local", "v3/modules"), Some(Route::List));
        assert_eq!(route(&g, "virtual", "/v3/modules/"), Some(Route::List));
        assert_eq!(
            route(&g, "local", "v3/modules/a/b"),
            None,
            "three segments are not a module"
        );
        assert_eq!(
            route(&Method::HEAD, "federated", "v3/modules/a-b"),
            Some(Route::Module("a-b".into()))
        );
        assert_eq!(
            route(&g, "virtual", "v3/releases/a-b-1.0.0"),
            Some(Route::Release("a-b".into(), "1.0.0".into()))
        );
        assert_eq!(route(&g, "local", "v3/releases/a-b-1.0.0"), None);
        assert_eq!(route(&g, "local", "v3/releases"), None);
        assert_eq!(route(&g, "local", "v3/files/a-b-1.0.0.tar.gz"), None);
        assert_eq!(route(&g, "remote", "v3/modules"), None);
        assert_eq!(route(&Method::POST, "local", "v3/modules"), None);
        assert_eq!(route(&g, "local", "v3/modules/nohyphen"), None);
    }

    #[test]
    fn list_query_parses_and_pages() {
        let q = ListQuery::parse(Some("limit=500&offset=3&owner=fc&query=a+b"));
        assert_eq!(q.limit, MAX_LIMIT);
        assert_eq!(q.offset, 3);
        assert_eq!(q.owner.as_deref(), Some("fc"));
        assert_eq!(
            q.page(0),
            "/v3/modules?limit=100&offset=0&owner=fc&query=a%20b"
        );
        let d = ListQuery::parse(None);
        assert_eq!(
            (d.limit, d.offset, d.owner, d.query),
            (DEFAULT_LIMIT, 0, None, None)
        );
    }

    #[test]
    fn documents() {
        let modules = by_module(vec![
            entry("k", "fcuser-fcmod", "1.0.0"),
            entry("k", "fcuser-fcmod", "1.10.0"),
            entry("m", "fcuser-fcmod", "1.0.0"),
            entry("k", "other-mod", "0.1.0"),
        ]);
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0].len(), 2);
        assert_eq!(modules[0][0].version, "1.10.0");

        let all = list_doc(&modules, &ListQuery::parse(None));
        assert_eq!(all["pagination"]["total"], 2);
        assert_eq!(all["pagination"]["next"], Value::Null);
        assert_eq!(all["results"][0]["slug"], "fcuser-fcmod");
        assert_eq!(all["results"][0]["owner"]["username"], "fcuser");
        assert_eq!(all["results"][0]["homepage_url"], "https://p");
        let page = list_doc(&modules, &ListQuery::parse(Some("limit=1")));
        assert_eq!(page["results"].as_array().unwrap().len(), 1);
        assert_eq!(page["pagination"]["next"], "/v3/modules?limit=1&offset=1");
        let second = list_doc(&modules, &ListQuery::parse(Some("limit=1&offset=1")));
        assert_eq!(second["results"][0]["slug"], "other-mod");
        assert_eq!(
            second["pagination"]["previous"],
            "/v3/modules?limit=1&offset=0"
        );
        let by_owner = list_doc(&modules, &ListQuery::parse(Some("owner=OTHER")));
        assert_eq!(by_owner["pagination"]["total"], 1);
        let by_text = list_doc(&modules, &ListQuery::parse(Some("query=fcmod")));
        assert_eq!(by_text["results"][0]["slug"], "fcuser-fcmod");

        let doc = module_doc(&modules[0]);
        assert_eq!(doc["current_release"]["version"], "1.10.0");
        assert_eq!(doc["releases"][1]["slug"], "fcuser-fcmod-1.0.0");
        assert_eq!(doc["name"], "fcmod");

        let r = release_doc(&modules[0][1]);
        assert_eq!(r["slug"], "fcuser-fcmod-1.0.0");
        assert_eq!(r["file_uri"], "/v3/files/fcuser-fcmod-1.0.0.tar.gz");
        assert_eq!(r["metadata"]["name"], "fcuser-fcmod");
        assert_eq!(r["metadata"]["summary"], "s");
        assert_eq!(r["metadata"]["dependencies"], json!([]));
        assert_eq!(r["module"]["owner"]["slug"], "fcuser");

        // A row without the native metadata falls back to the slug.
        let mut bare = entry("k", "a-b", "1.0");
        bare.metadata = json!({});
        assert_eq!(owner_name(&bare), ("a".into(), "b".into()));
        assert_eq!(release_doc(&bare)["metadata"]["version"], "1.0");
    }
}
