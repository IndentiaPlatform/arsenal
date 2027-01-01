//! `GET /artifactory/api/archive/download/<repo>/<folder>` (plan 3.9,
//! REQ-AF-STORAGE-015): folder archive download.
//!
//! The original ships with the admin "download folder" setting off and then
//! answers every such request `403 "Download Folder functionality is
//! disabled."`, whatever the repository, folder or archive type. This
//! instance has no such setting yet, so it always gives that answer. A real
//! zip stream (and the `maxFiles` / `maxSizeMb` / `maxConcurrentRequests`
//! limits) is a later option behind a config flag.

use axum::{
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

use crate::api::SharedState;

use super::super::error::ArtifactoryError;

/// The message the original gives while folder download is off.
pub const DISABLED_MESSAGE: &str = "Download Folder functionality is disabled.";

pub fn routes() -> Router<SharedState> {
    Router::new().route("/artifactory/api/archive/download/{*rest}", get(download))
}

async fn download() -> Response {
    disabled().into_response()
}

/// The `403` a folder download gets while the feature is off.
pub fn disabled() -> ArtifactoryError {
    ArtifactoryError::forbidden(DISABLED_MESSAGE)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn disabled_is_the_originals_403() {
        let err = disabled();
        assert_eq!(err.status, StatusCode::FORBIDDEN);
        assert_eq!(
            err.body()["errors"][0]["message"],
            "Download Folder functionality is disabled."
        );
    }

    #[tokio::test]
    async fn handler_answers_403() {
        assert_eq!(download().await.status(), StatusCode::FORBIDDEN);
    }

    /// The archive route registers next to the storage routes without a
    /// router conflict (matchit panics at registration otherwise).
    #[test]
    fn archive_route_coexists_with_the_storage_routes() {
        let _ = super::super::super::storage::routes();
    }
}
