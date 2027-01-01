//! Plan task 10.3 (REQ-PLATFORM-019..022, 040): user plugins, repository
//! import, outbound proxy definitions and the prune status.
//!
//! - User plugins: the fork runs no user (Groovy) plugins, so the plugin
//!   infrastructure is permanently disabled. Every plugin route answers as
//!   the original does while plugins are off: `400` "Plugin infrastructure
//!   is disabled." for the list, status, download, execute and delete
//!   routes; an upload (`PUT .../plugins/<name>`) with a text script body
//!   `403` with the same text, any other content type `415`. Nothing is
//!   stored or executed.
//! - `POST .../import/repositories` without a `path` answers `400`. The fork
//!   does not import from the server file system, so a request with a path
//!   is refused with `400` as well; no file is ever read.
//! - `GET .../proxies`: the fork has no named, global outbound proxy
//!   definitions (its egress proxy is configured per remote repository), so
//!   the list is `[]`, consistent with `configuration/platform/proxies`
//!   (REQ-PLATFORM-030); `GET .../proxies/<key>` answers `200` `{}` as the
//!   original does for an unknown key.
//! - `GET .../system/storage/prune/status`: the fork has no prune task
//!   (garbage collection is its own scheduled job), so `412`
//!   `{"info":"No Prune task found"}`.
//!
//! Every route is admin only ([`CompatAdmin`]: anonymous `401`, others
//! `403`). Nothing here reads or writes the database.

use axum::{
    body::Bytes,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get, post},
    Json, Router,
};
use serde_json::{json, Value};

use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;

const API: &str = "/artifactory/api";

/// The refusal every plugin route carries.
pub const PLUGINS_DISABLED: &str = "Plugin infrastructure is disabled.";

/// The refusal of an import without a path.
pub const IMPORT_NO_PATH: &str =
    "A repository path is required: set 'path' to the directory to import from";

/// The refusal of an import with a path.
pub const IMPORT_UNSUPPORTED: &str =
    "Importing repositories from a server path is not supported by this server";

/// The routes of plan task 10.3. Stateless, so generic over the state.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let p = |s: &str| format!("{API}/{s}");
    Router::new()
        .route(&p("plugins"), get(plugins_disabled))
        .route(&p("plugins/status"), get(plugins_disabled))
        .route(&p("plugins/download/{name}"), get(plugins_disabled))
        .route(&p("plugins/execute/{name}"), any(plugins_disabled))
        .route(
            &p("plugins/{name}"),
            get(plugins_disabled)
                .delete(plugins_disabled)
                .put(plugin_upload),
        )
        .route(&p("import/repositories"), post(import_repositories))
        .route(&p("proxies"), get(proxies))
        .route(&p("proxies/{key}"), get(proxy))
        .route(&p("system/storage/prune/status"), get(prune_status))
}

fn disabled(status: StatusCode) -> ArtifactoryError {
    ArtifactoryError::new(status, PLUGINS_DISABLED)
}

async fn plugins_disabled(_a: CompatAdmin) -> ArtifactoryError {
    disabled(StatusCode::BAD_REQUEST)
}

/// True when the `Content-Type` names a text body (`text/*`).
pub fn is_text_content(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_ascii_lowercase().starts_with("text/"))
        .unwrap_or(false)
}

/// `PUT .../plugins/<name>`: a script upload is refused (`403`); a body
/// that is not a script (no text content type) is `415`.
async fn plugin_upload(_a: CompatAdmin, headers: HeaderMap) -> Response {
    if is_text_content(&headers) {
        disabled(StatusCode::FORBIDDEN).into_response()
    } else {
        ArtifactoryError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unsupported media type: a plugin is uploaded as text/plain",
        )
        .into_response()
    }
}

/// The refusal of an import body: no `path` → [`IMPORT_NO_PATH`], else
/// [`IMPORT_UNSUPPORTED`]. A body that is not a JSON object has no path.
pub fn import_refusal(body: &[u8]) -> &'static str {
    let path = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("path").and_then(Value::as_str).map(str::to_owned));
    match path {
        Some(p) if !p.trim().is_empty() => IMPORT_UNSUPPORTED,
        _ => IMPORT_NO_PATH,
    }
}

async fn import_repositories(_a: CompatAdmin, body: Bytes) -> ArtifactoryError {
    ArtifactoryError::bad_request(import_refusal(&body))
}

async fn proxies(_a: CompatAdmin) -> Json<Value> {
    Json(json!([]))
}

async fn proxy(_a: CompatAdmin) -> Json<Value> {
    Json(json!({}))
}

async fn prune_status(_a: CompatAdmin) -> Response {
    (
        StatusCode::PRECONDITION_FAILED,
        Json(json!({ "info": "No Prune task found" })),
    )
        .into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use crate::compat::auth::CompatPrincipal;
    use crate::models::access_scope::AccessScope;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    fn app(auth: Option<AuthExtension>) -> Router {
        let r: Router = routes();
        r.layer(axum::middleware::from_fn(
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                let auth = auth.clone();
                async move {
                    if let Some(a) = auth {
                        req.extensions_mut().insert(CompatPrincipal::User(a));
                    }
                    next.run(req).await
                }
            },
        ))
    }

    fn user(is_admin: bool) -> AuthExtension {
        AuthExtension {
            username: "u1".into(),
            is_admin,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        }
    }

    async fn call(
        app: Router,
        method: &str,
        path: &str,
        ctype: Option<&str>,
        body: &str,
    ) -> (StatusCode, String) {
        let mut b = Request::builder().method(method).uri(path);
        if let Some(c) = ctype {
            b = b.header(header::CONTENT_TYPE, c);
        }
        let res = app
            .oneshot(b.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap();
        let status = res.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(res.into_body(), 64 * 1024).await.unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    fn message(body: &str) -> String {
        let v: Value = serde_json::from_str(body).unwrap();
        v["errors"][0]["message"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn plugin_routes_are_disabled() {
        let a = app(Some(user(true)));
        let cases = [
            ("GET", "/artifactory/api/plugins"),
            ("GET", "/artifactory/api/plugins/executions"),
            ("GET", "/artifactory/api/plugins/status"),
            ("GET", "/artifactory/api/plugins/download/x"),
            ("GET", "/artifactory/api/plugins/execute/x"),
            ("POST", "/artifactory/api/plugins/execute/x"),
            ("PUT", "/artifactory/api/plugins/execute/x"),
            ("DELETE", "/artifactory/api/plugins/execute/x"),
            ("DELETE", "/artifactory/api/plugins/x"),
        ];
        for (m, p) in cases {
            let (s, b) = call(a.clone(), m, p, None, "").await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{m} {p}");
            assert_eq!(message(&b), PLUGINS_DISABLED, "{m} {p}");
        }
        let (s, b) = call(
            a.clone(),
            "PUT",
            "/artifactory/api/plugins/x",
            Some("text/plain"),
            "println 1",
        )
        .await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        assert!(b.contains(PLUGINS_DISABLED));
        for ct in [Some("application/json"), None] {
            let (s, _) = call(a.clone(), "PUT", "/artifactory/api/plugins/x", ct, "{}").await;
            assert_eq!(s, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{ct:?}");
        }
    }

    #[test]
    fn import_refusal_needs_a_path() {
        assert_eq!(import_refusal(b"{}"), IMPORT_NO_PATH);
        assert_eq!(import_refusal(b""), IMPORT_NO_PATH);
        assert_eq!(import_refusal(b"not json"), IMPORT_NO_PATH);
        assert_eq!(import_refusal(br#"{"path":"  "}"#), IMPORT_NO_PATH);
        assert_eq!(import_refusal(br#"{"path":7}"#), IMPORT_NO_PATH);
        assert_eq!(import_refusal(br#"{"path":"/tmp/x"}"#), IMPORT_UNSUPPORTED);
        assert!(IMPORT_NO_PATH.contains("path"));
    }

    #[tokio::test]
    async fn import_proxies_and_prune() {
        let a = app(Some(user(true)));
        let (s, b) = call(
            a.clone(),
            "POST",
            "/artifactory/api/import/repositories",
            Some("application/json"),
            "{}",
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(message(&b).contains("path"));

        let (s, b) = call(a.clone(), "GET", "/artifactory/api/proxies", None, "").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(b, "[]");
        let (s, b) = call(a.clone(), "GET", "/artifactory/api/proxies/x", None, "").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(b, "{}");

        let (s, b) = call(
            a,
            "GET",
            "/artifactory/api/system/storage/prune/status",
            None,
            "",
        )
        .await;
        assert_eq!(s, StatusCode::PRECONDITION_FAILED);
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["info"], "No Prune task found");
    }

    #[tokio::test]
    async fn anonymous_401_and_non_admin_403() {
        let paths = [
            ("GET", "/artifactory/api/plugins"),
            ("GET", "/artifactory/api/plugins/status"),
            ("POST", "/artifactory/api/plugins/execute/x"),
            ("PUT", "/artifactory/api/plugins/x"),
            ("POST", "/artifactory/api/import/repositories"),
            ("GET", "/artifactory/api/proxies"),
            ("GET", "/artifactory/api/system/storage/prune/status"),
        ];
        for (m, p) in paths {
            let (s, _) = call(app(None), m, p, Some("text/plain"), "").await;
            assert_eq!(s, StatusCode::UNAUTHORIZED, "anonymous {m} {p}");
            let (s, _) = call(app(Some(user(false))), m, p, Some("text/plain"), "").await;
            assert_eq!(s, StatusCode::FORBIDDEN, "non-admin {m} {p}");
        }
    }
}
