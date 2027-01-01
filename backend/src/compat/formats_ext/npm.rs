//! npm registry extras Artifactory answers under `/artifactory/api/npm/<n>/`
//! that the native npm handler does not (compat/PLAN-core.md 6.2;
//! REQ-AF-STORAGE-029/036/037):
//!
//! - `GET <name>/<version|tag>`: the native version document plus the
//!   `_id` `<name>@<version>` Artifactory carries;
//! - `GET .npm/<name>/package.json`: the stored packument;
//! - `GET auth/<scope>`: `.npmrc` text scoped to this repository;
//! - `GET getToken`: `400`, there is no browser login session;
//! - attestations and audit on a local: `404` text;
//! - `POST <name>/reindex` and `POST api/npm/reindex/<n>`: acknowledged;
//! - `download/@scope/name/version/<any>`: the legacy
//!   `@scope/name-version-npm.tgz` file;
//! - `_external/<file>`, `_relative/<file>`: the stored rewritten
//!   dependencies (the native handler refuses names starting with `_`).
//!
//! Reached from one branch of `content::dispatch`; everything else npm is
//! forwarded untouched.

use axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use serde_json::Value;

use crate::api::extractors::request_base_url_from_request;
use crate::api::middleware::auth::{extract_token, try_resolve_auth_outcome, AuthOutcome};
use crate::api::SharedState;
use crate::compat::auth::{unauthorized, CompatAuthState, AUTH_REQUIRED};
use crate::compat::content::{content, forward_npm};
use crate::compat::error::ArtifactoryError;
use crate::compat::npm_api::{auth_value, npmrc_body, refusal, reindex};

/// Largest version document rewritten in memory.
const MAX_DOC_BYTES: usize = 16 * 1024 * 1024;

/// An npm request this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Extra {
    /// `GET <name>/<version|tag>`: forward, add `_id`.
    VersionDoc { name: String },
    /// `GET .npm/<name>/package.json`: forward to the packument `<name>`.
    StoredPackument { rest: String },
    /// `GET auth/<scope>`.
    ScopeAuth { scope: String },
    /// `GET getToken`.
    GetToken,
    /// `GET -/npm/v1/attestations/...` (refused on a local).
    Attestations,
    /// `POST -/npm/v1/security/...` (refused on a local).
    Audit,
    /// `POST <name>/reindex` or `POST api/npm/reindex/<n>` (the repository key).
    Reindex { key: String },
    /// A repository file served through the content path: the legacy
    /// download and the rewritten-dependency stores.
    RepoFile { path: String },
}

/// Classify `/artifactory/api/npm/<key>/<rest>` (`key` and `rest` still
/// percent-encoded).
pub fn classify(method: &Method, key: &str, rest: &str) -> Option<Extra> {
    let rest = rest.trim_end_matches('/');
    let segs: Vec<&str> = rest.split('/').collect();
    let read = matches!(*method, Method::GET | Method::HEAD);
    if *method == Method::POST && key == "reindex" && segs.len() == 1 && !rest.is_empty() {
        return Some(Extra::Reindex {
            key: rest.to_string(),
        });
    }
    if read {
        if let Some(path) = legacy_download_path(&segs).or_else(|| rewritten_path(&segs)) {
            return Some(Extra::RepoFile { path });
        }
    }
    match (method, segs.as_slice()) {
        (&Method::GET, ["getToken"]) => Some(Extra::GetToken),
        (&Method::GET, ["auth", scope]) if !scope.is_empty() => Some(Extra::ScopeAuth {
            scope: scope.trim_start_matches('@').to_string(),
        }),
        (&Method::GET, ["-", "npm", "v1", "attestations", ..]) => Some(Extra::Attestations),
        (&Method::POST, ["-", "npm", "v1", "security", ..]) => Some(Extra::Audit),
        (&Method::GET, [".npm", name @ .., "package.json"]) if valid_name(name) => {
            Some(Extra::StoredPackument {
                rest: name.join("/"),
            })
        }
        (&Method::POST, [name @ .., "reindex"]) if valid_name(name) => Some(Extra::Reindex {
            key: key.to_string(),
        }),
        (&Method::GET, [name @ .., version]) if valid_name(name) && is_version_seg(version) => {
            Some(Extra::VersionDoc {
                name: decode(&name.join("/")),
            })
        }
        _ => None,
    }
}

/// `@scope/name` (two segments, or one with an encoded `/`) or a plain
/// `name` that is not one of the npm meta namespaces.
fn valid_name(segs: &[&str]) -> bool {
    let plain = |s: &str| {
        !s.is_empty()
            && !s.starts_with(['-', '.', '_'])
            && !matches!(s, "download" | "auth" | "getToken" | "reindex")
    };
    match segs {
        [one] if one.starts_with('@') => {
            let d = decode(one);
            d.split_once('/').is_some_and(|(_, n)| plain(n))
        }
        [one] => plain(one),
        [scope, name] => scope.len() > 1 && scope.starts_with('@') && plain(name),
        _ => false,
    }
}

fn is_version_seg(s: &str) -> bool {
    !s.is_empty() && s != "-" && !s.starts_with("-rev") && !s.ends_with(".tgz")
}

/// `download/@<scope>/<name>/<version>/<any>` → `@<scope>/<name>-<version>-npm.tgz`.
fn legacy_download_path(segs: &[&str]) -> Option<String> {
    match segs {
        ["download", scope, name, version, _checksum]
            if scope.len() > 1
                && scope.starts_with('@')
                && !name.is_empty()
                && !version.is_empty() =>
        {
            Some(format!("{scope}/{name}-{version}-npm.tgz"))
        }
        _ => None,
    }
}

/// `_external/<file>` or `_relative/<file>`.
fn rewritten_path(segs: &[&str]) -> Option<String> {
    match segs {
        [store @ ("_external" | "_relative"), file @ ..]
            if !file.is_empty() && file.iter().all(|s| !s.is_empty() && *s != "..") =>
        {
            Some(format!("{store}/{}", file.join("/")))
        }
        _ => None,
    }
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

fn text(status: StatusCode, body: String) -> Response {
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}

/// Serve a classified request.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    mut request: Request,
    key: &str,
    extra: Extra,
) -> Response {
    let repo = decode(key);
    match extra {
        Extra::RepoFile { path } => {
            let response = content(state, auth, native, request, key, &path).await;
            if response.status() == StatusCode::NOT_FOUND {
                ArtifactoryError::not_found(missing_message(&repo, &path)).into_response()
            } else {
                response
            }
        }
        Extra::Reindex { key } => {
            reindex(state, auth, request, &key, "npm", super::super::npm::is_npm).await
        }
        Extra::GetToken => ArtifactoryError::bad_request(GET_TOKEN_MESSAGE).into_response(),
        Extra::ScopeAuth { scope } => scope_auth(auth, request, &repo, &scope).await,
        Extra::Attestations | Extra::Audit if is_local(state, &repo).await => {
            let what = if extra == Extra::Audit {
                "npm audit"
            } else {
                "npm attestations"
            };
            text(StatusCode::NOT_FOUND, unsupported_message(&repo, what))
        }
        Extra::Attestations | Extra::Audit => {
            let rest = request_rest(&request, key);
            forward_npm(native, request, key, &rest).await
        }
        Extra::StoredPackument { rest } => {
            request.headers_mut().remove(header::ACCEPT_ENCODING);
            let response = forward_npm(native, request, key, &rest).await;
            with_doc_id(response, &decode(&rest), add_packument_id).await
        }
        Extra::VersionDoc { name } => {
            request.headers_mut().remove(header::ACCEPT_ENCODING);
            let rest = request_rest(&request, key);
            let response = forward_npm(native, request, key, &rest).await;
            with_doc_id(response, &name, add_version_id).await
        }
    }
}

/// The `<rest>` of `/artifactory/api/npm/<key>/<rest>`.
fn request_rest(request: &Request, key: &str) -> String {
    let path = request.uri().path();
    path.strip_prefix("/artifactory/api/npm/")
        .and_then(|p| p.strip_prefix(key))
        .map(|p| p.trim_start_matches('/').to_string())
        .unwrap_or_default()
}

pub const GET_TOKEN_MESSAGE: &str = "Failed to retrieve the npm login session token: no npm login session was started for this request";

pub fn missing_message(repo: &str, path: &str) -> String {
    format!("Could not find resource {repo}:{path}")
}

pub fn unsupported_message(repo: &str, what: &str) -> String {
    format!("Repo {repo} does not support {what}")
}

/// The `.npmrc` for `@<scope>` on repository `repo`: the scoped registry line
/// first, then the `api/npm/auth` lines.
pub fn scoped_npmrc(base: &str, repo: &str, scope: &str, auth: &str, email: &str) -> String {
    format!(
        "@{scope}:registry={}/artifactory/api/npm/{repo}/\n{}",
        base.trim_end_matches('/'),
        npmrc_body(auth, email)
    )
}

async fn scope_auth(auth: &CompatAuthState, request: Request, repo: &str, scope: &str) -> Response {
    let path = request.uri().path().to_string();
    let extracted = extract_token(&request);
    let outcome = try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await;
    let AuthOutcome::Resolved(user) = outcome else {
        return refusal(&path, outcome);
    };
    let base = request_base_url_from_request(request.headers(), Some(request.uri()));
    match auth_value(&extracted, &user.username) {
        Some(v) => text(
            StatusCode::OK,
            scoped_npmrc(&base, repo, scope, &v, &user.email),
        ),
        None => unauthorized(&path, AUTH_REQUIRED),
    }
}

async fn is_local(state: &SharedState, repo: &str) -> bool {
    arsenal_store::query_scalar::<_, String>(
        "SELECT repo_type::text FROM repositories WHERE key = $1",
    )
    .bind(repo)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
    .is_some_and(|t| t == "local")
}

/// A `200` JSON document gets the `_id` `add_id` sets when the native handler
/// left it out; anything else passes through.
async fn with_doc_id(
    response: Response,
    name: &str,
    add_id: fn(&mut Value, &str) -> bool,
) -> Response {
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    if response.status() != StatusCode::OK || !is_json {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: an npm version document (JSON metadata), capped at MAX_DOC_BYTES
    let Ok(bytes) = to_bytes(body, MAX_DOC_BYTES).await
    else {
        return ArtifactoryError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Version document too large",
        )
        .into_response();
    };
    let mut doc = serde_json::from_slice::<Value>(&bytes).ok();
    let changed = doc.as_mut().is_some_and(|d| add_id(d, name));
    let out = match doc.filter(|_| changed) {
        Some(d) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::ETAG);
            serde_json::to_vec(&d).unwrap_or_else(|_| bytes.to_vec())
        }
        None => bytes.to_vec(),
    };
    Response::from_parts(parts, Body::from(out))
}

/// Set `_id` `<name>` on a packument (`versions` present) without one.
/// `true` when it changed.
pub fn add_packument_id(doc: &mut Value, name: &str) -> bool {
    let Some(obj) = doc.as_object_mut().filter(|o| o.contains_key("versions")) else {
        return false;
    };
    if obj.get("_id").is_some_and(|v| !v.is_null()) {
        return false;
    }
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(name)
        .to_string();
    obj.insert("_id".into(), Value::String(name));
    true
}

/// Set `_id` on a version document without one. `true` when it changed.
pub fn add_version_id(doc: &mut Value, name: &str) -> bool {
    let Some(obj) = doc.as_object_mut() else {
        return false;
    };
    if obj.get("_id").is_some_and(|v| !v.is_null()) {
        return false;
    }
    let Some(version) = obj
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return false;
    };
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| name.to_string());
    obj.insert("_id".into(), Value::String(format!("{name}@{version}")));
    true
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn c(method: Method, key: &str, rest: &str) -> Option<Extra> {
        classify(&method, key, rest)
    }

    #[test]
    fn classifies_the_legacy_download_and_rewritten_stores() {
        assert_eq!(
            c(Method::GET, "n", "download/@s/demo/1.0.0/abc"),
            Some(Extra::RepoFile {
                path: "@s/demo-1.0.0-npm.tgz".into()
            })
        );
        assert_eq!(
            c(Method::HEAD, "n", "download/@s/demo/1.0.0/x"),
            Some(Extra::RepoFile {
                path: "@s/demo-1.0.0-npm.tgz".into()
            })
        );
        assert_eq!(
            c(Method::GET, "n", "_external/a-1.0.0.tgz"),
            Some(Extra::RepoFile {
                path: "_external/a-1.0.0.tgz".into()
            })
        );
        assert_eq!(
            c(Method::GET, "n", "_relative/a-1.0.0.tgz"),
            Some(Extra::RepoFile {
                path: "_relative/a-1.0.0.tgz".into()
            })
        );
        assert_eq!(c(Method::GET, "n", "_external/../x"), None);
        assert_eq!(c(Method::PUT, "n", "_external/a.tgz"), None);
        // Unscoped or short legacy paths stay native.
        assert_eq!(c(Method::GET, "n", "download/demo/1.0.0/x"), None);
    }

    #[test]
    fn classifies_the_meta_endpoints() {
        assert_eq!(c(Method::GET, "n", "getToken"), Some(Extra::GetToken));
        assert_eq!(
            c(Method::GET, "n", "auth/s"),
            Some(Extra::ScopeAuth { scope: "s".into() })
        );
        assert_eq!(
            c(Method::GET, "n", "auth/@s"),
            Some(Extra::ScopeAuth { scope: "s".into() })
        );
        assert_eq!(
            c(Method::GET, "n", "-/npm/v1/attestations/p@1.0.0"),
            Some(Extra::Attestations)
        );
        assert_eq!(
            c(Method::POST, "n", "-/npm/v1/security/audits/quick"),
            Some(Extra::Audit)
        );
        assert_eq!(
            c(Method::POST, "n", "-/npm/v1/security/advisories/bulk"),
            Some(Extra::Audit)
        );
        assert_eq!(
            c(Method::POST, "n", "p/reindex"),
            Some(Extra::Reindex { key: "n".into() })
        );
        assert_eq!(
            c(Method::POST, "n", "@s/p/reindex"),
            Some(Extra::Reindex { key: "n".into() })
        );
        assert_eq!(
            c(Method::POST, "reindex", "repo1"),
            Some(Extra::Reindex {
                key: "repo1".into()
            })
        );
        // `POST <key>/reindex` is npm_api's.
        assert_eq!(c(Method::POST, "n", "reindex"), None);
        assert_eq!(
            c(Method::GET, "n", ".npm/p/package.json"),
            Some(Extra::StoredPackument { rest: "p".into() })
        );
        assert_eq!(
            c(Method::GET, "n", ".npm/@s/p/package.json"),
            Some(Extra::StoredPackument {
                rest: "@s/p".into()
            })
        );
    }

    #[test]
    fn classifies_version_documents_only() {
        assert_eq!(
            c(Method::GET, "n", "p/1.0.0"),
            Some(Extra::VersionDoc { name: "p".into() })
        );
        assert_eq!(
            c(Method::GET, "n", "@s/p/latest"),
            Some(Extra::VersionDoc {
                name: "@s/p".into()
            })
        );
        assert_eq!(
            c(Method::GET, "n", "@s%2fp/1.0.0"),
            Some(Extra::VersionDoc {
                name: "@s/p".into()
            })
        );
        for rest in [
            "p",
            "-/ping",
            "p/-/p-1.0.0.tgz",
            "@s/p/-/p-1.0.0.tgz",
            "-/v1/search",
            "p/-rev/1",
            "@s%2fp/-",
        ] {
            assert_eq!(c(Method::GET, "n", rest), None, "{rest}");
        }
        assert_eq!(c(Method::HEAD, "n", "p/1.0.0"), None);
        assert_eq!(c(Method::PUT, "n", "p/1.0.0"), None);
    }

    #[test]
    fn version_id_is_added_once() {
        let mut doc = json!({"name": "p", "version": "1.0.0"});
        assert!(add_version_id(&mut doc, "ignored"));
        assert_eq!(doc["_id"], "p@1.0.0");
        assert!(!add_version_id(&mut doc, "p"));
        let mut no_name = json!({"version": "2.0.0"});
        assert!(add_version_id(&mut no_name, "@s/p"));
        assert_eq!(no_name["_id"], "@s/p@2.0.0");
        assert!(!add_version_id(&mut json!({"name": "p"}), "p"));
        assert!(!add_version_id(&mut json!([1]), "p"));
    }

    #[test]
    fn packument_id_is_the_name() {
        let mut doc = json!({"name": "p", "versions": {}});
        assert!(add_packument_id(&mut doc, "x"));
        assert_eq!(doc["_id"], "p");
        assert!(!add_packument_id(&mut doc, "p"));
        let mut unnamed = json!({"versions": {}});
        assert!(add_packument_id(&mut unnamed, "@s/p"));
        assert_eq!(unnamed["_id"], "@s/p");
        assert!(!add_packument_id(&mut json!({"name": "p"}), "p"));
    }

    #[test]
    fn messages_name_the_repository_path() {
        assert!(missing_message("r", "_external/a.tgz").contains("r:_external/a.tgz"));
        assert!(unsupported_message("r", "npm audit").contains("does not support npm audit"));
        assert!(GET_TOKEN_MESSAGE.contains("login session"));
        let rc = scoped_npmrc("http://h:1/", "r", "s", "QQ==", "e@x");
        assert_eq!(
            rc.lines().next(),
            Some("@s:registry=http://h:1/artifactory/api/npm/r/")
        );
        assert!(rc.contains("_auth = QQ=="));
    }

    #[tokio::test]
    async fn version_id_rewrite_keeps_other_answers() {
        let r = (StatusCode::NOT_FOUND, "x").into_response();
        assert_eq!(
            with_doc_id(r, "p", add_version_id).await.status(),
            StatusCode::NOT_FOUND
        );
        let r = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"name":"p","version":"1.0.0"}"#,
        )
            .into_response();
        let out = with_doc_id(r, "p", add_version_id).await;
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded JSON body
        let body = to_bytes(out.into_body(), 1 << 20).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["_id"], "p@1.0.0");
    }
}
