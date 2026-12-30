//! Access's Workers event catalogue (REQ-WORKERS-009, REQ-WORKERS-010).
//!
//! `GET /access/api/v1/workers/events` is a discovery route for the worker
//! service's own identity, not for users:
//! - Basic credentials: `401` UNAUTHORIZED "Unsupported authentication
//!   method Basic", whoever the user is;
//! - a platform token without the worker scope (any user or admin token):
//!   `403` FORBIDDEN "Forbidden";
//! - a token whose `scp` claim carries [`WORKER_SCOPE`]: `200` with the
//!   token events ([`CATALOGUE`]). The platform never mints such a token
//!   for a user, so on a stock install every caller is refused, as on the
//!   original.
//!
//! Anonymous callers never get here: the compat auth layer answers them.

use axum::extract::Extension;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;

use crate::api::middleware::auth::AuthExtension;
use crate::compat::error::AccessError;
use crate::compat::later::jfbus::{bearer, token_scopes};

/// The Access event catalogue, a JSON array.
pub const CATALOGUE: &str = include_str!("access_catalogue.json");

/// The catalogue route.
pub const PATH: &str = "/access/api/v1/workers/events";

/// The scope of the worker service's identity.
pub const WORKER_SCOPE: &str = "internal:worker:x";

/// What the route answers for a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// `401`: the request did not authenticate with a bearer token; the
    /// message names the scheme it used.
    Unsupported(String),
    /// `403`: a platform token without the worker scope.
    Forbidden,
    /// `200`: the worker identity.
    Catalogue,
}

/// The authentication scheme of an `Authorization` header.
fn scheme(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let scheme = value.split_whitespace().next()?;
    let mut chars = scheme.chars();
    let first = chars.next()?.to_ascii_uppercase();
    Some(first.to_string() + &chars.as_str().to_ascii_lowercase())
}

/// The decision for a request the compat auth layer let through as `ext`.
pub fn decide(headers: &HeaderMap, ext: Option<&AuthExtension>) -> Decision {
    match (bearer(headers), ext) {
        (Some(token), Some(ext)) => {
            if token_scopes(token, ext).iter().any(|s| s == WORKER_SCOPE) {
                Decision::Catalogue
            } else {
                Decision::Forbidden
            }
        }
        _ => Decision::Unsupported(scheme(headers).unwrap_or_else(|| "None".to_string())),
    }
}

/// The answer for `method` once the caller is decided.
pub fn answer(method: &Method, decision: Decision) -> Response {
    match decision {
        Decision::Unsupported(scheme) => AccessError::new(
            StatusCode::UNAUTHORIZED,
            format!("Unsupported authentication method {scheme}"),
        )
        .into_response(),
        Decision::Forbidden => AccessError::new(StatusCode::FORBIDDEN, "Forbidden").into_response(),
        Decision::Catalogue if method == Method::GET || method == Method::HEAD => {
            ([(header::CONTENT_TYPE, "application/json")], CATALOGUE).into_response()
        }
        Decision::Catalogue => {
            AccessError::new(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response()
        }
    }
}

async fn handler(
    method: Method,
    headers: HeaderMap,
    ext: Option<Extension<AuthExtension>>,
) -> Response {
    answer(&method, decide(&headers, ext.as_ref().map(|e| &e.0)))
}

/// Routes behind the compat auth layer.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route(PATH, any(handler))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{HeaderValue, Request};
    use base64::Engine as _;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    fn ext(is_admin: bool) -> AuthExtension {
        AuthExtension {
            username: "u1".into(),
            is_admin,
            ..Default::default()
        }
    }

    fn headers(auth: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_str(auth).unwrap());
        h
    }

    fn jwt_with(payload: &Value) -> String {
        let b = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!(
            "{}.{}.sig",
            b.encode(br#"{"alg":"HS256"}"#),
            b.encode(payload.to_string())
        )
    }

    async fn json_of(resp: Response) -> (StatusCode, Value) {
        let status = resp.status();
        #[allow(clippy::disallowed_methods)] // test: tiny bounded body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[test]
    fn basic_is_refused_even_for_an_admin() {
        let h = headers("Basic YWRtaW46eA==");
        assert_eq!(
            decide(&h, Some(&ext(true))),
            Decision::Unsupported("Basic".into())
        );
        assert_eq!(
            decide(&HeaderMap::new(), None),
            Decision::Unsupported("None".into())
        );
    }

    #[test]
    fn user_and_admin_tokens_are_forbidden() {
        let plain = headers("Bearer opaque-token");
        assert_eq!(decide(&plain, Some(&ext(true))), Decision::Forbidden);
        let user = jwt_with(&json!({"scp": "applied-permissions/user"}));
        let h = headers(&format!("Bearer {user}"));
        assert_eq!(decide(&h, Some(&ext(false))), Decision::Forbidden);
    }

    #[test]
    fn worker_scope_reads_the_catalogue() {
        let t = jwt_with(&json!({"scp": "applied-permissions/user internal:worker:x"}));
        let h = headers(&format!("Bearer {t}"));
        assert_eq!(decide(&h, Some(&ext(false))), Decision::Catalogue);
    }

    #[tokio::test]
    async fn answers_use_the_access_envelope() {
        let (s, v) = json_of(answer(&Method::GET, Decision::Unsupported("Basic".into()))).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(v["errors"][0]["code"], "UNAUTHORIZED");
        assert_eq!(
            v["errors"][0]["message"],
            "Unsupported authentication method Basic"
        );
        let (s, v) = json_of(answer(&Method::GET, Decision::Forbidden)).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        assert_eq!(v["errors"][0]["code"], "FORBIDDEN");
        assert_eq!(v["errors"][0]["message"], "Forbidden");
        let (s, _) = json_of(answer(&Method::POST, Decision::Catalogue)).await;
        assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn catalogue_lists_the_token_events() {
        let (s, v) = json_of(answer(&Method::GET, Decision::Catalogue)).await;
        assert_eq!(s, StatusCode::OK);
        let names: Vec<&str> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["action"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["BEFORE_CREATE_TOKEN", "BEFORE_REVOKE_TOKEN"]);
        for e in v.as_array().unwrap() {
            assert_eq!(e["action"]["application"], "access");
            assert_eq!(e["filterType"], "NO_FILTERS");
            let p: Value = serde_json::from_str(e["samplePayload"].as_str().unwrap()).unwrap();
            assert!(p.is_object());
            assert!(e["sampleCode"]
                .as_str()
                .unwrap()
                .starts_with("export default async (context: PlatformContext"));
        }
    }

    #[tokio::test]
    async fn route_reads_the_credential_from_the_request() {
        let app: Router = routes();
        let resp = app
            .oneshot(
                Request::builder()
                    .uri(PATH)
                    .header(header::AUTHORIZATION, "Basic YWRtaW46eA==")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
}
