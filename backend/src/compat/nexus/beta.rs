//! `/service/rest/beta/...`: the beta aliases of the v1 REST routes.
//!
//! One table ([`resolve`]) maps a beta request onto the v1 route of the same
//! remainder, or onto the fault Nexus gives for a beta shape it does not
//! serve. An alias is answered by the v1 router itself (internal `oneshot`
//! with the rewritten URI, query kept), so status, body and side effects
//! cannot drift from v1, and authentication and the privilege gate run
//! exactly once, on the v1 path.
//!
//! A fault is forwarded unchanged with a [`BetaFault`] request extension: it
//! still passes the authentication layer (anonymous → 401 first, as on
//! Nexus) and is then answered by the REST catch-all, which reads the
//! extension. A client cannot set an extension, so the marker cannot be
//! forged from outside.
//!
//! REQ-NEXUS-REPOS-127..130, SECURITY-040, SYSTEM-051, FMT-B-046/047.

use axum::{
    extract::Request,
    http::{Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    Router,
};
use tower::ServiceExt;

use super::{error::NexusError, REST_PREFIX};

/// The beta prefix under [`REST_PREFIX`].
pub const BETA_PREFIX: &str = "/service/rest/beta";
/// The v1 prefix aliases are rewritten onto.
pub const V1_PREFIX: &str = "/service/rest/v1";

/// The exact body of the retired beta quota-status route (REQ-NEXUS-REPOS-128).
pub const QUOTA_RETIRED_BODY: &str = "ValidationErrorXO{id='*', message='not supported'}";

/// What a beta request resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Beta {
    /// Answer with the v1 route at this path (no query; the caller keeps it).
    Alias(String),
    /// Answer with a fault (after authentication).
    Fault(BetaFault),
}

/// A beta shape Nexus answers with a fixed fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BetaFault {
    /// Siesta 405 `METHOD_NOT_ALLOWED`.
    MethodNotAllowed,
    /// Siesta 404 `NOT_FOUND`: no such beta route.
    NotFound,
    /// 400 text [`QUOTA_RETIRED_BODY`].
    QuotaRetired,
}

impl IntoResponse for BetaFault {
    fn into_response(self) -> Response {
        match self {
            BetaFault::MethodNotAllowed => {
                NexusError::siesta(StatusCode::METHOD_NOT_ALLOWED).into_response()
            }
            BetaFault::NotFound => NexusError::siesta(StatusCode::NOT_FOUND).into_response(),
            BetaFault::QuotaRetired => {
                NexusError::plain(StatusCode::BAD_REQUEST, QUOTA_RETIRED_BODY).into_response()
            }
        }
    }
}

/// The `{format}/{type}` pairs served under `/beta/repositories/` (REQ-NEXUS-FMT-B-046).
/// Every other pair (conan hosted/group, helm group, npm group, ...) is a
/// Siesta 404 (FMT-B-047).
const BETA_FORMAT_PAIRS: &[(&str, &[&str])] = &[
    ("apt", &["hosted", "proxy"]),
    ("cocoapods", &["proxy"]),
    ("conan", &["proxy"]),
    ("gitlfs", &["hosted"]),
    ("p2", &["proxy"]),
    ("docker", &["hosted", "proxy", "group"]),
    ("go", &["hosted", "proxy", "group"]),
    ("maven", &["hosted", "proxy", "group"]),
    ("nuget", &["hosted", "proxy", "group"]),
    ("pypi", &["hosted", "proxy", "group"]),
    ("r", &["hosted", "proxy", "group"]),
    ("raw", &["hosted", "proxy", "group"]),
    ("rubygems", &["hosted", "proxy", "group"]),
    ("yum", &["hosted", "proxy", "group"]),
    ("helm", &["hosted", "proxy"]),
    ("npm", &["hosted", "proxy"]),
];

/// The repository actions aliased under `/beta/repositories/{name}/` (REQ-NEXUS-REPOS-130).
const REPO_ACTIONS: [&str; 3] = ["invalidate-cache", "rebuild-index", "health-check"];

/// Blob store types whose beta routes repeat the type segment (`file/file`).
const DOUBLED_STORE_TYPES: [&str; 3] = ["file", "s3", "group"];

/// Resolves `rest`, the path after [`BETA_PREFIX`] (empty or starting with `/`).
pub fn resolve(method: &Method, rest: &str) -> Beta {
    let alias = |v1: &str| Beta::Alias(format!("{V1_PREFIX}{v1}"));
    let not_found = Beta::Fault(BetaFault::NotFound);
    let segs: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
    match segs.as_slice() {
        // Security: everything is the v1 route, except user create/update.
        ["security", "users"] | ["security", "users", ""] if method == Method::POST => {
            Beta::Fault(BetaFault::MethodNotAllowed)
        }
        ["security", "users", _] if method == Method::PUT => {
            Beta::Fault(BetaFault::MethodNotAllowed)
        }
        // A trailing `/` on a collection path (`users/`, `ssl/`,
        // `ssl/truststore/`) is ignored (REQ-NEXUS-SECURITY-040).
        ["security", ..] => alias(rest.trim_end_matches('/')),

        // Blob stores.
        ["blobstores", _, "quota-status"] if method == Method::GET => {
            Beta::Fault(BetaFault::QuotaRetired)
        }
        ["blobstores", t, again, tail @ ..] if DOUBLED_STORE_TYPES.contains(t) && t == again => {
            let mut v1 = format!("/blobstores/{t}");
            for s in tail {
                v1.push('/');
                v1.push_str(s);
            }
            alias(&v1)
        }
        // `/beta/blobstores/file/<name>` is not a beta shape; a bare
        // `/beta/blobstores/<type>` is still the generic delete of a store
        // with that name.
        ["blobstores", t, _, ..] if DOUBLED_STORE_TYPES.contains(t) => not_found,
        ["blobstores", t] if DOUBLED_STORE_TYPES.contains(t) && method != Method::DELETE => {
            not_found
        }
        ["blobstores", ..] => alias(rest),

        ["routing-rules", ..] => alias(rest),

        // Repositories.
        ["repositories"] | ["repositories", ""] => alias(rest),
        ["repositories", _name] => {
            if method == Method::DELETE {
                alias(rest)
            } else {
                Beta::Fault(BetaFault::MethodNotAllowed)
            }
        }
        ["repositories", _name, action] if REPO_ACTIONS.contains(action) => alias(rest),
        ["repositories", format, kind] | ["repositories", format, kind, _] => {
            if beta_format_pair(format, kind) {
                alias(rest)
            } else {
                not_found
            }
        }

        // System.
        ["email", ..] => alias(rest),
        ["system", "license"] => alias(rest),
        // Beta-only: the per-node checks have no v1 twin; the router
        // serves them under their own beta path (REQ-NEXUS-SYSTEM-003).
        ["status", "check", node] if !node.is_empty() => {
            Beta::Alias(format!("{BETA_PREFIX}{rest}"))
        }

        _ => not_found,
    }
}

fn beta_format_pair(format: &str, kind: &str) -> bool {
    BETA_FORMAT_PAIRS
        .iter()
        .any(|(f, kinds)| *f == format && kinds.contains(&kind))
}

/// The beta routes, mounted outside the authentication layers: `v1` is the
/// whole authenticated Nexus REST router (state applied), which answers
/// both aliases and faults.
pub fn routes<S: Clone + Send + Sync + 'static>(v1: Router) -> Router<S> {
    // `nest_service`, not a `/*rest` route: a nested service's tail is not
    // recorded as a path parameter, so the v1 handler's `Path` extractor
    // sees only its own parameters (a wildcard route's `rest` would be
    // appended to them and break every `Path<String>`).
    let service = tower::service_fn(move |req: Request| {
        let v1 = v1.clone();
        async move { Ok::<_, std::convert::Infallible>(forward(v1, req).await) }
    });
    Router::new().nest_service(BETA_PREFIX, service)
}

/// `req` arrives with the beta prefix stripped (`nest_service`).
async fn forward(v1: Router, mut req: Request) -> Response {
    let rest = req.uri().path().to_string();
    let rest = if rest == "/" { "" } else { rest.as_str() };
    let (target, fault) = match resolve(req.method(), rest) {
        Beta::Alias(v1_path) => (v1_path, None),
        Beta::Fault(fault) => (format!("{BETA_PREFIX}{rest}"), Some(fault)),
    };
    match rewrite(req.uri(), &target) {
        Some(uri) => *req.uri_mut() = uri,
        None => {
            *req.uri_mut() = Uri::from_static(BETA_PREFIX);
            req.extensions_mut().insert(BetaFault::NotFound);
        }
    }
    if let Some(fault) = fault {
        req.extensions_mut().insert(fault);
    }
    match v1.oneshot(req).await {
        Ok(resp) => resp,
        Err(never) => match never {},
    }
}

/// `uri` with its path replaced by `path` (query kept).
fn rewrite(uri: &Uri, path: &str) -> Option<Uri> {
    debug_assert!(path.starts_with(REST_PREFIX));
    let pq = match uri.query() {
        Some(q) => format!("{path}?{q}"),
        None => path.to_string(),
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(pq.parse().ok()?);
    Uri::from_parts(parts).ok()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::extract::Extension;
    use axum::http::header;
    use axum::routing::any;

    fn alias(p: &str) -> Beta {
        Beta::Alias(format!("{V1_PREFIX}{p}"))
    }

    #[test]
    fn beta_security_trailing_slash_is_ignored() {
        use Method as M;
        for (m, p, v1) in [
            (M::GET, "/security/users/", "/security/users"),
            (M::GET, "/security/ssl/", "/security/ssl"),
            (
                M::GET,
                "/security/ssl/truststore/",
                "/security/ssl/truststore",
            ),
            (
                M::POST,
                "/security/ssl/truststore/",
                "/security/ssl/truststore",
            ),
            (M::DELETE, "/security/users/u1", "/security/users/u1"),
        ] {
            assert_eq!(resolve(&m, p), alias(v1), "{m} {p}");
        }
        assert_eq!(
            resolve(&M::POST, "/security/users/"),
            Beta::Fault(BetaFault::MethodNotAllowed)
        );
    }

    #[test]
    fn spec_beta_routes_resolve() {
        use Method as M;
        let nf = Beta::Fault(BetaFault::NotFound);
        let mna = Beta::Fault(BetaFault::MethodNotAllowed);
        let cases: Vec<(Method, &str, Beta)> = vec![
            // REPOS-127
            (M::GET, "/blobstores", alias("/blobstores")),
            (M::POST, "/blobstores/file/file", alias("/blobstores/file")),
            (
                M::GET,
                "/blobstores/file/file/b1",
                alias("/blobstores/file/b1"),
            ),
            (
                M::PUT,
                "/blobstores/file/file/b1",
                alias("/blobstores/file/b1"),
            ),
            (M::DELETE, "/blobstores/b1", alias("/blobstores/b1")),
            (M::POST, "/blobstores/s3/s3", alias("/blobstores/s3")),
            (M::GET, "/blobstores/s3/s3/b1", alias("/blobstores/s3/b1")),
            (M::PUT, "/blobstores/s3/s3/b1", alias("/blobstores/s3/b1")),
            // REPOS-131, 132, 133..135
            (M::DELETE, "/blobstores/s3/s3", alias("/blobstores/s3")),
            (
                M::POST,
                "/blobstores/test-connection",
                alias("/blobstores/test-connection"),
            ),
            (
                M::GET,
                "/blobstores/group/group/g",
                alias("/blobstores/group/g"),
            ),
            (
                M::POST,
                "/blobstores/group/group",
                alias("/blobstores/group"),
            ),
            (
                M::POST,
                "/blobstores/group/group/promote/b",
                alias("/blobstores/group/promote/b"),
            ),
            (
                M::POST,
                "/blobstores/group/group/convert/b/c",
                alias("/blobstores/group/convert/b/c"),
            ),
            (M::GET, "/blobstores/file/b1", nf.clone()),
            (M::DELETE, "/blobstores/file", alias("/blobstores/file")),
            // REPOS-128
            (
                M::GET,
                "/blobstores/b1/quota-status",
                Beta::Fault(BetaFault::QuotaRetired),
            ),
            // REPOS-129
            (M::GET, "/routing-rules", alias("/routing-rules")),
            (M::POST, "/routing-rules", alias("/routing-rules")),
            (M::PUT, "/routing-rules/r", alias("/routing-rules/r")),
            (M::DELETE, "/routing-rules/r", alias("/routing-rules/r")),
            // REPOS-130
            (
                M::POST,
                "/repositories/r/invalidate-cache",
                alias("/repositories/r/invalidate-cache"),
            ),
            (
                M::POST,
                "/repositories/r/rebuild-index",
                alias("/repositories/r/rebuild-index"),
            ),
            (
                M::DELETE,
                "/repositories/r/health-check",
                alias("/repositories/r/health-check"),
            ),
            (M::DELETE, "/repositories/r", alias("/repositories/r")),
            (M::GET, "/repositories/r", mna.clone()),
            // SECURITY-040
            (M::GET, "/security/users", alias("/security/users")),
            (M::GET, "/security/users/", alias("/security/users")),
            (M::DELETE, "/security/users/u", alias("/security/users/u")),
            (M::POST, "/security/users", mna.clone()),
            (M::POST, "/security/users/", mna.clone()),
            (M::PUT, "/security/users/u", mna.clone()),
            (M::PUT, "/security/roles/r", alias("/security/roles/r")),
            (
                M::POST,
                "/security/privileges/wildcard",
                alias("/security/privileges/wildcard"),
            ),
            (M::GET, "/security/ssl", alias("/security/ssl")),
            (
                M::POST,
                "/security/ldap/change-order",
                alias("/security/ldap/change-order"),
            ),
            // SYSTEM-051
            (M::GET, "/email", alias("/email")),
            (M::POST, "/email/verify", alias("/email/verify")),
            (M::DELETE, "/system/license", alias("/system/license")),
            // FMT-B-046 / 047
            (
                M::GET,
                "/repositories/maven/hosted/m",
                alias("/repositories/maven/hosted/m"),
            ),
            (
                M::POST,
                "/repositories/apt/proxy",
                alias("/repositories/apt/proxy"),
            ),
            (
                M::PUT,
                "/repositories/npm/proxy/n",
                alias("/repositories/npm/proxy/n"),
            ),
            (M::GET, "/repositories/conan/hosted/c", nf.clone()),
            (M::POST, "/repositories/conan/group", nf.clone()),
            (M::PUT, "/repositories/helm/group/h", nf.clone()),
            (M::GET, "/repositories/npm/group/n", nf.clone()),
            // Not beta routes.
            (M::GET, "", nf.clone()),
            (M::GET, "/status", nf.clone()),
            (
                M::GET,
                "/status/check/cluster",
                Beta::Alias("/service/rest/beta/status/check/cluster".into()),
            ),
            (M::GET, "/status/check/", nf.clone()),
            (M::GET, "/nope", nf.clone()),
        ];
        for (m, rest, want) in cases {
            assert_eq!(resolve(&m, rest), want, "{m} {rest}");
        }
    }

    #[test]
    fn rewrite_keeps_the_query() {
        let uri: Uri = "/service/rest/beta/repositories/r/health-check?source=x"
            .parse()
            .unwrap();
        let out = rewrite(&uri, "/service/rest/v1/repositories/r/health-check").unwrap();
        assert_eq!(
            out.to_string(),
            "/service/rest/v1/repositories/r/health-check?source=x"
        );
    }

    async fn echo(req: Request) -> String {
        format!("{} {}", req.method(), req.uri())
    }

    async fn fault(f: Option<Extension<BetaFault>>) -> Response {
        match f {
            Some(Extension(f)) => f.into_response(),
            None => StatusCode::IM_A_TEAPOT.into_response(),
        }
    }

    async fn call(method: Method, uri: &str) -> (StatusCode, Option<String>, String) {
        let v1 = Router::new()
            .route(
                "/service/rest/v1/repositories/{name}/rebuild-index",
                any(
                    |axum::extract::Path(name): axum::extract::Path<String>| async move {
                        format!("rebuild {name}")
                    },
                ),
            )
            .route("/service/rest/v1/{*rest}", any(echo))
            .route("/service/rest/{*rest}", any(fault));
        let app: Router = routes(v1);
        let resp = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let ctype = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string());
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, ctype, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn aliases_reach_the_v1_router_and_faults_carry_the_marker() {
        let (s, _, b) = call(Method::POST, "/service/rest/beta/blobstores/file/file?x=1").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(b, "POST /service/rest/v1/blobstores/file?x=1");

        // The v1 handler's `Path` sees only its own parameter.
        let (s, _, b) = call(
            Method::POST,
            "/service/rest/beta/repositories/r1/rebuild-index",
        )
        .await;
        assert_eq!((s, b.as_str()), (StatusCode::OK, "rebuild r1"));

        let (s, _, b) = call(Method::GET, "/service/rest/beta/repositories/r").await;
        assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
        assert!(b.contains("METHOD_NOT_ALLOWED"));

        let (s, ct, b) = call(Method::GET, "/service/rest/beta/blobstores/b/quota-status").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(ct.unwrap().starts_with("text/plain"));
        assert_eq!(b, QUOTA_RETIRED_BODY);

        for uri in ["/service/rest/beta", "/service/rest/beta/status"] {
            let (s, _, b) = call(Method::GET, uri).await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
            assert!(b.contains("NOT_FOUND"), "{uri}");
        }
    }
}
