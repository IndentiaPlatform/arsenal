//! Bower registry (plan C8) under `$AF/api/bower/<key>/...`.
//!
//! The fork serves bower repositories as an npm flavour and has no bower
//! registry. The original answers the registry the bower client (with
//! `bower-art-resolver`) asks:
//!
//! - **Indexing:** any `.tar.gz`/`.tgz` stored in a hosted bower repository
//!   (path `PUT`, copy/move) is read for its `bower.json` ([`BowerHooks`]),
//!   falling back to the `<name>-<version>.tar.gz` file name; the row gets
//!   the package name and version (`bower` metadata) and the
//!   `bower.name`/`bower.version` properties.
//! - **Registry:** `packages/<name>` answers `{name, url: "art://<dir>/<name>"}`
//!   for the newest version (`404` for an unknown name), `packages` lists
//!   every package; a virtual answers from its readable hosted members.
//! - **Search:** `packages/search/<text>` lists `{name, url}` of the packages
//!   whose name contains the text; a remote proxies its
//!   `bowerRegistryUrl`'s search, each hit's git URL made an `art://`
//!   reference.
//! - **Git (remote):** `refs/<org>/<repo>`, `downloadBranch|downloadTag/<org>/<repo>/<ref>`
//!   and `binaries/<org>/<repo>.git/<ref>` are answered like the VCS API
//!   ([`super::vcs`]) against the remote's git host, archives cached under
//!   `<org>/<repo>/branches|tags/<ref>/`.
//! - **Download:** any other `GET`/`HEAD` below the key is the stored file
//!   at that path (remotes and virtuals resolve it like any item).
//!
//! `POST reindex` stays with [`super::super::reindex`].

use async_trait::async_trait;
use axum::extract::Request;
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::chef::{self, Cookbook, Entry};
use super::vcs;
use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::lang::{content_uri, readable, stored};

/// Default registry of a bower remote.
const DEFAULT_REGISTRY: &str = "https://registry.bower.io";

/// The package a `bower.json` declares; the version may come from the file
/// name (bower does not require one in `bower.json`).
pub fn package_of(document: Option<&Value>, file: &str) -> Option<Cookbook> {
    let from_file = chef::from_file_name(file);
    let field = |k: &str| {
        document
            .and_then(|d| d.get(k))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let name = field("name").or_else(|| from_file.as_ref().map(|c| c.name.clone()))?;
    let version = field("version").or_else(|| from_file.map(|c| c.version))?;
    Some(Cookbook { name, version })
}

/// The `bower.*` properties of a package.
pub fn properties(c: &Cookbook) -> Properties {
    vec![
        ("bower.name".into(), vec![c.name.clone()]),
        ("bower.version".into(), vec![c.version.clone()]),
    ]
}

/// The `art://` URL the registry hands out for a package stored at `path`:
/// `art://<folder>/<name>` (the name alone stands for a root-level file).
pub fn art_url(name: &str, path: &str) -> String {
    let folder = path
        .trim_matches('/')
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or(name);
    format!("art://{folder}/{name}")
}

/// The `art://` reference of a registry hit whose git URL is `url`
/// (`https://github.com/<org>/<repo>.git` → `art://<org>/<repo>`).
pub fn remote_art_url(name: &str, url: &str) -> String {
    let path = url
        .split_once("://")
        .map(|(_, r)| r.split_once('/').map(|(_, p)| p).unwrap_or(""))
        .or_else(|| url.split_once(':').map(|(_, p)| p))
        .unwrap_or("")
        .trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if path.is_empty() {
        format!("art://{name}")
    } else {
        format!("art://{path}")
    }
}

/// The search answer of a remote: every `{name, url}` hit of the upstream
/// registry with an `art://` URL.
pub fn remote_hits(upstream: &Value) -> Value {
    Value::Array(
        upstream
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|hit| {
                let name = hit.get("name").and_then(Value::as_str)?;
                let url = hit.get("url").and_then(Value::as_str).unwrap_or("");
                Some(json!({ "name": name, "url": remote_art_url(name, url) }))
            })
            .collect(),
    )
}

/// The registry document of a package (its newest version).
pub fn package_doc(newest: &Entry) -> Value {
    json!({ "name": newest.name, "url": art_url(&newest.name, &newest.path) })
}

// ------------------------------------------------------------------- routes ----

/// A request answered here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    List,
    Package(String),
    /// `packages/search/<text>`.
    Search(String),
    /// `refs/<org>/<repo>`.
    Refs(String, String),
    /// A source archive of `<org>/<repo>` at a ref: a branch, a tag, or
    /// (`binaries/`, `None`) whichever the ref is.
    Archive(Option<vcs::Kind>, String, String, String),
    File(String),
}

fn git_name(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains('\\')
}

/// The git routes of a remote (`rest` already trimmed).
fn git_route(rest: &str) -> Option<Route> {
    let (op, tail) = rest.split_once('/')?;
    let mut segs = tail.splitn(3, '/');
    let org = segs.next()?.to_string();
    let project = segs.next()?.to_string();
    let reference = segs.next().map(str::to_string);
    let project = if op == "binaries" {
        project.strip_suffix(".git")?.to_string()
    } else {
        project
    };
    if !git_name(&org) || !git_name(&project) {
        return None;
    }
    let reference = reference.filter(|r| r.split('/').all(git_name));
    match (op, reference) {
        ("refs", None) => Some(Route::Refs(org, project)),
        ("downloadBranch", Some(r)) => {
            Some(Route::Archive(Some(vcs::Kind::Branch), org, project, r))
        }
        ("downloadTag", Some(r)) => Some(Route::Archive(Some(vcs::Kind::Tag), org, project, r)),
        ("binaries", Some(r)) => Some(Route::Archive(None, org, project, r)),
        _ => None,
    }
}

/// The route of `rest` (decoded, below the key); `None` for anything else
/// (the reindex call, writes).
pub fn route(method: &Method, rest: &str) -> Option<Route> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let rest = rest.trim_matches('/');
    if let Some(text) = rest
        .strip_prefix("packages/search/")
        .filter(|t| !t.is_empty() && !t.contains('/'))
    {
        return Some(Route::Search(text.to_string()));
    }
    if let Some(git) = git_route(rest) {
        return Some(git);
    }
    match rest.split_once('/') {
        None if rest == "packages" => Some(Route::List),
        Some(("packages", name)) if !name.is_empty() && !name.contains('/') => {
            Some(Route::Package(name.to_string()))
        }
        _ if rest.is_empty() => None,
        _ => Some(Route::File(rest.to_string())),
    }
}

/// The bower API of a repository; `Err` hands anything else on.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "bower")
    else {
        return Err(Box::new(request));
    };
    let decoded = urlencoding::decode(rest)
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let Some(route) = route(request.method(), &decoded) else {
        return Err(Box::new(request));
    };
    let remote = repo.rclass == "remote";
    let route = match route {
        // The git routes are a remote's; elsewhere they are plain paths.
        Route::Refs(..) | Route::Archive(..) if !remote => {
            Route::File(decoded.trim_matches('/').to_string())
        }
        other => other,
    };
    if let Route::File(path) = &route {
        return Ok(stored(request, &content_uri(key, path)).await);
    }
    let headers = request.headers().clone();
    let query = request.uri().query().map(str::to_string);
    let is_head = request.method() == Method::HEAD;
    drop(request);
    match route {
        Route::Refs(org, project) => {
            let op = vcs::Op::Refs;
            return Ok(git(state, &repo, &headers, org, project, op, None, is_head).await);
        }
        Route::Archive(kind, org, project, reference) => {
            let kind = match kind {
                Some(k) => k,
                None if vcs::is_tag(state, &repo, &org, &project, &reference).await => {
                    vcs::Kind::Tag
                }
                None => vcs::Kind::Branch,
            };
            let op = vcs::Op::Archive(kind, reference);
            let q = query.as_deref();
            return Ok(git(state, &repo, &headers, org, project, op, q, is_head).await);
        }
        Route::Search(text) if remote => {
            return Ok(remote_search(state, &repo, &headers, &text)
                .await
                .unwrap_or_else(|resp| resp));
        }
        _ => {}
    }
    Ok(answer(state, &repo, route, &headers)
        .await
        .unwrap_or_else(|resp| resp))
}

/// A git call through the remote, answered by the VCS API.
#[allow(clippy::too_many_arguments)]
async fn git(
    state: &SharedState,
    repo: &FmtRepo,
    headers: &HeaderMap,
    org: String,
    project: String,
    op: vcs::Op,
    query: Option<&str>,
    is_head: bool,
) -> Response {
    if let Err(refused) = readable(headers, &repo.key).await {
        return refused;
    }
    let call = vcs::Call {
        key: repo.key.clone(),
        org,
        project,
        op,
    };
    vcs::answer(state, repo, call, query, is_head).await
}

/// The registry search of a remote, proxied to its `bowerRegistryUrl`.
async fn remote_search(
    state: &SharedState,
    repo: &FmtRepo,
    headers: &HeaderMap,
    text: &str,
) -> Result<Response, Response> {
    readable(headers, &repo.key).await?;
    let unavailable = || {
        ArtifactoryError::not_found(format!("Bower registry search for {text} failed"))
            .into_response()
    };
    let proxy = state.proxy_service.as_deref().ok_or_else(unavailable)?;
    let registry = repo
        .config
        .get("bowerRegistryUrl")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
        .unwrap_or(DEFAULT_REGISTRY)
        .trim_end_matches('/')
        .to_string();
    let url = format!("{registry}/packages/search/{}", urlencoding::encode(text));
    let (body, _, _) =
        proxy_helpers::proxy_fetch_uncached(proxy, repo.id, &repo.key, &registry, &url)
            .await
            .map_err(|_| unavailable())?;
    let upstream: Value = serde_json::from_slice(&body).map_err(|_| unavailable())?;
    Ok(axum::Json(remote_hits(&upstream)).into_response())
}

async fn answer(
    state: &SharedState,
    repo: &FmtRepo,
    route: Route,
    headers: &HeaderMap,
) -> Result<Response, Response> {
    let name = match &route {
        Route::Package(n) => Some(n.as_str()),
        _ => None,
    };
    let packages =
        chef::by_name(chef::readable_entries(state, headers, repo, "bower", name).await?);
    let doc = match route {
        Route::Package(n) => package_doc(
            packages
                .values()
                .next()
                .and_then(|v| v.first())
                .ok_or_else(|| {
                    ArtifactoryError::not_found(format!("Package {n} not found")).into_response()
                })?,
        ),
        Route::Search(text) => {
            let text = text.to_lowercase();
            Value::Array(
                packages
                    .iter()
                    .filter(|(n, _)| n.to_lowercase().contains(&text))
                    .filter_map(|(_, v)| v.first())
                    .map(package_doc)
                    .collect(),
            )
        }
        _ => Value::Array(
            packages
                .values()
                .filter_map(|v| v.first())
                .map(package_doc)
                .collect(),
        ),
    };
    Ok(axum::Json(doc).into_response())
}

// ------------------------------------------------------------------- index ----

/// Register the package stored at `path` and set its properties.
/// `Ok(false)` for anything that is not a package archive.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    if !chef::hosted(&repo.rclass) || !chef::is_archive(path) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let document = tokio::task::spawn_blocking(move || chef::archive_json(&bytes, "bower.json"))
        .await
        .map_err(|e| e.to_string())?;
    let Some(package) = package_of(document.as_ref(), store::file_name(path)) else {
        return Ok(false);
    };
    let document =
        document.unwrap_or_else(|| json!({ "name": package.name, "version": package.version }));
    store::register(
        state,
        repo.id,
        path,
        &package.name,
        &package.version,
        "bower",
        &document,
    )
    .await?;
    props::set(state, &repo.key, path, &properties(&package)).await?;
    Ok(true)
}

/// Hooks of `bower` repositories.
pub struct BowerHooks;

#[async_trait]
impl FormatHooks for BowerHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Bower package not indexed");
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn tgz(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (p, body) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, p, body.as_bytes()).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    fn entry(path: &str, n: &str, v: &str) -> Entry {
        Entry {
            key: "k".into(),
            path: path.into(),
            name: n.into(),
            version: v.into(),
            size: 1,
            metadata: json!({}),
        }
    }

    #[test]
    fn bower_json_is_read_from_the_archive() {
        let root = tgz(&[("bower.json", r#"{"name":"fcbow","version":"1.0.0"}"#)]);
        let doc = chef::archive_json(&root, "bower.json").unwrap();
        assert_eq!(doc["name"], "fcbow");
        let nested = tgz(&[("pkg/bower.json", r#"{"name":"x"}"#)]);
        assert_eq!(
            chef::archive_json(&nested, "bower.json").unwrap()["name"],
            "x"
        );
        let deep = tgz(&[("a/b/bower.json", r#"{"name":"x"}"#)]);
        assert_eq!(chef::archive_json(&deep, "bower.json"), None);
        assert_eq!(chef::archive_json(b"not gzip", "bower.json"), None);
    }

    #[test]
    fn package_coordinates() {
        let c = |n: &str, v: &str| Cookbook {
            name: n.into(),
            version: v.into(),
        };
        let doc = json!({"name": "fcbow", "version": "1.0.0"});
        assert_eq!(package_of(Some(&doc), "x.tgz"), Some(c("fcbow", "1.0.0")));
        let no_version = json!({"name": "fcbow"});
        assert_eq!(
            package_of(Some(&no_version), "fcbow-2.1.0.tar.gz"),
            Some(c("fcbow", "2.1.0"))
        );
        assert_eq!(package_of(Some(&no_version), "plain.tgz"), None);
        assert_eq!(
            package_of(None, "fcbow-1.0.0.tar.gz"),
            Some(c("fcbow", "1.0.0"))
        );
        assert_eq!(package_of(None, "plain.tgz"), None);
        let p = properties(&c("a", "1"));
        assert_eq!(p[0], ("bower.name".into(), vec!["a".into()]));
        assert_eq!(p[1], ("bower.version".into(), vec!["1".into()]));
    }

    #[test]
    fn art_urls_and_documents() {
        assert_eq!(
            art_url("fcbow", "fcbow/fcbow-1.0.0.tar.gz"),
            "art://fcbow/fcbow"
        );
        assert_eq!(art_url("fcbow", "a/b/fcbow-1.0.0.tgz"), "art://a/b/fcbow");
        assert_eq!(art_url("fcbow", "fcbow-1.0.0.tgz"), "art://fcbow/fcbow");
        let packages = chef::by_name(vec![
            entry("p/p-1.0.0.tgz", "p", "1.0.0"),
            entry("p/p-1.10.0.tgz", "p", "1.10.0"),
        ]);
        let doc = package_doc(&packages["p"][0]);
        assert_eq!(doc, json!({"name": "p", "url": "art://p/p"}));
    }

    #[test]
    fn remote_search_hits_get_art_urls() {
        assert_eq!(
            remote_art_url("jquery", "https://github.com/jquery/jquery-dist.git"),
            "art://jquery/jquery-dist"
        );
        assert_eq!(remote_art_url("x", "git@github.com:o/x.git"), "art://o/x");
        assert_eq!(remote_art_url("x", ""), "art://x");
        let hits = remote_hits(&json!([
            {"name": "jquery", "url": "https://github.com/jquery/jquery-dist.git"},
            {"nameless": true}
        ]));
        assert_eq!(
            hits,
            json!([{"name": "jquery", "url": "art://jquery/jquery-dist"}])
        );
        assert_eq!(remote_hits(&json!({})), json!([]));
    }

    #[test]
    fn routes() {
        let g = Method::GET;
        assert_eq!(route(&g, "packages"), Some(Route::List));
        assert_eq!(route(&g, "/packages/"), Some(Route::List));
        assert_eq!(
            route(&Method::HEAD, "packages/fcbow"),
            Some(Route::Package("fcbow".into()))
        );
        assert_eq!(
            route(&g, "fcbow/fcbow-1.0.0.tar.gz"),
            Some(Route::File("fcbow/fcbow-1.0.0.tar.gz".into()))
        );
        assert_eq!(
            route(&g, "packages/a/b"),
            Some(Route::File("packages/a/b".into()))
        );
        assert_eq!(route(&g, ""), None);
        assert_eq!(
            route(&g, "packages/search/fcb"),
            Some(Route::Search("fcb".into()))
        );
        assert_eq!(
            route(&g, "refs/o/p"),
            Some(Route::Refs("o".into(), "p".into()))
        );
        assert_eq!(
            route(&g, "downloadBranch/o/p/feature/x"),
            Some(Route::Archive(
                Some(vcs::Kind::Branch),
                "o".into(),
                "p".into(),
                "feature/x".into()
            ))
        );
        assert_eq!(
            route(&g, "downloadTag/o/p/v1.0"),
            Some(Route::Archive(
                Some(vcs::Kind::Tag),
                "o".into(),
                "p".into(),
                "v1.0".into()
            ))
        );
        assert_eq!(
            route(&g, "binaries/o/p.git/master"),
            Some(Route::Archive(
                None,
                "o".into(),
                "p".into(),
                "master".into()
            ))
        );
        assert_eq!(
            route(&g, "binaries/o/p/master"),
            Some(Route::File("binaries/o/p/master".into()))
        );
        assert_eq!(
            route(&g, "downloadTag/o/p/../x"),
            Some(Route::File("downloadTag/o/p/../x".into()))
        );
        assert_eq!(route(&Method::POST, "reindex"), None);
        assert_eq!(route(&Method::PUT, "x.tgz"), None);
    }
}
