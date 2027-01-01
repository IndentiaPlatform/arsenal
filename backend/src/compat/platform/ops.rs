//! Plan task 10.2 (REQ-PLATFORM-015..018, 041): support bundles, the
//! licence read-out, the global replication switches and `system/encrypt`.
//!
//! - `GET /artifactory/api/system/support/bundles` and
//!   `GET /artifactory/api/support/bundles` list the support bundles. The
//!   fork does not collect support bundles (its diagnostics are the
//!   structured logs, metrics and traces), so the list is always empty and
//!   every bundle lookup misses: `GET`/`DELETE .../system/support/bundle/<id>`
//!   and `DELETE .../support/bundles/<name>` answer `404`, the archive
//!   download `GET .../support/bundles/<archive>` answers `400` "Failed to
//!   download bundle", as on the original.
//! - `GET .../system/license`: the fork is open source and has no licence
//!   key, expiry or licensee; `type` says so, the other two are empty.
//! - `GET .../system/replications`: the fork has no global switch that
//!   blocks push or pull replication, so both read `false`.
//! - `POST .../system/encrypt`: the fork already stores every credential
//!   encrypted with its credential key, so there is nothing left to
//!   encrypt; the call answers `DONE` every time (idempotent).
//!
//! Every route is admin only ([`CompatAdmin`]: anonymous `401`, others
//! `403`). Nothing here reads or writes the database.

use axum::{
    extract::Path,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};

use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;

const SYS: &str = "/artifactory/api/system";
const SUPPORT: &str = "/artifactory/api/support";

/// The licence type the fork reports.
pub const LICENSE_TYPE: &str = "Open Source";

/// The routes of plan task 10.2. Stateless, so generic over the state.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(&format!("{SYS}/support/bundles"), get(bundles))
        .route(
            &format!("{SYS}/support/bundle/{{id}}"),
            get(system_bundle).delete(system_bundle),
        )
        .route(&format!("{SUPPORT}/bundles"), get(bundles))
        .route(
            &format!("{SUPPORT}/bundles/{{name}}"),
            get(download_bundle).delete(delete_bundle),
        )
        .route(&format!("{SYS}/license"), get(license))
        .route(&format!("{SYS}/replications"), get(replications))
        .route(&format!("{SYS}/encrypt"), post(encrypt))
}

/// The (always empty) bundle list.
pub fn bundle_list() -> Value {
    json!({ "count": 0, "bundles": [] })
}

/// The licence document.
pub fn license_doc() -> Value {
    json!({ "type": LICENSE_TYPE, "validThrough": "", "licensedTo": "" })
}

/// The global replication switches.
pub fn replications_doc() -> Value {
    json!({ "blockPullReplications": false, "blockPushReplications": false })
}

fn bundle_not_found(id: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("Support bundle '{id}' was not found"))
}

async fn bundles(_a: CompatAdmin) -> Json<Value> {
    Json(bundle_list())
}

/// `GET`/`DELETE .../system/support/bundle/<id>`: no bundle exists.
async fn system_bundle(_a: CompatAdmin, Path(id): Path<String>) -> ArtifactoryError {
    bundle_not_found(&id)
}

/// `GET .../support/bundles/<archive>`: the archive cannot be served.
async fn download_bundle(_a: CompatAdmin, Path(name): Path<String>) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!(
        "Failed to download bundle '{name}': no such support bundle"
    ))
}

/// `DELETE .../support/bundles/<name>`: no bundle exists.
async fn delete_bundle(_a: CompatAdmin, Path(name): Path<String>) -> ArtifactoryError {
    bundle_not_found(&name)
}

async fn license(_a: CompatAdmin) -> Json<Value> {
    Json(license_doc())
}

async fn replications(_a: CompatAdmin) -> Json<Value> {
    Json(replications_doc())
}

async fn encrypt(_a: CompatAdmin) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "DONE",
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

    async fn call(app: Router, method: &str, path: &str) -> (StatusCode, String) {
        let res = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(res.into_body(), 64 * 1024).await.unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    fn json_of(body: &str) -> Value {
        serde_json::from_str(body).unwrap()
    }

    #[tokio::test]
    async fn admin_reads_and_misses() {
        let a = app(Some(user(true)));
        for p in [
            "/artifactory/api/system/support/bundles",
            "/artifactory/api/support/bundles",
        ] {
            let (s, b) = call(a.clone(), "GET", p).await;
            assert_eq!(s, StatusCode::OK, "{p}");
            assert_eq!(json_of(&b), bundle_list());
        }
        for m in ["GET", "DELETE"] {
            let (s, b) = call(
                a.clone(),
                m,
                "/artifactory/api/system/support/bundle/ep-nosuch",
            )
            .await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{m}");
            assert!(json_of(&b)["errors"][0]["message"]
                .as_str()
                .unwrap()
                .contains("ep-nosuch"));
        }
        let (s, b) = call(a.clone(), "GET", "/artifactory/api/support/bundles/x.zip").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(json_of(&b)["errors"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("Failed to download bundle"));
        let (s, _) = call(a.clone(), "DELETE", "/artifactory/api/support/bundles/x").await;
        assert_eq!(s, StatusCode::NOT_FOUND);

        let (s, b) = call(a.clone(), "GET", "/artifactory/api/system/license").await;
        assert_eq!(s, StatusCode::OK);
        let v = json_of(&b);
        assert_eq!(v["type"], LICENSE_TYPE);
        assert!(v.get("validThrough").is_some() && v.get("licensedTo").is_some());

        let (s, b) = call(a.clone(), "GET", "/artifactory/api/system/replications").await;
        assert_eq!(s, StatusCode::OK);
        let v = json_of(&b);
        assert!(v["blockPullReplications"].is_boolean());
        assert!(v["blockPushReplications"].is_boolean());

        for _ in 0..2 {
            let (s, b) = call(a.clone(), "POST", "/artifactory/api/system/encrypt").await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(b, "DONE");
        }
    }

    #[tokio::test]
    async fn anonymous_401_and_non_admin_403() {
        let paths = [
            ("GET", "/artifactory/api/system/support/bundles"),
            ("GET", "/artifactory/api/support/bundles"),
            ("GET", "/artifactory/api/support/bundles/x.zip"),
            ("DELETE", "/artifactory/api/system/support/bundle/x"),
            ("GET", "/artifactory/api/system/license"),
            ("GET", "/artifactory/api/system/replications"),
            ("POST", "/artifactory/api/system/encrypt"),
        ];
        for (m, p) in paths {
            let (s, _) = call(app(None), m, p).await;
            assert_eq!(s, StatusCode::UNAUTHORIZED, "anonymous {m} {p}");
            let (s, _) = call(app(Some(user(false))), m, p).await;
            assert_eq!(s, StatusCode::FORBIDDEN, "non-admin {m} {p}");
        }
    }
}
