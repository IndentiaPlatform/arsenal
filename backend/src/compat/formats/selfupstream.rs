//! Self-upstream remotes (F0.5b).
//!
//! Artifactory accepts a remote repository whose URL points at the same
//! server (`http://<this host>/artifactory/<local>`): a Debian, RPM or Conda
//! remote over a local of the same instance is a common setup. The fork's
//! outbound address policy refuses loopback in every context, so such a
//! remote was refused on create and could not fetch either.
//!
//! This module recognises an **exact self-origin** and serves the remote's
//! upstream requests in process: the outbound request is turned into an
//! `http::Request` and run through the application router with `oneshot`,
//! instead of opening a connection to loopback. The SSRF guard is untouched
//! for every other URL: no loopback exception, and no port oracle, because a
//! self-origin is never dialled.
//!
//! Self-origins are the HTTP bind address (an unspecified or loopback bind
//! also answers as `localhost`, `127.0.0.1` and `[::1]` on the same port)
//! plus the base URLs listed in `COMPAT_SELF_BASE_URLS` (comma separated,
//! for the public host name behind a reverse proxy). Request `Host` headers
//! are deliberately not learned: a forged one would redirect every remote of
//! that host into the process.
//!
//! Three one-line hooks reach this module: `main.rs` ([`install`]),
//! `repository_service::validate_remote_upstream` ([`is_self_url`]) and the
//! proxy's `client_for` / `send_upstream_audited` ([`is_self_url`],
//! [`intercept`]).

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::OnceLock;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::Router;
use http::{header, HeaderValue, StatusCode};
use reqwest::ResponseBuilderExt;
use tower::ServiceExt;

/// How deep a chain of self-upstream requests may nest (remote over a remote
/// over ...). A remote pointing at itself stops here with `508`.
const MAX_DEPTH: u8 = 4;

/// Redirects followed in process (the network client follows them too).
const MAX_REDIRECTS: u8 = 5;

tokio::task_local! {
    static DEPTH: u8;
}

/// One origin this server answers on: scheme, lower-case host, port.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

impl Origin {
    fn of(url: &url::Url) -> Option<Self> {
        Some(Self {
            scheme: url.scheme().to_ascii_lowercase(),
            host: normalise_host(url.host_str()?),
            port: url.port_or_known_default()?,
        })
    }
}

struct SelfUpstream {
    router: Router,
    origins: Vec<Origin>,
}

static INSTALLED: OnceLock<SelfUpstream> = OnceLock::new();

/// Register the served router and the self-origins (called once from
/// `main.rs` with the final application router and `BIND_ADDRESS`).
pub fn install(router: Router, bind_address: &str) {
    let extra = std::env::var("COMPAT_SELF_BASE_URLS").unwrap_or_default();
    let origins = self_origins(bind_address, &extra);
    tracing::debug!(?origins, "self-upstream origins");
    let _ = INSTALLED.set(SelfUpstream { router, origins });
}

/// Whether `url` names this server (an exact self-origin). Always `false`
/// before [`install`], so tests and tools without a served router keep the
/// plain outbound policy.
pub fn is_self_url(url: &str) -> bool {
    INSTALLED
        .get()
        .is_some_and(|s| matches_origin(&s.origins, url))
}

/// Run `request` through the served application router (a content read on
/// behalf of a client API). `None` before [`install`].
pub async fn oneshot(request: http::Request<Body>) -> Option<axum::response::Response> {
    let router = INSTALLED.get()?.router.clone();
    Some(match router.oneshot(request).await {
        Ok(r) => r,
        Err(never) => match never {},
    })
}

/// Whether the current task serves an in-process upstream fetch of a
/// remote of this server (not a client download).
pub fn in_upstream_fetch() -> bool {
    DEPTH.try_with(|d| *d > 0).unwrap_or(false)
}

/// The response future of an in-process upstream request.
pub type LocalResponse = Pin<Box<dyn Future<Output = reqwest::Response> + Send>>;

/// Serve `request` in process when it targets a self-origin; hand it back
/// untouched otherwise, for the network client.
// The request is handed back by value on every network fetch; boxing it
// would add an allocation to the hot path for no gain.
#[allow(clippy::result_large_err)]
pub fn intercept(request: reqwest::Request) -> Result<LocalResponse, reqwest::Request> {
    let Some(installed) = INSTALLED.get() else {
        return Err(request);
    };
    if !matches_origin(&installed.origins, request.url().as_str()) {
        return Err(request);
    }
    let router = installed.router.clone();
    let origins = installed.origins.clone();
    let depth = DEPTH.try_with(|d| *d).unwrap_or(0);
    Ok(Box::pin(async move {
        if depth >= MAX_DEPTH {
            let url = request.url().clone();
            return plain(
                StatusCode::LOOP_DETECTED,
                "self-upstream request chain too deep",
                url,
            );
        }
        DEPTH.scope(depth + 1, run(router, origins, request)).await
    }))
}

/// Run `request` through `router`, following same-origin redirects.
async fn run(router: Router, origins: Vec<Origin>, request: reqwest::Request) -> reqwest::Response {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let mut url = request.url().clone();
    let mut body = request;
    let mut hops = 0u8;
    loop {
        let response = match to_http(body) {
            Ok(req) => match router.clone().oneshot(req).await {
                Ok(resp) => resp,
                Err(never) => match never {},
            },
            Err(e) => return plain(StatusCode::BAD_GATEWAY, &e, url),
        };
        let next = redirect_target(&url, response.status(), response.headers())
            .filter(|next| hops < MAX_REDIRECTS && matches_origin(&origins, next.as_str()));
        let Some(next) = next else {
            return from_http(response, url);
        };
        hops += 1;
        url = next;
        // A redirect is replayed without a body, as GET for 301-303.
        let mut req = reqwest::Request::new(
            if response.status() == StatusCode::SEE_OTHER || method == http::Method::POST {
                http::Method::GET
            } else {
                method.clone()
            },
            url.clone(),
        );
        *req.headers_mut() = headers.clone();
        req.headers_mut().remove(header::CONTENT_LENGTH);
        req.headers_mut().remove(header::CONTENT_TYPE);
        body = req;
    }
}

/// The `Location` of a redirect response, resolved against `base`.
fn redirect_target(
    base: &url::Url,
    status: StatusCode,
    headers: &http::HeaderMap,
) -> Option<url::Url> {
    if !status.is_redirection() || status == StatusCode::NOT_MODIFIED {
        return None;
    }
    let location = headers.get(header::LOCATION)?.to_str().ok()?;
    base.join(location).ok()
}

/// `reqwest::Request` → router request: origin-form URI, `Host` from the URL
/// (base-URL resolution and URL rewriting see the self-origin) and a loopback
/// `ConnectInfo` peer.
fn to_http(request: reqwest::Request) -> Result<http::Request<Body>, String> {
    let url = request.url().clone();
    let http_req: http::Request<reqwest::Body> =
        http::Request::try_from(request).map_err(|e| e.to_string())?;
    let (mut parts, body) = http_req.into_parts();
    let mut target = url.path().to_string();
    if let Some(q) = url.query() {
        target.push('?');
        target.push_str(q);
    }
    parts.uri = target
        .parse()
        .map_err(|e: http::uri::InvalidUri| e.to_string())?;
    let host = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_string(),
    };
    if let Ok(v) = HeaderValue::from_str(&host) {
        parts.headers.insert(header::HOST, v);
    }
    parts
        .extensions
        .insert(ConnectInfo(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))));
    Ok(http::Request::from_parts(parts, Body::new(body)))
}

/// Router response → `reqwest::Response` with `url` as its final URL.
fn from_http(response: http::Response<Body>, url: url::Url) -> reqwest::Response {
    let (parts, body) = response.into_parts();
    let mut builder = http::Response::builder()
        .status(parts.status)
        .version(parts.version)
        .url(url);
    if let Some(h) = builder.headers_mut() {
        *h = parts.headers;
    }
    match builder.body(reqwest::Body::wrap_stream(body.into_data_stream())) {
        Ok(r) => reqwest::Response::from(r),
        Err(_) => reqwest::Response::from(http::Response::new(reqwest::Body::from(""))),
    }
}

fn plain(status: StatusCode, message: &str, url: url::Url) -> reqwest::Response {
    let r = http::Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain")
        .url(url)
        .body(reqwest::Body::from(message.to_string()))
        .unwrap_or_else(|_| http::Response::new(reqwest::Body::from("")));
    reqwest::Response::from(r)
}

fn matches_origin(origins: &[Origin], url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    Origin::of(&parsed).is_some_and(|o| origins.contains(&o))
}

fn normalise_host(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// The origins of `bind_address` (`ip:port`) plus every base URL in `extra`.
fn self_origins(bind_address: &str, extra: &str) -> Vec<Origin> {
    let mut out = Vec::new();
    if let Ok(addr) = bind_address.parse::<SocketAddr>() {
        let port = addr.port();
        let mut hosts = vec![normalise_host(&addr.ip().to_string())];
        if addr.ip().is_unspecified() || addr.ip().is_loopback() {
            hosts.extend(
                ["localhost", "127.0.0.1", "::1"]
                    .iter()
                    .map(|h| h.to_string()),
            );
        }
        if addr.ip().is_unspecified() {
            // An unspecified bind answers on loopback only for self-origin
            // purposes; it is never matched as `0.0.0.0` / `::`.
            hosts.retain(|h| {
                !h.parse::<IpAddr>()
                    .map(|ip| ip.is_unspecified())
                    .unwrap_or(false)
            });
        }
        for host in hosts {
            let o = Origin {
                scheme: "http".into(),
                host,
                port,
            };
            if !out.contains(&o) {
                out.push(o);
            }
        }
    }
    for base in extra.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(o) = url::Url::parse(base).ok().as_ref().and_then(Origin::of) {
            if !out.contains(&o) {
                out.push(o);
            }
        }
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;

    fn origins() -> Vec<Origin> {
        self_origins("127.0.0.1:8280", "https://repo.example.com, not a url")
    }

    #[test]
    fn loopback_bind_answers_on_every_loopback_name() {
        let o = origins();
        for url in [
            "http://127.0.0.1:8280/artifactory/x",
            "http://localhost:8280/artifactory/x",
            "http://LOCALHOST:8280/",
            "http://[::1]:8280/artifactory/x",
            "https://repo.example.com/artifactory/x",
            "https://repo.example.com:443/x",
        ] {
            assert!(matches_origin(&o, url), "{url}");
        }
    }

    #[test]
    fn other_ports_schemes_and_hosts_are_not_self() {
        let o = origins();
        for url in [
            "http://127.0.0.1:8281/artifactory/x",
            "https://127.0.0.1:8280/x",
            "http://127.0.0.2:8280/x",
            "http://repo.example.com/x",
            "http://169.254.169.254/latest/meta-data/",
            "not a url",
        ] {
            assert!(!matches_origin(&o, url), "{url}");
        }
    }

    #[test]
    fn unspecified_bind_maps_to_loopback_only() {
        let o = self_origins("0.0.0.0:8080", "");
        assert!(matches_origin(&o, "http://localhost:8080/"));
        assert!(matches_origin(&o, "http://127.0.0.1:8080/"));
        assert!(!matches_origin(&o, "http://0.0.0.0:8080/"));
        let o = self_origins("10.1.2.3:8080", "");
        assert!(matches_origin(&o, "http://10.1.2.3:8080/"));
        assert!(!matches_origin(&o, "http://localhost:8080/"));
        assert!(self_origins("garbage", "").is_empty());
    }

    #[test]
    fn redirect_targets_resolve_relative_locations() {
        let base = url::Url::parse("http://127.0.0.1:8280/artifactory/a/b").unwrap();
        let mut h = http::HeaderMap::new();
        h.insert(header::LOCATION, HeaderValue::from_static("c/d"));
        assert_eq!(
            redirect_target(&base, StatusCode::FOUND, &h)
                .unwrap()
                .as_str(),
            "http://127.0.0.1:8280/artifactory/a/c/d"
        );
        assert!(redirect_target(&base, StatusCode::OK, &h).is_none());
        assert!(redirect_target(&base, StatusCode::NOT_MODIFIED, &h).is_none());
        assert!(redirect_target(&base, StatusCode::FOUND, &http::HeaderMap::new()).is_none());
    }

    fn test_router() -> Router {
        Router::new()
            .route(
                "/echo",
                get(|headers: http::HeaderMap, uri: http::Uri| async move {
                    format!(
                        "{} {} {}",
                        uri,
                        headers
                            .get(header::HOST)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("-"),
                        headers
                            .get(header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("-"),
                    )
                }),
            )
            .route(
                "/moved",
                get(|| async {
                    http::Response::builder()
                        .status(StatusCode::FOUND)
                        .header(header::LOCATION, "/echo?r=1")
                        .body(Body::empty())
                        .unwrap()
                }),
            )
            .route(
                "/away",
                get(|| async {
                    http::Response::builder()
                        .status(StatusCode::FOUND)
                        .header(header::LOCATION, "https://elsewhere.example/x")
                        .body(Body::empty())
                        .unwrap()
                }),
            )
    }

    fn request(url: &str) -> reqwest::Request {
        let mut r = reqwest::Request::new(http::Method::GET, url::Url::parse(url).unwrap());
        r.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic eA=="),
        );
        r
    }

    #[tokio::test]
    async fn run_serves_in_process_with_host_auth_and_redirects() {
        let o = origins();
        let resp = run(
            test_router(),
            o.clone(),
            request("http://localhost:8280/echo?a=b"),
        )
        .await;
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.url().as_str(), "http://localhost:8280/echo?a=b");
        assert_eq!(
            resp.text().await.unwrap(),
            "/echo?a=b localhost:8280 Basic eA=="
        );

        let resp = run(
            test_router(),
            o.clone(),
            request("http://127.0.0.1:8280/moved"),
        )
        .await;
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.url().as_str(), "http://127.0.0.1:8280/echo?r=1");
        assert!(resp
            .text()
            .await
            .unwrap()
            .starts_with("/echo?r=1 127.0.0.1:8280"));

        // A redirect off this server is handed back, not followed.
        let resp = run(test_router(), o, request("http://127.0.0.1:8280/away")).await;
        assert_eq!(resp.status(), 302);
    }

    #[tokio::test]
    async fn installed_router_intercepts_only_self_origins() {
        // A non-loopback bind no other test uses (nextest runs each test in
        // its own process; the origin keeps a plain `cargo test` run safe).
        install(test_router(), "10.255.255.254:65001");
        assert!(is_self_url("http://10.255.255.254:65001/echo"));
        let other = request("http://10.255.255.254:65002/echo");
        assert!(intercept(other).is_err());
        let Ok(local) = intercept(request("http://10.255.255.254:65001/echo")) else {
            panic!("self-origin not intercepted");
        };
        let resp = local.await;
        assert_eq!(resp.status(), 200);
        // At the depth limit the chain is cut with 508.
        let Ok(local) = intercept(request("http://10.255.255.254:65001/echo")) else {
            panic!("self-origin not intercepted");
        };
        let resp = DEPTH.scope(MAX_DEPTH, local).await;
        assert_eq!(resp.status(), 200, "depth is read when intercept is called");
        let resp = DEPTH
            .scope(MAX_DEPTH, async {
                match intercept(request("http://10.255.255.254:65001/echo")) {
                    Ok(f) => f.await,
                    Err(_) => panic!("self-origin not intercepted"),
                }
            })
            .await;
        assert_eq!(resp.status(), 508);
    }

    #[tokio::test]
    async fn depth_limit_stops_a_self_loop() {
        // Without `install` nothing is intercepted.
        assert!(!is_self_url("http://127.0.0.1:8280/x"));
        let deep = DEPTH
            .scope(MAX_DEPTH, async {
                DEPTH.try_with(|d| *d).unwrap_or(0) >= MAX_DEPTH
            })
            .await;
        assert!(deep);
        let r = plain(
            StatusCode::LOOP_DETECTED,
            "x",
            url::Url::parse("http://127.0.0.1:8280/").unwrap(),
        );
        assert_eq!(r.status(), 508);
    }
}
