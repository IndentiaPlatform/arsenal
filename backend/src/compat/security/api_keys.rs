//! `/artifactory/api/security/apiKey` (REQ-SECURITY-042).
//!
//! Artifactory API keys are deprecated and the fork never issues them: access
//! tokens are the only long-lived credential. Creating, regenerating or
//! revoking a key is refused with `400`, and reading the caller's key answers
//! the "no key" document `{}`, so no key is ever exposed.

use axum::{response::IntoResponse, Json};
use serde_json::{json, Value};

use super::super::auth::CompatUser;
use super::super::error::ArtifactoryError;

/// Why every API-key mutation is refused.
pub const API_KEYS_DISABLED: &str =
    "API keys are not supported: create an access token (/access/api/v1/tokens) instead";

/// `GET api/security/apiKey`: the caller has no key.
pub async fn get_key(CompatUser(_): CompatUser) -> Json<Value> {
    Json(json!({}))
}

/// `POST`/`PUT`/`DELETE api/security/apiKey`: refused, nothing is issued.
pub async fn refuse(CompatUser(_): CompatUser) -> impl IntoResponse {
    ArtifactoryError::bad_request(API_KEYS_DISABLED)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn no_key_is_ever_issued_or_exposed() {
        let user = || CompatUser(AuthExtension::default());
        let Json(body) = get_key(user()).await;
        assert_eq!(body, json!({}));
        let resp = refuse(user()).await.into_response();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }
}
