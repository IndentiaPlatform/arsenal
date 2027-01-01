//! `POST /artifactory/api/checksum/sha256` (plan 3.10, REQ-AF-STORAGE-009):
//! "(re)compute" the SHA-256 of a file, or of every file below a folder.
//!
//! The original computes SHA-256 lazily for items deployed before it kept
//! one; this instance stores the SHA-256 of every artifact at upload (it is
//! the content address), so there is nothing left to compute. The call checks
//! the request, the caller's right to annotate the repository and that the
//! item exists, then answers `200`; the item info already carries
//! `checksums.sha256`.

use axum::{
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use serde::Deserialize;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

use super::super::auth::CompatUser;
use super::super::error::ArtifactoryError;
use super::super::storage;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

pub fn routes() -> Router<SharedState> {
    Router::new().route("/artifactory/api/checksum/sha256", post(handle))
}

/// The request body: `{"repoKey": "...", "path": "..."}`.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChecksumRequest {
    pub repo_key: String,
    #[serde(default)]
    pub path: String,
}

/// Parses the body; the repository key is mandatory, the path is taken
/// relative to the repository (no leading or trailing slash).
pub fn parse(body: &[u8]) -> ApiResult<ChecksumRequest> {
    let mut req: ChecksumRequest = serde_json::from_slice(body)
        .map_err(|e| ArtifactoryError::bad_request(format!("Invalid request body: {e}")))?;
    req.repo_key = req.repo_key.trim().to_string();
    if req.repo_key.is_empty() {
        return Err(ArtifactoryError::bad_request("repoKey is required"));
    }
    req.path = req.path.trim().trim_matches('/').to_string();
    Ok(req)
}

async fn handle(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    body: Bytes,
) -> Response {
    match compute(&state, &user, &body).await {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => e.into_response(),
    }
}

async fn compute(state: &SharedState, user: &AuthExtension, body: &[u8]) -> ApiResult<()> {
    let req = parse(body)?;
    let target = storage::resolve(state, user, &req.repo_key).await?;
    if target.virtual_repo {
        return Err(ArtifactoryError::bad_request(format!(
            "Cannot calculate checksums in virtual repository '{}'",
            target.key
        )));
    }
    storage::require_annotate(state, user, &target).await?;
    match storage::find_node(state, &target, &req.path).await? {
        Some(_) => Ok(()),
        None => Err(storage::missing(&target.key, &req.path)),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_trims_the_path_and_needs_a_repo() {
        let r = parse(br#"{"repoKey":" r ","path":"/c/f.bin/"}"#).unwrap();
        assert_eq!(
            r,
            ChecksumRequest {
                repo_key: "r".into(),
                path: "c/f.bin".into()
            }
        );
        assert_eq!(parse(br#"{"repoKey":"r"}"#).unwrap().path, "");
        assert_eq!(
            parse(br#"{"repoKey":"","path":"x"}"#).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            parse(br#"{"path":"x"}"#).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            parse(b"not json").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    /// The route registers next to the storage routes without a router
    /// conflict (matchit panics at registration otherwise).
    #[test]
    fn checksum_route_coexists_with_the_storage_routes() {
        let _ = super::super::super::storage::routes();
    }
}
