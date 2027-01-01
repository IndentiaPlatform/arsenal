//! Access AWS identity exchange (REQ-INTEGRATIONS-017):
//! `POST /access/api/v1/aws/token`.
//!
//! The original forwards the caller's SigV4-signed STS `GetCallerIdentity`
//! request to AWS and mints an Access token for a matching AWS identity
//! mapping. This fork has neither AWS identity mappings nor Access-token
//! minting for federated identities (as for the OIDC exchange, minting is
//! not part of this wave), so no request can succeed: every call answers the
//! original's refusal of an unsigned or STS-refused request. Nothing is sent
//! to AWS. The route is reachable without credentials (the SigV4
//! `Authorization` header is not an Artifactory credential).

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;

/// The AWS token endpoint (reachable without credentials).
pub const AWS_TOKEN_ENDPOINT: &str = "/access/api/v1/aws/token";

/// Whether `method path` is the credential-less AWS token exchange.
pub fn is_aws_token_endpoint(method: &axum::http::Method, path: &str) -> bool {
    method == axum::http::Method::POST && path.trim_end_matches('/') == AWS_TOKEN_ENDPOINT
}

/// The AWS route, mounted by [`super::routes`].
pub fn routes() -> Router<SharedState> {
    Router::new().route(AWS_TOKEN_ENDPOINT, post(aws_token))
}

/// The original's answer to a request STS did not accept.
fn refusal_body() -> Value {
    json!({ "errors": [{
        "code": "UNAUTHORIZED",
        "message": "HTTP 401 Unauthorized",
        "detail": "Aws request has failed",
    }] })
}

async fn aws_token() -> Response {
    (StatusCode::UNAUTHORIZED, Json(refusal_body())).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Method;

    #[test]
    fn endpoint_match() {
        assert!(is_aws_token_endpoint(&Method::POST, AWS_TOKEN_ENDPOINT));
        assert!(is_aws_token_endpoint(
            &Method::POST,
            "/access/api/v1/aws/token/"
        ));
        assert!(!is_aws_token_endpoint(&Method::GET, AWS_TOKEN_ENDPOINT));
        assert!(!is_aws_token_endpoint(
            &Method::POST,
            "/access/api/v1/aws/tokens"
        ));
    }

    #[tokio::test]
    async fn refuses_with_the_original_envelope() {
        assert_eq!(aws_token().await.status(), StatusCode::UNAUTHORIZED);
        let v = refusal_body();
        assert_eq!(v["errors"].as_array().unwrap().len(), 1);
        assert_eq!(v["errors"][0]["code"], "UNAUTHORIZED");
        assert_eq!(v["errors"][0]["message"], "HTTP 401 Unauthorized");
        assert_eq!(v["errors"][0]["detail"], "Aws request has failed");
    }
}
