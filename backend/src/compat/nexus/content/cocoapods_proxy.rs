//! CocoaPods proxies under `/repository/<cocoapods>/` as Nexus serves them
//! (N7.6, REQ-NEXUS-FMT-B-037, 078..081).
//!
//! Nexus has cocoapods proxies only; every path is answered here and the
//! native `/cocoapods` mount is not used.
//!
//! - The CDN metadata files (`CocoaPods-version.yml` as `text/x-yaml`,
//!   `all_pods_versions_*.txt` and `deprecated_podspecs.txt` as `text/plain`)
//!   pass through the proxy cache byte-identically, also to anonymous callers.
//! - Podspecs below `Specs/` are re-serialised as `application/json` with
//!   `source.http` rewritten to `<b>/pods/<name>/<version>/<file>`; the other
//!   fields are kept.
//! - `pods/...` answers `404` (the archive behind a rewritten source was not
//!   observed on Nexus) and `401` anonymously.
//! - Other paths pass the upstream through.

use axum::{
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::Value;

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

use super::r_hosted::{bytes_answer, proxy_bytes, proxy_file};

const JSON: &str = "application/json";
const YAML: &str = "text/x-yaml";
const TEXT: &str = "text/plain";
const OCTET: &str = "application/octet-stream";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub base_url: &'a str,
}

/// A cocoapods path below the repository.
#[derive(Debug, PartialEq, Eq)]
pub enum PodPath {
    /// A CDN metadata file, passed through with this content type.
    Cdn(&'static str),
    /// A podspec below `Specs/`.
    Podspec,
    /// An archive below `pods/`.
    Pod,
    /// Anything else.
    Other,
}

/// Classifies `path` (with or without a leading `/`).
pub fn parse(path: &str) -> PodPath {
    let p = path.trim_start_matches('/');
    if let Some(ct) = cdn_type(p) {
        return PodPath::Cdn(ct);
    }
    if p.starts_with("Specs/") && p.ends_with(".podspec.json") {
        return PodPath::Podspec;
    }
    if p.starts_with("pods/") {
        return PodPath::Pod;
    }
    PodPath::Other
}

/// The content type of a CDN metadata file at the repository root.
pub fn cdn_type(p: &str) -> Option<&'static str> {
    match p {
        "CocoaPods-version.yml" => Some(YAML),
        "deprecated_podspecs.txt" => Some(TEXT),
        _ if p.starts_with("all_pods_versions_") && p.ends_with(".txt") && !p.contains('/') => {
            Some(TEXT)
        }
        _ => None,
    }
}

/// Whether `below` (the path below `/repository/<r>/`) is a CDN metadata
/// file anonymous callers may read (REQ-NEXUS-FMT-B-081).
pub fn is_anonymous_read(method: &Method, below: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD) && cdn_type(below).is_some()
}

/// The podspec `doc` with `source.http` pointing at
/// `<repo_base>/pods/<name>/<version>/<file>`; `None` when it is not a JSON
/// object. A podspec without an http source is kept as it is.
pub fn rewrite_podspec(doc: &[u8], repo_base: &str) -> Option<Vec<u8>> {
    let mut v: Value = serde_json::from_slice(doc).ok()?;
    let obj = v.as_object_mut()?;
    let name = obj.get("name").and_then(Value::as_str).map(str::to_string);
    let version = obj
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let (Some(name), Some(version), Some(src)) = (
        name,
        version,
        obj.get_mut("source").and_then(Value::as_object_mut),
    ) {
        if let Some(http) = src.get("http").and_then(Value::as_str) {
            let file = http
                .split(['?', '#'])
                .next()
                .unwrap_or(http)
                .rsplit('/')
                .next()
                .unwrap_or_default();
            if !file.is_empty() {
                let url = format!(
                    "{}/pods/{}/{}/{}",
                    repo_base.trim_end_matches('/'),
                    urlencoding::encode(&name),
                    urlencoding::encode(&version),
                    file
                );
                src.insert("http".into(), Value::String(url));
            }
        }
    }
    serde_json::to_vec(&v).ok()
}

fn not_found() -> Response {
    NexusError::html(StatusCode::NOT_FOUND).into_response()
}

/// Answers every cocoapods request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    _request: Request,
) -> Response {
    if ctx.repo.kind != NexusType::Proxy || !matches!(*method, Method::GET | Method::HEAD) {
        return not_found();
    }
    read(
        ctx.state,
        ctx.repo,
        ctx.base_url,
        path,
        *method == Method::HEAD,
    )
    .await
}

/// An anonymous read (no credential sent): the CDN metadata files only.
pub(crate) async fn anonymous(
    state: &SharedState,
    repo: &Resolved,
    method: &Method,
    path: &str,
) -> Option<Response> {
    if repo.format != "cocoapods"
        || repo.kind != NexusType::Proxy
        || !is_anonymous_read(method, path.trim_start_matches('/'))
    {
        return None;
    }
    if !repo.online() {
        return None;
    }
    Some(read(state, repo, "", path, *method == Method::HEAD).await)
}

async fn read(
    state: &SharedState,
    repo: &Resolved,
    base_url: &str,
    path: &str,
    head: bool,
) -> Response {
    let route = parse(path);
    let path = path.trim_start_matches('/');
    let result = match route {
        PodPath::Pod => return not_found(),
        PodPath::Cdn(ct) => proxy_file(state, repo, path, ct, head).await,
        PodPath::Other => proxy_file(state, repo, path, OCTET, head).await,
        PodPath::Podspec => {
            let repo_base = format!(
                "{}{}/{}",
                base_url.trim_end_matches('/'),
                crate::compat::nexus::CONTENT_PREFIX,
                repo.repo.key
            );
            proxy_bytes(state, repo, path).await.map(|b| {
                b.map(|b| match rewrite_podspec(&b, &repo_base) {
                    Some(doc) => bytes_answer(StatusCode::OK, doc, JSON, head),
                    None => bytes_answer(StatusCode::OK, b.to_vec(), JSON, head),
                })
            })
        }
    };
    match result {
        Ok(Some(resp)) => resp,
        Ok(None) => not_found(),
        Err(resp) => resp,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_paths() {
        assert_eq!(parse("/CocoaPods-version.yml"), PodPath::Cdn(YAML));
        assert_eq!(parse("all_pods_versions_a_b_c.txt"), PodPath::Cdn(TEXT));
        assert_eq!(parse("/deprecated_podspecs.txt"), PodPath::Cdn(TEXT));
        assert_eq!(
            parse("/Specs/a/b/c/FbPod/1.0.0/FbPod.podspec.json"),
            PodPath::Podspec
        );
        assert_eq!(parse("/pods/FbPod/1.0.0/FbPod-1.0.0.tar.gz"), PodPath::Pod);
        assert_eq!(parse("/x/all_pods_versions_a.txt"), PodPath::Other);
        assert_eq!(parse("/Specs/a/README"), PodPath::Other);
    }

    #[test]
    fn anonymous_reads_cdn_only() {
        assert!(is_anonymous_read(&Method::GET, "CocoaPods-version.yml"));
        assert!(is_anonymous_read(&Method::HEAD, "deprecated_podspecs.txt"));
        assert!(!is_anonymous_read(&Method::PUT, "CocoaPods-version.yml"));
        assert!(!is_anonymous_read(&Method::GET, "pods/a/1/a.tgz"));
        assert!(!is_anonymous_read(&Method::GET, "Specs/a/b.podspec.json"));
    }

    #[test]
    fn rewrites_http_source_and_keeps_fields() {
        let doc = br#"{"name":"FbPod","version":"1.0.0","source":{"http":"https://example.invalid/FbPod-1.0.0.tar.gz?x=1"},"summary":"probe"}"#;
        let out = rewrite_podspec(doc, "http://h/repository/cp/").unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"name":"FbPod","version":"1.0.0",
                "source":{"http":"http://h/repository/cp/pods/FbPod/1.0.0/FbPod-1.0.0.tar.gz"},
                "summary":"probe"})
        );
    }

    #[test]
    fn keeps_git_sources_and_rejects_non_objects() {
        let doc = br#"{"name":"A","version":"1","source":{"git":"https://g/a.git","tag":"1"}}"#;
        let out = rewrite_podspec(doc, "http://h/repository/cp").unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["source"]["git"], "https://g/a.git");
        assert!(rewrite_podspec(b"[1]", "b").is_none());
        assert!(rewrite_podspec(b"nope", "b").is_none());
    }
}
