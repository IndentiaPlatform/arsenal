//! Go (plan L1): the GOPROXY API `$AF/api/go/<key>/...` over module files
//! stored by path (`<module>/@v/<version>.{info,mod,zip}`).
//!
//! Artifactory keeps Go modules at their GOPROXY path, so `.info`, `.mod`
//! and `.zip` are plain content reads of the repository (a virtual walks its
//! members, a remote member proxies and caches into `<r>-cache` at the same
//! path). `@v/list` and `@latest` are computed from the stored `@v/` folder
//! through the storage API, so every read runs with the caller's own
//! permissions. A remote member's listing comes from the native proxy.
//!
//! A remote addressed directly answers `400`: Artifactory only serves Go
//! remotes through a virtual (LANG-006). A remote that keeps the default
//! `GITHUB` provider while pointing at a module proxy cannot resolve modules
//! and is refused `403` "External link is not allowed". `sumdb/...` and
//! anything else not a module operation go to the native handler.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use tower::ServiceExt;

use crate::api::SharedState;
use crate::compat::content::policy;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo};
use crate::compat::formats::jvm::layout::compare_versions;
use crate::compat::formats::selfupstream;

use super::{body_text, stored, sub_request};

/// A GOPROXY module operation (`module` still percent-encoded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op<'a> {
    /// `<module>/@v/list`
    List { module: &'a str },
    /// `<module>/@v/<file>` (`<version>.info|.mod|.zip`)
    File { module: &'a str, file: &'a str },
    /// `<module>/@latest`
    Latest { module: &'a str },
}

impl<'a> Op<'a> {
    fn module(&self) -> &'a str {
        match self {
            Op::List { module } | Op::File { module, .. } | Op::Latest { module } => module,
        }
    }
}

/// The module operation `rest` (the path after the key) names, `None` for
/// `sumdb/...` and anything else.
pub fn parse(rest: &str) -> Option<Op<'_>> {
    let rest = rest.trim_start_matches('/');
    if rest.starts_with("sumdb/") {
        return None;
    }
    if let Some(module) = rest.strip_suffix("/@latest") {
        return (!module.is_empty()).then_some(Op::Latest { module });
    }
    let (module, file) = rest.split_once("/@v/")?;
    if module.is_empty() || file.is_empty() || file.contains('/') {
        return None;
    }
    if file == "list" {
        return Some(Op::List { module });
    }
    version_of(file).map(|_| Op::File { module, file })
}

/// `v1.2.3.zip` → `v1.2.3` (only `.info`, `.mod` and `.zip`).
pub fn version_of(file: &str) -> Option<&str> {
    let (version, ext) = file.rsplit_once('.')?;
    (matches!(ext, "info" | "mod" | "zip") && version.starts_with('v') && version.len() > 1)
        .then_some(version)
}

/// The versions of a storage-API folder listing of `<module>/@v`.
pub fn versions_of_listing(listing: &serde_json::Value) -> BTreeSet<String> {
    listing
        .get("children")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .filter(|c| !c.get("folder").and_then(|f| f.as_bool()).unwrap_or(false))
        .filter_map(|c| c.get("uri").and_then(|u| u.as_str()))
        .filter_map(|u| version_of(u.trim_start_matches('/')))
        .map(str::to_string)
        .collect()
}

/// Versions of a native `@v/list` body (one per line).
pub fn versions_of_list(body: &str) -> BTreeSet<String> {
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// Go version order: semantic versions (without the `v`), else the maven
/// order.
pub fn compare(a: &str, b: &str) -> Ordering {
    let sem = |v: &str| semver::Version::parse(v.trim_start_matches('v')).ok();
    match (sem(a), sem(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => compare_versions(a, b),
    }
}

/// The highest version (pre-releases only when nothing else exists, as the
/// `go` command picks `@latest`).
pub fn highest(versions: &BTreeSet<String>) -> Option<&String> {
    let release = versions
        .iter()
        .filter(|v| !v.contains('-'))
        .max_by(|a, b| compare(a, b));
    release.or_else(|| versions.iter().max_by(|a, b| compare(a, b)))
}

/// The `@v/list` body: one version per line, in version order.
pub fn list_body(versions: &BTreeSet<String>) -> String {
    let mut sorted: Vec<&String> = versions.iter().collect();
    sorted.sort_by(|a, b| compare(a, b));
    sorted.iter().map(|v| format!("{v}\n")).collect()
}

/// A remote that keeps a VCS provider other than `ARTIFACTORY` while its
/// URL is not that VCS host (a module proxy): Artifactory refuses to follow
/// it.
pub fn refuses_module_proxy(config: &serde_json::Value) -> bool {
    let provider = config
        .get("vcsGitProvider")
        .and_then(|v| v.as_str())
        .unwrap_or("GITHUB");
    if provider != "GITHUB" {
        return false;
    }
    let host = config
        .get("url")
        .and_then(|u| u.as_str())
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
    !matches!(host.as_deref(), Some("github.com" | "api.github.com"))
}

fn external_link() -> Response {
    ArtifactoryError::forbidden("External link is not allowed").into_response()
}

fn remote_without_virtual(key: &str) -> Response {
    ArtifactoryError::bad_request(format!(
        "Go remote repository '{key}' cannot be used without a virtual repository"
    ))
    .into_response()
}

/// Serve `/artifactory/api/go/<key>/<rest>`, or `None` to let the native
/// handler answer (`sumdb/...`, unknown repositories, ...).
pub async fn serve(
    state: &SharedState,
    native: &Router,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key).await else {
        return Err(Box::new(request));
    };
    if repo.package_type != "go" {
        return Err(Box::new(request));
    }
    if repo.rclass == "remote" {
        return Ok(remote_without_virtual(key));
    }
    if request.method() == Method::PUT {
        // `jf go-publish` PUTs `<module>/@v/<v>.{zip,mod,info};props`:
        // a plain content deploy (a virtual deploys into its default local).
        if !super::safe_rest(rest) {
            return Ok(ArtifactoryError::bad_request("Invalid module path").into_response());
        }
        return Ok(stored(request, &format!("/artifactory/{key}/{rest}")).await);
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return Err(Box::new(request));
    }
    let Some(op) = parse(rest) else {
        return Err(Box::new(request));
    };
    let headers = request.headers().clone();
    let method = request.method().clone();
    let ctx = Ctx {
        state,
        native,
        headers: &headers,
        method: &method,
    };
    Ok(ctx.answer(&repo, &op).await)
}

/// One leaf repository of a read.
struct Leaf {
    key: String,
    remote: bool,
    refuses: bool,
}

struct Ctx<'a> {
    state: &'a SharedState,
    native: &'a Router,
    headers: &'a HeaderMap,
    method: &'a Method,
}

impl Ctx<'_> {
    async fn answer(&self, repo: &FmtRepo, op: &Op<'_>) -> Response {
        let leaves = self.leaves(repo, op.module()).await;
        let refused = leaves.iter().any(|l| l.refuses);
        match op {
            Op::File { module, file } => {
                if !refused {
                    return self
                        .get(&format!("/artifactory/{}/{module}/@v/{file}", repo.key))
                        .await;
                }
                for leaf in leaves.iter().filter(|l| !l.remote) {
                    let resp = self
                        .get(&format!("/artifactory/{}/{module}/@v/{file}", leaf.key))
                        .await;
                    if resp.status() == StatusCode::OK {
                        return resp;
                    }
                }
                external_link()
            }
            Op::List { module } => {
                let (versions, found) = self.versions(&leaves, module).await;
                if !found {
                    return miss(refused);
                }
                text_response(
                    self.method,
                    "text/plain; charset=utf-8",
                    list_body(&versions),
                )
            }
            Op::Latest { module } => self.latest(repo, &leaves, module, refused).await,
        }
    }

    async fn latest(
        &self,
        repo: &FmtRepo,
        leaves: &[Leaf],
        module: &str,
        refused: bool,
    ) -> Response {
        let local: Vec<&Leaf> = leaves.iter().filter(|l| !l.remote).collect();
        let mut versions = BTreeSet::new();
        for leaf in &local {
            versions.extend(self.stored_versions(&leaf.key, module).await);
        }
        if let Some(top) = highest(&versions) {
            let resp = self
                .get(&format!("/artifactory/{}/{module}/@v/{top}.info", repo.key))
                .await;
            if resp.status() == StatusCode::OK {
                return resp;
            }
            let info = serde_json::json!({ "Version": top }).to_string();
            return text_response(self.method, "application/json", info);
        }
        for leaf in leaves.iter().filter(|l| l.remote && !l.refuses) {
            let resp = self
                .native_get(&format!("/go/{}/{module}/@latest", leaf.key))
                .await;
            if resp.status() == StatusCode::OK {
                return resp;
            }
        }
        miss(refused)
    }

    /// The leaves serving `<module>/@v/` (the repository itself unless it
    /// is a virtual).
    async fn leaves(&self, repo: &FmtRepo, module: &str) -> Vec<Leaf> {
        if repo.rclass != "virtual" {
            return vec![Leaf {
                key: repo.key.clone(),
                remote: false,
                refuses: false,
            }];
        }
        let Some(root) = policy::load(&self.state.db, &repo.key).await else {
            return Vec::new();
        };
        let path = format!("{}/@v/list", decode(module));
        let walk = policy::virtual_walk(&self.state.db, &root, &path).await;
        let mut leaves = Vec::new();
        for leaf in walk.leaves {
            let refuses = if leaf.remote {
                hooks::repo(self.state, &leaf.key)
                    .await
                    .is_some_and(|r| refuses_module_proxy(&r.config))
            } else {
                false
            };
            leaves.push(Leaf {
                key: leaf.key,
                remote: leaf.remote,
                refuses,
            });
        }
        leaves
    }

    /// The union of the leaves' versions, and whether any leaf knows the
    /// module.
    async fn versions(&self, leaves: &[Leaf], module: &str) -> (BTreeSet<String>, bool) {
        let mut versions = BTreeSet::new();
        let mut found = false;
        for leaf in leaves {
            if leaf.refuses {
                continue;
            }
            if leaf.remote {
                let resp = self
                    .native_get(&format!("/go/{}/{module}/@v/list", leaf.key))
                    .await;
                if resp.status() == StatusCode::OK {
                    found = true;
                    versions.extend(versions_of_list(&body_text(resp).await));
                }
            } else {
                let stored = self.stored_versions(&leaf.key, module).await;
                found |= !stored.is_empty();
                versions.extend(stored);
            }
        }
        (versions, found)
    }

    /// The versions stored under `<module>/@v/` of a non-virtual repository.
    async fn stored_versions(&self, key: &str, module: &str) -> BTreeSet<String> {
        let resp = self
            .get_as(
                &Method::GET,
                &format!("/artifactory/api/storage/{key}/{module}/@v"),
            )
            .await;
        if resp.status() != StatusCode::OK {
            return BTreeSet::new();
        }
        serde_json::from_str(&body_text(resp).await)
            .map(|v: serde_json::Value| versions_of_listing(&v))
            .unwrap_or_default()
    }

    async fn get(&self, uri: &str) -> Response {
        self.get_as(self.method, uri).await
    }

    async fn get_as(&self, method: &Method, uri: &str) -> Response {
        let Some(request) = sub_request(self.headers, method, uri) else {
            return ArtifactoryError::bad_request("Invalid request path").into_response();
        };
        selfupstream::oneshot(request)
            .await
            .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response())
    }

    async fn native_get(&self, uri: &str) -> Response {
        let Some(request) = sub_request(self.headers, &Method::GET, uri) else {
            return ArtifactoryError::bad_request("Invalid request path").into_response();
        };
        match self.native.clone().oneshot(request).await {
            Ok(r) => r,
            Err(never) => match never {},
        }
    }
}

fn miss(refused: bool) -> Response {
    if refused {
        external_link()
    } else {
        ArtifactoryError::not_found("module not found").into_response()
    }
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

fn text_response(method: &Method, content_type: &str, body: String) -> Response {
    let len = body.len();
    let body = if *method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(body)
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, len)
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn module_operations_are_parsed() {
        assert_eq!(
            parse("example.com/ep/m4/@v/list"),
            Some(Op::List {
                module: "example.com/ep/m4"
            })
        );
        assert_eq!(
            parse("example.com/ep/m4/@v/v1.0.0.zip"),
            Some(Op::File {
                module: "example.com/ep/m4",
                file: "v1.0.0.zip"
            })
        );
        assert_eq!(
            parse("example.com/ep/m4/@latest"),
            Some(Op::Latest {
                module: "example.com/ep/m4"
            })
        );
        assert_eq!(parse("sumdb/sum.golang.org/supported"), None);
        assert_eq!(parse("example.com/ep/m4/@v/v1.0.0.ziphash"), None);
        assert_eq!(parse("example.com/ep/m4/@v/"), None);
        assert_eq!(parse("/@v/list"), None);
        assert_eq!(parse("@latest"), None);
        assert_eq!(parse("a/@v/x/v1.info"), None);
    }

    #[test]
    fn versions_come_from_module_files() {
        assert_eq!(version_of("v1.2.3.info"), Some("v1.2.3"));
        assert_eq!(version_of("v1.2.3-rc.1.mod"), Some("v1.2.3-rc.1"));
        assert_eq!(version_of("1.2.3.zip"), None);
        assert_eq!(version_of("v.zip"), None);
        assert_eq!(version_of("list"), None);
        let listing = json!({"children": [
            {"folder": false, "uri": "/v1.0.0.zip"},
            {"folder": false, "uri": "/v1.0.0.mod"},
            {"folder": false, "uri": "/v1.1.0.info"},
            {"folder": true, "uri": "/v9.0.0.zip"},
            {"folder": false, "uri": "/notes.txt"},
        ]});
        let v = versions_of_listing(&listing);
        assert_eq!(v.into_iter().collect::<Vec<_>>(), ["v1.0.0", "v1.1.0"]);
        assert!(versions_of_listing(&json!({})).is_empty());
        assert_eq!(versions_of_list("v1\n\n v2 \n").len(), 2);
    }

    #[test]
    fn latest_prefers_the_highest_release() {
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        assert_eq!(
            highest(&set(&["v1.10.0", "v1.9.0", "v2.0.0-rc.1"])).map(String::as_str),
            Some("v1.10.0")
        );
        assert_eq!(
            highest(&set(&["v2.0.0-rc.1", "v2.0.0-beta.1"])).map(String::as_str),
            Some("v2.0.0-rc.1")
        );
        assert_eq!(highest(&set(&[])), None);
        assert_eq!(compare("vX", "v1.0.0"), Ordering::Less);
        assert_eq!(compare("v1.0.0", "vX"), Ordering::Greater);
        assert_eq!(compare("va", "vb"), compare_versions("va", "vb"));
        assert_eq!(list_body(&set(&["v1.10.0", "v1.9.0"])), "v1.9.0\nv1.10.0\n");
    }

    #[test]
    fn github_provider_on_a_module_proxy_is_refused() {
        assert!(refuses_module_proxy(
            &json!({"url": "https://proxy.golang.org"})
        ));
        assert!(refuses_module_proxy(
            &json!({"url": "https://proxy.golang.org", "vcsGitProvider": "GITHUB"})
        ));
        assert!(!refuses_module_proxy(
            &json!({"url": "https://proxy.golang.org", "vcsGitProvider": "ARTIFACTORY"})
        ));
        assert!(!refuses_module_proxy(&json!({"url": "https://github.com"})));
    }

    #[test]
    fn sub_requests_carry_credentials_only() {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, "Basic x".parse().unwrap());
        h.insert(header::CONTENT_LENGTH, "5".parse().unwrap());
        h.insert("x-jfrog-art-api", "k".parse().unwrap());
        let r = sub_request(&h, &Method::GET, "/artifactory/api/storage/k/m/@v").unwrap();
        assert_eq!(r.headers()[header::AUTHORIZATION], "Basic x");
        assert_eq!(r.headers()["x-jfrog-art-api"], "k");
        assert!(r.headers().get(header::CONTENT_LENGTH).is_none());
        assert!(sub_request(&h, &Method::GET, "bad uri").is_none());
    }

    #[tokio::test]
    async fn helpers_answer_in_the_artifactory_envelope() {
        assert_eq!(miss(true).status(), StatusCode::FORBIDDEN);
        assert_eq!(miss(false).status(), StatusCode::NOT_FOUND);
        assert_eq!(
            remote_without_virtual("r").status(),
            StatusCode::BAD_REQUEST
        );
        let r = text_response(&Method::HEAD, "text/plain", "v1\n".into());
        assert_eq!(r.headers()[header::CONTENT_LENGTH], "3");
        assert!(body_text(r).await.is_empty());
        let r = text_response(&Method::GET, "text/plain", "v1\n".into());
        assert_eq!(body_text(r).await, "v1\n");
        assert_eq!(decode("a%40b"), "a@b");
    }
}
