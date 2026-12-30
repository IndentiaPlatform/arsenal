//! What `jf agent skills publish|install` asks about evidence
//! (REQ-WORKERS-012).
//!
//! - `publish --signing-key … --key-alias …` uploads the skill, then deploys
//!   a signed DSSE envelope with `POST /evidence/api/v1/subject/<repo/path>`.
//!   Without the Enterprise+ entitlement the original answers `403`
//!   "evidence deployment requires an Enterprise+ license"
//!   (REQ-LIFECYCLE-032, REQ-JF-CLI-022), and the CLI logs "Evidence not
//!   attached: evidence requires an Enterprise+ license" and exits `0`.
//!   Basic credentials get the evidence API's `401` first, like every other
//!   evidence route (REQ-LIFECYCLE-031).
//! - `install` looks the subject's evidence up through One-Model
//!   (`POST /onemodel/api/v1/graphql`, `evidence { searchEvidence(where:
//!   { hasSubjectWith: … }) }`). That route belongs to the merged
//!   `compat/graphql` (tools/access waves, PLAN-rest R.2): it refuses Basic
//!   with "Bearer authentication required" and answers an unsigned skill
//!   with no edges, so the CLI fails with "no evidence found for the given
//!   subject", as on the original. This wave no longer registers its own copy.

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;

use crate::api::SharedState;
use crate::compat::lifecycle::auth::BearerOnly;
use crate::compat::lifecycle::error::EvidenceError;
use crate::compat::lifecycle::evidence::PREFIX;

/// The original's refusal of a user evidence deploy.
pub const DEPLOY_REFUSED: &str = "evidence deployment requires an Enterprise+ license";

pub fn routes() -> Router<SharedState> {
    // Same path as the lifecycle `GET subject/*path`: axum merges the methods.
    Router::new().route(&format!("{PREFIX}/subject/{{*path}}"), post(deploy))
}

async fn deploy(_: BearerOnly, Path(_path): Path<String>) -> Response {
    EvidenceError::new(StatusCode::FORBIDDEN, DEPLOY_REFUSED).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::test_state;
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn call(req: Request<Body>) -> (StatusCode, Value) {
        let resp = routes()
            .with_state(test_state())
            .oneshot(req)
            .await
            .unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)] // test: tiny bounded body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn basic_deploy_is_refused() {
        let (s, b) = call(
            Request::post(format!("{PREFIX}/subject/sk/a/b.zip"))
                .header("authorization", "Basic dTpw")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert!(b["errors"][0]["message"].is_string());
    }

    #[tokio::test]
    async fn this_module_does_not_claim_onemodel() {
        let (s, _) = call(
            Request::post("/onemodel/api/v1/graphql")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn deploy_is_refused_for_a_bearer() {
        let ext = crate::api::middleware::auth::AuthExtension {
            username: "u1".into(),
            ..Default::default()
        };
        let mut req = Request::post(format!("{PREFIX}/subject/sk/a/b.zip"))
            .header("authorization", "Bearer x")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut()
            .insert(crate::compat::auth::CompatPrincipal::User(ext));
        // The credential kind the compat auth middleware records.
        req.extensions_mut()
            .insert(crate::compat::platform::auth::CredentialKind::Bearer);
        let (status, b) = call(req).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(b, json!({"errors": [{"message": DEPLOY_REFUSED}]}));
    }
}
