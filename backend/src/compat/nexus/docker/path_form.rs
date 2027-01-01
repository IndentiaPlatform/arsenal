//! The `pathEnabled` root form of a docker repository (PLAN-nexus N6.1,
//! REQ-NEXUS-FMT-A-028): `/v2/<repository>/<image>/...` at the server root.
//!
//! `/v2` belongs to the native OCI registry, whose first path segment is the
//! repository key. A request whose first segment names a repository the
//! Nexus layer configured as docker/oci is taken over here (`main.rs` layers
//! [`intercept`] around the application, a compat hook):
//!
//! - `docker.pathEnabled` true: the request is served as
//!   `/repository/<repository>/v2/<image>/...` by the whole application, as
//!   the connectors do, with the token realm `/v2/<repository>/token`
//!   ([`token_root`]) and `Location`/`Link` headers moved back under
//!   `/v2/<repository>/`;
//! - otherwise: `404`.
//!
//! Every other `/v2` request (repositories without a Nexus row, `/v2/`,
//! `/v2/token`, `/v2/_catalog`) goes on to the native registry unchanged.

use std::sync::OnceLock;

use arsenal_store::StorePool;
use axum::{
    extract::Request,
    http::{header, HeaderValue, StatusCode, Uri},
    middleware::Next,
    response::{IntoResponse, Response},
    Router,
};
use serde_json::Value;
use tower::ServiceExt;

use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::CONTENT_PREFIX;
use crate::models::repository::DELETING_PREFIX;

/// Marks a request that came in through the root form of `.0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathForm(pub String);

static APP: OnceLock<(Router, StorePool)> = OnceLock::new();

/// Called once at boot with the application router (see
/// [`super::connectors::start`]); before it, [`intercept`] passes everything.
pub fn install(app: Router, db: StorePool) {
    let _ = APP.set((app, db));
}

/// The registry root the token realm of a request hangs off:
/// `<base>/v2/<repository>` for the root form, `<base>/v2` otherwise.
pub fn token_root<B>(base: &str, request: &axum::http::Request<B>) -> String {
    let base = base.trim_end_matches('/');
    match request.extensions().get::<PathForm>() {
        Some(PathForm(repo)) => format!("{base}/v2/{repo}"),
        None => format!("{base}/v2"),
    }
}

/// `(repository, rest)` of a root-form path `/v2/<repository>/<rest>`, when
/// `rest` is not empty. Percent-encoding is kept in `rest`.
pub fn split(path_and_query: &str) -> Option<(String, &str)> {
    let rest = path_and_query.strip_prefix("/v2/")?;
    let (seg, rest) = rest.split_once('/')?;
    if seg.is_empty() || rest.is_empty() || rest.starts_with('?') {
        return None;
    }
    let repo = urlencoding::decode(seg).ok()?.into_owned();
    Some((repo, rest))
}

/// The main-port path of a root-form request.
pub fn inward(repo: &str, rest: &str) -> String {
    format!("{CONTENT_PREFIX}/{}/v2/{rest}", urlencoding::encode(repo))
}

/// A `Location` or `Link` value as the root-form client must see it.
pub fn outward(repo: &str, value: &str) -> String {
    let enc = urlencoding::encode(repo);
    let nexus = format!("{CONTENT_PREFIX}/{enc}/v2/");
    let root = format!("/v2/{enc}/");
    if value.contains(&nexus) {
        return value.replacen(&nexus, &root, 1);
    }
    for (from, to) in [("/v2/", root.as_str()), ("</v2/", &format!("<{root}"))] {
        if let Some(rest) = value.strip_prefix(from) {
            return format!("{to}{rest}");
        }
    }
    value.to_string()
}

/// The `docker.pathEnabled` of the Nexus docker/oci repository `key`;
/// `None` when the Nexus layer does not know it.
async fn path_enabled(db: &StorePool, key: &str) -> arsenal_store::Result<Option<bool>> {
    let row: Option<(uuid::Uuid, Value)> = arsenal_store::query_as(
        "SELECT r.id, c.document FROM nexus_repo_config c \
         JOIN repositories r ON r.id = c.repository_id \
         WHERE r.key = $1 AND c.nexus_format IN ('docker', 'oci') \
           AND NOT starts_with(r.key, $2)",
    )
    .bind(key)
    .bind(DELETING_PREFIX)
    .fetch_optional(db)
    .await?;
    let Some((id, doc)) = row else {
        return Ok(None);
    };
    if crate::compat::repos::docker_routing::load(db, id)
        .await?
        .use_path
    {
        // Opt-in native alongside the old port. Keep the Nexus document
        // intact for its clients, and use Arsenal's own OCI token and paths.
        return Ok(None);
    }
    Ok(Some(
        doc.pointer("/docker/pathEnabled").and_then(Value::as_bool) == Some(true),
    ))
}

/// The middleware: see the module documentation.
pub async fn intercept(request: Request, next: Next) -> Response {
    let Some((app, db)) = APP.get() else {
        return next.run(request).await;
    };
    let pq = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_default();
    let Some((repo, rest)) = split(&pq) else {
        return next.run(request).await;
    };
    match path_enabled(db, &repo).await {
        Err(e) => {
            tracing::warn!(error=%e, "Docker routing lookup failed");
            NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response()
        }
        Ok(None) => next.run(request).await,
        Ok(Some(false)) => NexusError::html(StatusCode::NOT_FOUND).into_response(),
        Ok(Some(true)) => forward(app.clone(), &repo, &inward(&repo, rest), request).await,
    }
}

async fn forward(app: Router, repo: &str, target: &str, mut request: Request) -> Response {
    let Ok(uri) = target.parse::<Uri>() else {
        return NexusError::html(StatusCode::BAD_REQUEST).into_response();
    };
    *request.uri_mut() = uri;
    request.extensions_mut().insert(PathForm(repo.to_string()));
    let mut resp = match app.oneshot(request).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    for name in [header::LOCATION, header::LINK] {
        if let Some(v) = resp.headers().get(&name).and_then(|v| v.to_str().ok()) {
            if let Ok(v) = HeaderValue::from_str(&outward(repo, v)) {
                resp.headers_mut().insert(name, v);
            }
        }
    }
    resp
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_form_paths_name_the_repository() {
        assert_eq!(
            split("/v2/dh/img/tags/list"),
            Some(("dh".into(), "img/tags/list"))
        );
        assert_eq!(split("/v2/dh/token"), Some(("dh".into(), "token")));
        assert_eq!(split("/v2/"), None);
        assert_eq!(split("/v2/_catalog"), None);
        assert_eq!(split("/v2/dh/"), None);
        assert_eq!(split("/repository/dh/v2/x"), None);
        assert_eq!(
            inward("dh", "img/tags/list"),
            "/repository/dh/v2/img/tags/list"
        );
    }

    #[test]
    fn answers_move_back_under_the_repository() {
        assert_eq!(
            outward("dh", "/v2/img/blobs/uploads/u"),
            "/v2/dh/img/blobs/uploads/u"
        );
        assert_eq!(
            outward("dh", "http://h/repository/dh/v2/img/manifests/1"),
            "http://h/v2/dh/img/manifests/1"
        );
        assert_eq!(
            outward("dh", "</v2/_catalog?n=1&cursor=x>; rel=\"next\""),
            "</v2/dh/_catalog?n=1&cursor=x>; rel=\"next\""
        );
        assert_eq!(outward("dh", "https://s3/x"), "https://s3/x");
    }

    #[test]
    fn the_token_realm_follows_the_form() {
        let plain = axum::http::Request::new(());
        assert_eq!(token_root("http://h/", &plain), "http://h/v2");
        let mut rooted = axum::http::Request::new(());
        rooted.extensions_mut().insert(PathForm("dh".into()));
        assert_eq!(token_root("http://h", &rooted), "http://h/v2/dh");
    }
}
