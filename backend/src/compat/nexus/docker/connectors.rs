//! Per-repository docker connector listeners (PLAN-nexus N0.4).
//!
//! Nexus serves each docker repository with `docker.httpPort` on its own
//! port, where image names carry no repository (`<host>:5000/<image>`). A
//! connector here is a listener on `<bind ip>:<httpPort>` that serves only
//! `/v2[/...]`: the path is moved under `/repository/<repo>/v2/...` and the
//! request goes through the whole application router, so authentication,
//! the repository-view privileges and the content dispatcher are the ones of
//! the main port. `Location` headers come back without the prefix.
//!
//! The set of listeners is reconciled from the `nexus_repo_config` rows at
//! boot, after every side-row change ([`changed`]) and every 30 s (a port a
//! bind failed on is tried again). A bind failure is logged; it never fails
//! the repository API call (Nexus stores the port regardless).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::OnceLock;
use std::time::Duration;

use arsenal_store::StorePool;
use axum::{
    extract::Request,
    http::{header, HeaderValue, StatusCode, Uri},
    response::{IntoResponse, Response},
    Router,
};
use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::store;
use crate::compat::nexus::CONTENT_PREFIX;

/// How often the listeners are reconciled without a change notice.
const RECONCILE_EVERY: Duration = Duration::from_secs(30);

static CHANGED: OnceLock<Notify> = OnceLock::new();

/// A docker/oci side row changed: reconcile the listeners now. A no-op
/// before [`start`] (tests, tools).
pub fn changed() {
    if let Some(n) = CHANGED.get() {
        n.notify_one();
    }
}

/// The `docker.httpPort` of a repository document, when set and valid.
pub fn http_port(document: &Value) -> Option<u16> {
    document
        .get("docker")?
        .get("httpPort")?
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
}

/// Port → repository name of every connector that should be listening.
/// A port claimed twice (the API refuses it) goes to the first name.
pub fn wanted(rows: &[(String, String, Value)]) -> HashMap<u16, String> {
    let mut out = HashMap::new();
    for (name, _, doc) in rows {
        if let Some(port) = http_port(doc) {
            out.entry(port).or_insert_with(|| name.clone());
        }
    }
    out
}

/// The main-port path of a connector request (`path_and_query` as sent):
/// `/v2[/...]` → `/repository/<repo>/v2[/...]`; anything else is not served.
pub fn inward(repo: &str, path_and_query: &str) -> Option<String> {
    let rest = path_and_query.strip_prefix("/v2")?;
    if !(rest.is_empty() || rest.starts_with('/') || rest.starts_with('?')) {
        return None;
    }
    let rest = if rest.is_empty() || rest.starts_with('?') {
        format!("/{rest}")
    } else {
        rest.to_string()
    };
    Some(prefix_mount_from(
        repo,
        &format!("{CONTENT_PREFIX}/{}/v2{rest}", urlencoding::encode(repo)),
    ))
}

/// Prefix the `from` query parameter of a blob-mount request with the
/// connector's repository.
///
/// An image name on a docker connector is relative to that connector's
/// repository, so `POST /v2/<image>/blobs/uploads/?mount=<digest>&from=<other>`
/// names `other` in the SAME repository. The native mount resolver addresses
/// images as `<repo key>/<image>` (it splits on the first `/`), so handing it
/// the bare `from=<other>` makes it look for a repository named after the
/// first path segment, find none and decline the mount. The client then
/// re-uploads every layer it already had. Rewriting the parameter here — the
/// one place that knows the connector's repository — keeps the native resolver
/// untouched and makes `skopeo`/`buildah` layer reuse actually mount.
///
/// A `from` that already carries the repository prefix is left alone, so a
/// caller that addresses the native form explicitly still works.
fn prefix_mount_from(repo: &str, target: &str) -> String {
    let Some((path, query)) = target.split_once('?') else {
        return target.to_string();
    };
    let prefixed: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some(("from", value)) if !value.is_empty() => {
                let decoded_prefix = format!("{}/", urlencoding::encode(repo));
                if value.starts_with(&decoded_prefix) || value.starts_with(&format!("{repo}/")) {
                    pair.to_string()
                } else {
                    format!("from={decoded_prefix}{value}")
                }
            }
            _ => pair.to_string(),
        })
        .collect();
    format!("{path}?{}", prefixed.join("&"))
}

/// A `Location` the main port gave back, as the connector client must see
/// it: `/repository/<repo>/v2/...` → `/v2/...` (absolute URLs too).
pub fn outward(repo: &str, location: &str) -> String {
    let prefix = format!("{CONTENT_PREFIX}/{}/v2/", urlencoding::encode(repo));
    let location = location.replacen(&prefix, "/v2/", 1);
    // The native router names a repository-relative image `<repo key>/<image>`
    // (#5794), which is right on the main port but wrong on a connector: there
    // the client's whole namespace IS this repository. Without this the `Link`
    // of a paginated `tags/list` points at `/v2/<repo key>/<image>/tags/list`,
    // which no connector route serves, so a paginating client (crane, regctl)
    // gets a 404 on page two. The JSON `name` is already rewritten on the main
    // port (`compat::oci::tags_list_name`); this is its connector counterpart.
    let key_prefix = format!("/v2/{}/", urlencoding::encode(repo));
    if location.starts_with(&key_prefix) {
        return location.replacen(&key_prefix, "/v2/", 1);
    }
    // Absolute URLs (`http://host/repository/<repo>/v2/...`) already matched
    // above; an absolute URL that still carries the key needs it stripped
    // after the origin.
    if let Some(idx) = location.find(&key_prefix) {
        let mut out = String::with_capacity(location.len());
        out.push_str(&location[..idx]);
        out.push_str(&location[idx..].replacen(&key_prefix, "/v2/", 1));
        return out;
    }
    location
}

/// One connector request through the application router.
/// Marks a request that arrived on a docker connector port: those bind
/// directly, past any reverse proxy, so no proxy-asserted header (rutauth)
/// is trusted on them.
#[derive(Debug, Clone, Copy)]
pub struct ViaConnector;

async fn forward(app: Router, repo: String, mut req: Request) -> Response {
    req.extensions_mut().insert(ViaConnector);
    let pq = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let Some(target) = inward(&repo, &pq) else {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    };
    let Ok(uri) = target.parse::<Uri>() else {
        return NexusError::html(StatusCode::BAD_REQUEST).into_response();
    };
    *req.uri_mut() = uri;
    let mut resp = match app.oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    for name in [header::LOCATION, header::LINK] {
        if let Some(v) = resp.headers().get(&name).and_then(|v| v.to_str().ok()) {
            if let Ok(v) = HeaderValue::from_str(&outward(&repo, v)) {
                resp.headers_mut().insert(name, v);
            }
        }
    }
    resp
}

/// The router a connector serves.
pub fn connector_router(app: Router, repo: String) -> Router {
    Router::new().fallback(move |req: Request| forward(app.clone(), repo.clone(), req))
}

struct Running {
    repo: String,
    stop: CancellationToken,
}

/// Start the reconciler: connectors bind on `bind_ip` (or
/// `NEXUS_CONNECTOR_BIND` when set) and serve `app`.
pub fn start(app: Router, db: StorePool, bind_ip: IpAddr, shutdown: CancellationToken) {
    // The Nexus task scheduler shares this startup hook (PLAN-nexus N5.2).
    crate::compat::nexus::system::tasks::spawn_scheduler(db.clone(), shutdown.clone());
    // And the root form of `pathEnabled` docker repositories (N6.1).
    super::path_form::install(app.clone(), db.clone());
    let bind_ip = std::env::var("NEXUS_CONNECTOR_BIND")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(bind_ip);
    let notify = CHANGED.get_or_init(Notify::new);
    tokio::spawn(async move {
        let mut running: HashMap<u16, Running> = HashMap::new();
        loop {
            reconcile(&app, &db, bind_ip, &mut running).await;
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(RECONCILE_EVERY) => {}
                _ = shutdown.cancelled() => break,
            }
        }
        for (_, r) in running {
            r.stop.cancel();
        }
    });
}

/// The ports connectors may bind: `NEXUS_CONNECTOR_PORTS` (`min-max`),
/// unprivileged ports by default. A malformed value keeps the default.
fn port_range(spec: Option<&str>) -> std::ops::RangeInclusive<u16> {
    const DEFAULT: std::ops::RangeInclusive<u16> = 1024..=65535;
    let Some((lo, hi)) = spec.and_then(|s| s.trim().split_once('-')) else {
        return DEFAULT;
    };
    match (lo.trim().parse::<u16>(), hi.trim().parse::<u16>()) {
        (Ok(lo), Ok(hi)) if lo <= hi => lo..=hi,
        _ => DEFAULT,
    }
}

async fn reconcile(
    app: &Router,
    db: &StorePool,
    bind_ip: IpAddr,
    running: &mut HashMap<u16, Running>,
) {
    let rows = match store::connector_documents(db, None).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("nexus docker connectors: cannot read repositories: {e}");
            return;
        }
    };
    let want = wanted(&rows);
    running.retain(|port, r| {
        let keep = want.get(port) == Some(&r.repo);
        if !keep {
            r.stop.cancel();
            tracing::info!(port, repo = %r.repo, "nexus docker connector stopped");
        }
        keep
    });
    let range = port_range(std::env::var("NEXUS_CONNECTOR_PORTS").ok().as_deref());
    for (port, repo) in want {
        if running.contains_key(&port) {
            continue;
        }
        if !range.contains(&port) {
            tracing::warn!(
                port,
                %repo,
                "nexus docker connector port outside NEXUS_CONNECTOR_PORTS; not bound"
            );
            continue;
        }
        let addr = SocketAddr::new(bind_ip, port);
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(%addr, %repo, "nexus docker connector cannot bind: {e}");
                continue;
            }
        };
        let stop = CancellationToken::new();
        let service = connector_router(app.clone(), repo.clone())
            .into_make_service_with_connect_info::<SocketAddr>();
        let until = stop.clone();
        tokio::spawn(async move {
            let served = crate::api::serve::serve(listener, service, None, async move {
                until.cancelled().await
            })
            .await;
            if let Err(e) = served {
                tracing::warn!(%addr, "nexus docker connector ended: {e}");
            }
        });
        tracing::info!(%addr, %repo, "nexus docker connector listening");
        running.insert(port, Running { repo, stop });
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_ports_are_bounded() {
        assert!(!port_range(None).contains(&80));
        assert!(port_range(None).contains(&18080));
        let r = port_range(Some("20000-20100"));
        assert!(r.contains(&20000) && r.contains(&20100) && !r.contains(&18080));
        assert_eq!(port_range(Some("bogus")), 1024..=65535);
        assert_eq!(port_range(Some("9-1")), 1024..=65535);
    }
    use serde_json::json;

    #[test]
    fn inward_prefixes_the_mount_source_with_the_connector_repo() {
        // Bare `from=` (what skopeo and buildah send on a connector) must reach
        // the native resolver as `<repo>/<image>`.
        assert_eq!(
            inward(
                "dh",
                "/v2/ep/img/blobs/uploads/?mount=sha256:abc&from=ep/img"
            )
            .as_deref(),
            Some("/repository/dh/v2/ep/img/blobs/uploads/?mount=sha256:abc&from=dh/ep/img")
        );
        // An already-qualified `from` is left alone, so the native form still works.
        assert_eq!(
            inward(
                "dh",
                "/v2/ep/img/blobs/uploads/?mount=sha256:abc&from=dh/ep/img"
            )
            .as_deref(),
            Some("/repository/dh/v2/ep/img/blobs/uploads/?mount=sha256:abc&from=dh/ep/img")
        );
        // Requests without a mount are untouched.
        assert_eq!(
            inward("dh", "/v2/ep/img/blobs/uploads/").as_deref(),
            Some("/repository/dh/v2/ep/img/blobs/uploads/")
        );
        // A `from` in another position keeps its place in the query.
        assert_eq!(
            inward(
                "dh",
                "/v2/ep/img/blobs/uploads/?from=ep/img&mount=sha256:abc"
            )
            .as_deref(),
            Some("/repository/dh/v2/ep/img/blobs/uploads/?from=dh/ep/img&mount=sha256:abc")
        );
    }

    /// A paginated `tags/list` Link names the image without the repository key,
    /// because on a connector the client's namespace is the repository.
    #[test]
    fn outward_strips_the_repo_key_from_a_tags_list_link() {
        assert_eq!(
            outward("dh", "</v2/dh/ep/img/tags/list?n=2&last=v1>; rel=\"next\""),
            "</v2/ep/img/tags/list?n=2&last=v1>; rel=\"next\""
        );
        assert_eq!(
            outward("dh", "</v2/ep/img/tags/list?n=2&last=v1>; rel=\"next\""),
            "</v2/ep/img/tags/list?n=2&last=v1>; rel=\"next\""
        );
        assert_eq!(
            outward(
                "dh",
                "<http://h:1/v2/dh/ep/img/tags/list?n=2&last=v1>; rel=\"next\""
            ),
            "<http://h:1/v2/ep/img/tags/list?n=2&last=v1>; rel=\"next\""
        );
    }

    #[test]
    fn connector_paths_move_under_the_repository() {
        assert_eq!(inward("dh", "/v2/").as_deref(), Some("/repository/dh/v2/"));
        assert_eq!(inward("dh", "/v2").as_deref(), Some("/repository/dh/v2/"));
        assert_eq!(
            inward("dh", "/v2/ep/img/manifests/v1").as_deref(),
            Some("/repository/dh/v2/ep/img/manifests/v1")
        );
        assert_eq!(
            inward("dh", "/v2/_catalog?n=10").as_deref(),
            Some("/repository/dh/v2/_catalog?n=10")
        );
        assert_eq!(
            inward("dh", "/v2?x=1").as_deref(),
            Some("/repository/dh/v2/?x=1")
        );
        assert_eq!(inward("dh", "/v2x"), None);
        assert_eq!(inward("dh", "/service/rest/v1/status"), None);
        assert_eq!(inward("dh", "/"), None);
    }

    #[test]
    fn locations_lose_the_repository_prefix() {
        assert_eq!(
            outward("dh", "/repository/dh/v2/ep/img/blobs/uploads/u1"),
            "/v2/ep/img/blobs/uploads/u1"
        );
        assert_eq!(
            outward("dh", "http://h:1/repository/dh/v2/x/blobs/sha256:a"),
            "http://h:1/v2/x/blobs/sha256:a"
        );
        assert_eq!(outward("dh", "https://s3/blob"), "https://s3/blob");
    }

    #[test]
    fn ports_come_from_the_docker_block() {
        let rows = vec![
            (
                "a".into(),
                "docker".into(),
                json!({"docker":{"httpPort":18182}}),
            ),
            (
                "b".into(),
                "docker".into(),
                json!({"docker":{"httpPort":null}}),
            ),
            ("c".into(), "docker".into(), json!({})),
            (
                "d".into(),
                "docker".into(),
                json!({"docker":{"httpPort":18182}}),
            ),
            (
                "e".into(),
                "oci".into(),
                json!({"docker":{"httpPort":70000}}),
            ),
        ];
        let w = wanted(&rows);
        assert_eq!(w.len(), 1);
        assert_eq!(w[&18182], "a");
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn a_connector_answers_v2_through_the_app() {
        use axum::routing::any;
        let app = Router::new().route(
            "/repository/dh/v2/{*rest}",
            any(|uri: Uri| async move {
                let mut r = (StatusCode::ACCEPTED, uri.path().to_string()).into_response();
                r.headers_mut().insert(
                    header::LOCATION,
                    HeaderValue::from_static("/repository/dh/v2/i/blobs/uploads/u"),
                );
                r
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let until = stop.clone();
        let service =
            connector_router(app, "dh".into()).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move {
            crate::api::serve::serve(
                listener,
                service,
                None,
                async move { until.cancelled().await },
            )
            .await
        });
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        stream
            .write_all(b"POST /v2/i/blobs/uploads/ HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut buf = String::new();
        stream.read_to_string(&mut buf).await.unwrap();
        stop.cancel();
        assert!(buf.starts_with("HTTP/1.1 202"), "{buf}");
        assert!(
            buf.to_lowercase()
                .contains("location: /v2/i/blobs/uploads/u"),
            "{buf}"
        );
        assert!(buf.ends_with("/repository/dh/v2/i/blobs/uploads/"), "{buf}");
    }
}
