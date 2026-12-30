//! Canned answers for absent services and self-authenticating edge endpoints.
//!
//! Every builder is pure (no state, no I/O) so the shapes the original
//! answers with can be pinned by unit tests. `/artifactory` and `/access`
//! errors keep using [`crate::compat::error::error_for_path`]; these cover
//! what sits in front of or beside those services: the router's plain 404,
//! nginx's 502 for a service that is not deployed, the Wingman/ML `detail`
//! shape, the JFBus auth errors and the disabled MCP endpoint.

use axum::body::Body;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

const TEXT_PLAIN: &str = "text/plain; charset=utf-8";

/// Body of nginx's 502 page for an upstream that is not running.
const NGINX_502_BODY: &str = "<html>\r\n<head><title>502 Bad Gateway</title></head>\r\n<body>\r\n<center><h1>502 Bad Gateway</h1></center>\r\n<hr><center>nginx</center>\r\n</body>\r\n</html>\r\n";

/// Message of the disabled MCP endpoint.
pub const MCP_NOT_ENABLED: &str = "MCP server is not enabled by the platform administrator.";

/// Message and hint of a JFBus scope refusal (`AUTH_002`).
pub const BUS_SCOPE_MESSAGE: &str = "Token lacks required scope for this operation";
pub const BUS_SCOPE_HINT: &str = "Token lacks required scope for this endpoint";

fn with_type(status: StatusCode, content_type: &'static str, body: impl Into<Body>) -> Response {
    let mut resp = (status, body.into()).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    resp
}

fn json_answer(status: StatusCode, body: &Value) -> Response {
    with_type(status, "application/json", body.to_string())
}

/// The platform router's answer for a path no service owns:
/// `404`, `text/plain; charset=utf-8`, body `404 page not found`.
pub fn router_404() -> Response {
    with_type(StatusCode::NOT_FOUND, TEXT_PLAIN, "404 page not found")
}

/// A status with an empty body and no content type.
pub fn empty(status: StatusCode) -> Response {
    (status, Body::empty()).into_response()
}

/// nginx's `502 Bad Gateway` page (`text/html`) for a service that is routed
/// but not deployed (e.g. Pipelines).
pub fn nginx_502() -> Response {
    with_type(StatusCode::BAD_GATEWAY, "text/html", NGINX_502_BODY)
}

/// The JSON body `{"detail": msg}` (Wingman / ML service error shape).
pub fn detail_body(msg: &str) -> Value {
    json!({ "detail": msg })
}

/// `status` with `{"detail": msg}`.
pub fn detail(status: StatusCode, msg: &str) -> Response {
    json_answer(status, &detail_body(msg))
}

/// The JFBus error body `{error, errorCode, message}`.
pub fn bus_error_body(error: &str, code: &str, msg: &str) -> Value {
    json!({ "error": error, "errorCode": code, "message": msg })
}

/// `status` with a JFBus error body.
pub fn bus_error(status: StatusCode, error: &str, code: &str, msg: &str) -> Response {
    json_answer(status, &bus_error_body(error, code, msg))
}

/// `401` AUTH_001: no token presented.
pub fn bus_no_token() -> Response {
    bus_error(
        StatusCode::UNAUTHORIZED,
        "Authentication failed",
        "AUTH_001",
        "No authentication token provided",
    )
}

/// `401` AUTH_005: the token was presented but not accepted.
pub fn bus_token_failed() -> Response {
    bus_error(
        StatusCode::UNAUTHORIZED,
        "Authentication failed",
        "AUTH_005",
        "Token verification failed",
    )
}

/// Body of the JFBus `403` AUTH_002 scope refusal. `uri` is the request path
/// including the `/jfbus` prefix; `scopes` the token's `scp` claim split on
/// whitespace.
pub fn bus_scope_body(tenant: &str, uri: &str, scopes: &[String]) -> Value {
    json!({
        "error": "Access Denied",
        "errorCode": "AUTH_002",
        "message": BUS_SCOPE_MESSAGE,
        "tenant": tenant,
        "uri": uri,
        "tokenScopes": scopes,
        "hint": BUS_SCOPE_HINT,
    })
}

/// `403` AUTH_002 scope refusal.
pub fn bus_scope_denied(tenant: &str, uri: &str, scopes: &[String]) -> Response {
    json_answer(StatusCode::FORBIDDEN, &bus_scope_body(tenant, uri, scopes))
}

/// Splits a JWT `scp` claim into scopes (empty parts dropped).
pub fn split_scopes(scp: &str) -> Vec<String> {
    scp.split_whitespace().map(str::to_owned).collect()
}

/// `403`, `text/plain; charset=utf-8`: the MCP endpoint is disabled.
pub fn mcp_not_enabled() -> Response {
    with_type(StatusCode::FORBIDDEN, TEXT_PLAIN, MCP_NOT_ENABLED)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::compat::later) async fn parts(
        resp: Response,
    ) -> (StatusCode, Option<String>, String) {
        let status = resp.status();
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_owned());
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, ct, String::from_utf8(bytes.to_vec()).unwrap())
    }

    async fn json_parts(resp: Response) -> (StatusCode, Value) {
        let (status, ct, body) = parts(resp).await;
        assert_eq!(ct.as_deref(), Some("application/json"));
        (status, serde_json::from_str(&body).unwrap())
    }

    #[tokio::test]
    async fn router_404_is_plain_text() {
        let (status, ct, body) = parts(router_404()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(ct.as_deref(), Some("text/plain; charset=utf-8"));
        assert_eq!(body, "404 page not found");
    }

    #[tokio::test]
    async fn empty_has_no_body_and_no_type() {
        let (status, ct, body) = parts(empty(StatusCode::NO_CONTENT)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(ct, None);
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn nginx_502_is_html() {
        let (status, ct, body) = parts(nginx_502()).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(ct.as_deref(), Some("text/html"));
        assert!(body.contains("502 Bad Gateway"));
        assert!(body.contains("nginx"));
    }

    #[tokio::test]
    async fn detail_shape() {
        let (status, body) = json_parts(detail(StatusCode::NOT_FOUND, "Not found")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, json!({"detail": "Not found"}));
    }

    #[tokio::test]
    async fn bus_auth_errors() {
        let (status, body) = json_parts(bus_no_token()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            body,
            json!({"error":"Authentication failed","errorCode":"AUTH_001","message":"No authentication token provided"})
        );
        let (status, body) = json_parts(bus_token_failed()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            body,
            json!({"error":"Authentication failed","errorCode":"AUTH_005","message":"Token verification failed"})
        );
    }

    #[tokio::test]
    async fn bus_scope_refusal_has_exactly_the_documented_keys() {
        let scopes = split_scopes("applied-permissions/admin");
        let (status, body) =
            json_parts(bus_scope_denied("t-1", "/jfbus/system/info", &scopes)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let mut keys: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "error",
                "errorCode",
                "hint",
                "message",
                "tenant",
                "tokenScopes",
                "uri"
            ]
        );
        assert_eq!(body["error"], "Access Denied");
        assert_eq!(body["errorCode"], "AUTH_002");
        assert_eq!(body["message"], BUS_SCOPE_MESSAGE);
        assert_eq!(body["hint"], BUS_SCOPE_HINT);
        assert_eq!(body["tenant"], "t-1");
        assert_eq!(body["uri"], "/jfbus/system/info");
        assert_eq!(body["tokenScopes"], json!(["applied-permissions/admin"]));
    }

    #[test]
    fn scopes_split_on_whitespace() {
        assert_eq!(
            split_scopes(" applied-permissions/admin  system:metrics:r "),
            vec!["applied-permissions/admin", "system:metrics:r"]
        );
        assert!(split_scopes("").is_empty());
    }

    #[tokio::test]
    async fn mcp_disabled_answer() {
        let (status, ct, body) = parts(mcp_not_enabled()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(ct.as_deref(), Some("text/plain; charset=utf-8"));
        assert_eq!(
            body,
            "MCP server is not enabled by the platform administrator."
        );
    }
}
