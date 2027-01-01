//! Package-client API variants the content dispatcher hands over before it
//! forwards a format-API request (plan task 12.4; REQ-ACCESS-081, 082).
//!
//! - Docker: `api/docker/<repo>` itself answers an empty `200`; a path that
//!   is not a registry path (no `v2` segment) and the `v2/replication/...`
//!   API are refused with `400` "Unsupported docker repository request for
//!   '<repo>'". The answer depends on the path only, never on whether the
//!   repository exists (no existence oracle). Registry V1 paths (`v1`,
//!   `v1/...`) are not this module's: `formats_ext::docker_v1` owns them
//!   (REQ-AF-STORAGE-038).
//! - npm: `DELETE <repo>/-/user/token/<token>` (`npm logout`) revokes a
//!   token the legacy login minted: `200 {"ok":true}`; a token that is not
//!   a live access token of the caller (an admin may name anyone's) is
//!   `400 {"ok":false}`, whatever the reason.
//! - PyPI user/scope form `<repo>/<user>/<scope>/...`: `simple` and
//!   `simple/<name>` redirect to the trailing-slash form, `simple/...` pages
//!   are the repository's own index, `packages/<path>` is the content path
//!   `<user>/<scope>/<path>` (served by the content route, so its
//!   permissions apply), and the upload `POST` lands on the repository's
//!   upload root.
//!
//! Every request this module answers itself carries no repository data
//! except the npm revocation, which authenticates the caller first.

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use uuid::Uuid;

use crate::api::middleware::auth::{extract_token, try_resolve_auth_outcome, AuthOutcome};
use crate::compat::auth::{is_unscoped_admin, CompatAuthState};
use crate::compat::content::rewrite::FormatApi;
use crate::compat::error::ArtifactoryError;
use crate::compat::npm_api::refusal;

/// What the dispatcher does with a format-API request after [`intercept`].
pub enum Intercept {
    /// Answered here.
    Done(Response),
    /// Serve the content path `path` of `key`, then [`scope_missing`].
    Content {
        request: Request,
        key: String,
        path: String,
    },
    /// Continue with this path below `api/<format>/<key>/` instead.
    Rest(Request, String),
    /// Not a variant: continue unchanged.
    Pass(Request),
}

/// What a docker helper path asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockerHelper {
    /// `api/docker/<repo>` itself.
    Root,
    /// Anything that is not a registry request.
    Unsupported,
}

/// Registry operation segments: a `v2/replication/...` path holding one of
/// them is an image called `replication`, not the replication API.
const REGISTRY_OPS: [&str; 4] = ["manifests", "blobs", "tags", "referrers"];

/// Classify `rest` below `api/docker/<repo>/`; `None` for registry paths.
pub fn docker_helper(rest: &str) -> Option<DockerHelper> {
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        return Some(DockerHelper::Root);
    }
    if crate::compat::formats_ext::docker_v1::is_v1(rest) {
        // REQ-AF-STORAGE-038: the V1 refusal is `docker_v1`'s.
        return None;
    }
    let Some(v2) = rest.strip_prefix("v2") else {
        return Some(DockerHelper::Unsupported);
    };
    if !(v2.is_empty() || v2.starts_with('/')) {
        return Some(DockerHelper::Unsupported);
    }
    let image = v2.trim_start_matches('/');
    let replication = image == "replication" || image.starts_with("replication/");
    if replication && !image.split('/').any(|s| REGISTRY_OPS.contains(&s)) {
        return Some(DockerHelper::Unsupported);
    }
    None
}

/// The token of `-/user/token/<token>`.
pub fn npm_logout_token<'a>(method: &Method, rest: &'a str) -> Option<&'a str> {
    if method != Method::DELETE {
        return None;
    }
    rest.strip_prefix("-/user/token/")
        .filter(|t| !t.is_empty() && !t.contains('/'))
}

/// A PyPI user/scope request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PypiScope {
    /// Redirect to the request path with a trailing slash.
    AddSlash,
    /// Serve this path below the repository's API base.
    Rest(String),
    /// The content path `<user>/<scope>/<path>`.
    Package(String),
    /// `OPTIONS`: the methods the path takes.
    Allow(&'static str),
}

const RESERVED: [&str; 3] = ["simple", "pypi", "packages"];

/// Classify `rest` below `api/pypi/<repo>/`; `None` unless it is the
/// `<user>/<scope>/...` form.
pub fn pypi_scope(method: &Method, rest: &str) -> Option<PypiScope> {
    let segs: Vec<&str> = rest.split('/').collect();
    let (user, scope, tail) = match segs.as_slice() {
        [u, s, tail @ ..] => (*u, *s, tail),
        _ => return None,
    };
    if [user, scope]
        .iter()
        .any(|s| s.is_empty() || RESERVED.contains(s))
    {
        return None;
    }
    let read = matches!(*method, Method::GET | Method::HEAD);
    let options = method == Method::OPTIONS;
    let post = method == Method::POST;
    match tail {
        [] | [""] if options => Some(PypiScope::Allow("POST,OPTIONS")),
        [] | [""] if post => Some(PypiScope::Rest(String::new())),
        ["simple"] if options => Some(PypiScope::Allow("GET,HEAD,POST,OPTIONS")),
        ["simple"] | ["simple", ""] if post => Some(PypiScope::Rest(String::new())),
        ["simple"] if read => Some(PypiScope::AddSlash),
        ["simple", name] if read && !name.is_empty() => Some(PypiScope::AddSlash),
        ["simple", more @ ..] if read && !more.is_empty() => {
            Some(PypiScope::Rest(format!("simple/{}", more.join("/"))))
        }
        ["packages", path @ ..]
            if read && path.iter().all(|s| !s.is_empty()) && !path.is_empty() =>
        {
            Some(PypiScope::Package(format!(
                "{user}/{scope}/{}",
                path.join("/")
            )))
        }
        _ => None,
    }
}

/// The handover of a format-API request, before the dispatcher's own
/// handling. `key` and `rest` are still percent-encoded.
pub async fn intercept(
    state: &crate::api::SharedState,
    auth: &CompatAuthState,
    format: FormatApi,
    key: &str,
    rest: &str,
    request: Request,
) -> Intercept {
    let method = request.method().clone();
    match format {
        FormatApi::Docker => match docker_helper(rest) {
            Some(DockerHelper::Root) if matches!(method, Method::GET | Method::HEAD) => {
                Intercept::Done(StatusCode::OK.into_response())
            }
            Some(_) => Intercept::Done(
                ArtifactoryError::bad_request(format!(
                    "Unsupported docker repository request for '{}'",
                    decode(key)
                ))
                .into_response(),
            ),
            None => Intercept::Pass(request),
        },
        FormatApi::Npm => match npm_logout_token(&method, rest) {
            Some(token) => {
                let token = decode(token);
                Intercept::Done(npm_logout(state, auth, request, &token).await)
            }
            None => Intercept::Pass(request),
        },
        FormatApi::Pypi => match pypi_scope(&method, rest) {
            None => Intercept::Pass(request),
            Some(PypiScope::AddSlash) => {
                let location = format!("{}/", request.uri().path());
                Intercept::Done(
                    (
                        StatusCode::MOVED_PERMANENTLY,
                        [(header::LOCATION, location)],
                    )
                        .into_response(),
                )
            }
            Some(PypiScope::Allow(methods)) => Intercept::Done(
                (
                    StatusCode::OK,
                    [(header::ALLOW, HeaderValue::from_static(methods))],
                )
                    .into_response(),
            ),
            Some(PypiScope::Rest(r)) => Intercept::Rest(request, r),
            Some(PypiScope::Package(path)) => Intercept::Content {
                request,
                key: key.to_string(),
                path,
            },
        },
    }
}

/// The content answer of a user/scope package path; a `404` names the
/// repository path as the original does.
pub fn scope_missing(response: Response, key: &str, path: &str) -> Response {
    if response.status() != StatusCode::NOT_FOUND {
        return response;
    }
    ArtifactoryError::not_found(format!(
        "File not found.; Path: '{}:{}'",
        decode(key),
        decode(path)
    ))
    .into_response()
}

/// The request rebuilt at `/artifactory/<key>/<path>` (query kept), for the
/// content route.
pub fn content_request(mut request: Request, key: &str, path: &str) -> Request {
    let query = request
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    if let Ok(uri) = format!("/artifactory/{key}/{path}{query}").parse::<Uri>() {
        *request.uri_mut() = uri;
    }
    request
}

fn decode(segment: &str) -> String {
    urlencoding::decode(segment)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| segment.to_string())
}

fn npm_ok(ok: bool) -> Response {
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    (status, Json(json!({ "ok": ok }))).into_response()
}

/// `npm logout`: revoke `token` when it is a live compat access token of the
/// caller (or the caller is an instance admin).
async fn npm_logout(
    state: &crate::api::SharedState,
    auth: &CompatAuthState,
    request: Request<Body>,
    token: &str,
) -> Response {
    let path = request.uri().path().to_string();
    let outcome = try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await;
    let AuthOutcome::Resolved(caller) = outcome else {
        return refusal(&path, outcome);
    };
    let Some(family) = auth
        .auth_service
        .validate_access_token(token)
        .ok()
        .and_then(|c| c.family_id)
    else {
        return npm_ok(false);
    };
    let owner: Option<Uuid> = arsenal_store::query_scalar(
        "SELECT user_id FROM compat_access_tokens WHERE token_id = $1 AND revoked_at IS NULL",
    )
    .bind(family)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let allowed = owner.is_some_and(|o| o == caller.user_id || is_unscoped_admin(&caller));
    if !allowed {
        return npm_ok(false);
    }
    match auth.auth_service.revoke_refresh_token_family(family).await {
        Ok(_) => npm_ok(true),
        Err(e) => ArtifactoryError::from(e).into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_helpers_are_told_apart_from_registry_paths() {
        assert_eq!(docker_helper(""), Some(DockerHelper::Root));
        assert_eq!(docker_helper("/"), Some(DockerHelper::Root));
        for p in [
            "a/b.txt",
            "x/token",
            "v2x",
            "v10/x",
            "v2/replication/a/b.txt",
            "v2/replication",
        ] {
            assert_eq!(docker_helper(p), Some(DockerHelper::Unsupported), "{p}");
        }
        for p in [
            "v2",
            "v2/",
            "v2/_catalog",
            "v2/token",
            "v2/app/manifests/1",
            "v2/replication/manifests/1",
            "v2/replication/sub/blobs/sha256:a",
            "v1",
            "v1/_ping",
            "v1/repositories/ns/foo/tags/latest",
        ] {
            assert_eq!(docker_helper(p), None, "{p}");
        }
    }

    #[test]
    fn npm_logout_needs_delete_and_one_segment() {
        assert_eq!(
            npm_logout_token(&Method::DELETE, "-/user/token/abc"),
            Some("abc")
        );
        assert_eq!(npm_logout_token(&Method::GET, "-/user/token/abc"), None);
        assert_eq!(npm_logout_token(&Method::DELETE, "-/user/token/"), None);
        assert_eq!(npm_logout_token(&Method::DELETE, "-/user/token/a/b"), None);
        assert_eq!(
            npm_logout_token(&Method::DELETE, "-/user/org.couchdb.user:x"),
            None
        );
    }

    #[test]
    fn pypi_user_scope_form() {
        let g = Method::GET;
        assert_eq!(pypi_scope(&g, "u/s/simple"), Some(PypiScope::AddSlash));
        assert_eq!(pypi_scope(&g, "u/s/simple/foo"), Some(PypiScope::AddSlash));
        assert_eq!(
            pypi_scope(&g, "u/s/simple/"),
            Some(PypiScope::Rest("simple/".into()))
        );
        assert_eq!(
            pypi_scope(&g, "u/s/simple/foo/"),
            Some(PypiScope::Rest("simple/foo/".into()))
        );
        assert_eq!(
            pypi_scope(&g, "u/s/simple/foo/f-1.0.tar.gz"),
            Some(PypiScope::Rest("simple/foo/f-1.0.tar.gz".into()))
        );
        assert_eq!(
            pypi_scope(&g, "u/s/packages/a/b.txt"),
            Some(PypiScope::Package("u/s/a/b.txt".into()))
        );
        assert_eq!(pypi_scope(&g, "u/s/packages/"), None);
        assert_eq!(
            pypi_scope(&Method::POST, "u/s"),
            Some(PypiScope::Rest(String::new()))
        );
        assert_eq!(
            pypi_scope(&Method::POST, "u/s/simple"),
            Some(PypiScope::Rest(String::new()))
        );
        assert_eq!(
            pypi_scope(&Method::OPTIONS, "u/s"),
            Some(PypiScope::Allow("POST,OPTIONS"))
        );
        assert!(matches!(
            pypi_scope(&Method::OPTIONS, "u/s/simple"),
            Some(PypiScope::Allow(m)) if m.contains("POST")
        ));
        // The native layouts are untouched.
        for p in [
            "simple/foo/",
            "simple/foo/f.whl",
            "pypi/foo/json",
            "foo/1.0/foo-1.0.tar.gz",
            "u/s",
            "u",
            "",
        ] {
            assert_eq!(pypi_scope(&g, p), None, "{p}");
        }
        assert_eq!(pypi_scope(&Method::POST, ""), None);
    }

    #[tokio::test]
    async fn scope_missing_renames_only_not_found() {
        let r = scope_missing(StatusCode::NOT_FOUND.into_response(), "r", "u/s/a/b.txt");
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        #[allow(clippy::disallowed_methods)]
        let b = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(
            v["errors"][0]["message"],
            "File not found.; Path: 'r:u/s/a/b.txt'"
        );
        let ok = scope_missing(StatusCode::OK.into_response(), "r", "p");
        assert_eq!(ok.status(), StatusCode::OK);
    }

    #[test]
    fn content_request_keeps_the_query() {
        let r = Request::builder()
            .uri("/artifactory/api/pypi/r/u/s/packages/a?x=1")
            .body(Body::empty())
            .unwrap();
        let r = content_request(r, "r", "u/s/a");
        assert_eq!(r.uri().to_string(), "/artifactory/r/u/s/a?x=1");
    }

    #[tokio::test]
    async fn npm_answers_carry_ok() {
        assert_eq!(npm_ok(true).status(), StatusCode::OK);
        assert_eq!(npm_ok(false).status(), StatusCode::BAD_REQUEST);
    }
}
