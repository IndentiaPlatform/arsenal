//! Error envelopes of the lifecycle URL spaces.
//!
//! - `/lifecycle/..` and `/artifactory/..` reuse [`ArtifactoryError`].
//! - `/access/..` reuses the Access envelope through [`error_for_path`].
//! - `/evidence/..` and `/event/..` answer [`EvidenceError`]:
//!   `{"errors":[{"message":".."}]}`.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use crate::compat::error::error_for_path;
pub use crate::compat::error::ArtifactoryError;
use crate::error::AppError;

/// A failed `/evidence/api` or `/event/api` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceError {
    pub status: StatusCode,
    pub message: String,
}

impl EvidenceError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn body(&self) -> Value {
        json!({ "errors": [{ "message": self.message }] })
    }
}

impl From<AppError> for EvidenceError {
    fn from(err: AppError) -> Self {
        let (status, _) = err.status_and_code();
        tracing::warn!(error = %err, "Compat evidence request error");
        Self::new(status, err.user_message())
    }
}

impl IntoResponse for EvidenceError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}

/// Whether `path` belongs to a URL space answering [`EvidenceError`].
pub fn is_evidence_space(path: &str) -> bool {
    ["/evidence", "/event"].iter().any(|p| {
        path.strip_prefix(p)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// An error in the envelope of the lifecycle URL space `path` belongs to.
pub fn lc_error(path: &str, status: StatusCode, message: impl Into<String>) -> Response {
    if is_evidence_space(path) {
        EvidenceError::new(status, message).into_response()
    } else {
        error_for_path(path, status, message)
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn parts(resp: Response) -> (StatusCode, Value) {
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[test]
    fn evidence_body_is_errors_message() {
        let e = EvidenceError::bad_request("missing repository_key");
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            e.body(),
            json!({"errors":[{"message":"missing repository_key"}]})
        );
        assert_eq!(EvidenceError::not_found("x").status, StatusCode::NOT_FOUND);
        assert_eq!(
            EvidenceError::unauthorized("x").status,
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn evidence_space_matches_whole_segments() {
        assert!(is_evidence_space("/evidence"));
        assert!(is_evidence_space("/evidence/api/v1/evidence-search"));
        assert!(is_evidence_space("/event/api/v1/subscriptions"));
        assert!(!is_evidence_space("/eventual"));
        assert!(!is_evidence_space("/lifecycle/api/v2/promotion"));
        assert!(!is_evidence_space("/artifactory/evidence"));
    }

    #[tokio::test]
    async fn lc_error_picks_the_envelope_by_path() {
        let (s, b) = parts(lc_error("/evidence/x", StatusCode::NOT_FOUND, "nope")).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(b, json!({"errors":[{"message":"nope"}]}));

        let (_, b) = parts(lc_error(
            "/lifecycle/api/v2/x",
            StatusCode::NOT_FOUND,
            "nope",
        ))
        .await;
        assert_eq!(b["errors"][0]["status"], 404);

        let (_, b) = parts(lc_error(
            "/access/api/v2/stages",
            StatusCode::NOT_FOUND,
            "nope",
        ))
        .await;
        assert_eq!(b["errors"][0]["code"], "NOT_FOUND");
    }

    #[tokio::test]
    async fn app_error_converts() {
        let e: EvidenceError = AppError::NotFound("gone".into()).into();
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        let (s, b) = parts(e.into_response()).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert!(b["errors"][0]["message"].is_string());
    }
}
