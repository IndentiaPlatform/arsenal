//! Docker Registry V1 under `/artifactory/api/docker/<key>/v1/...`
//! (compat/PLAN-core.md 6.6; REQ-AF-STORAGE-038).
//!
//! Every docker repository of the fork speaks the V2 API only (the cloud
//! cannot create a V1 one), so each V1 route — ping, image json, layer,
//! ancestry, checksum, repository images and tags, pushes and deletes, with
//! or without a namespace — is refused with `400 "Unsupported v1 repository
//! request for '<key>'"`. The request is never translated to V2. A key that
//! is not a docker repository is left to the dispatcher's fallback.

use axum::response::{IntoResponse, Response};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::models::repository::RepositoryVisibility;

/// Whether `rest` (the part after `api/docker/<key>/`) is a V1 route.
pub fn is_v1(rest: &str) -> bool {
    rest == "v1" || rest.starts_with("v1/")
}

/// The refusal message for repository `key`.
pub fn message(key: &str) -> String {
    format!("Unsupported v1 repository request for '{key}'")
}

/// Whether a repository with this format is a (V2) docker repository.
pub fn is_docker_format(format: &str) -> bool {
    matches!(
        format,
        "docker" | "podman" | "buildx" | "oras" | "wasm_oci" | "helm_oci"
    )
}

/// The refusal when `key` names a docker repository `user` may read, else
/// `None` (the dispatcher's fallback answers): a caller who cannot read the
/// repository learns nothing about it (minor finding of the wave-core
/// review).
pub async fn refuse(
    state: &SharedState,
    user: Option<&AuthExtension>,
    key: &str,
) -> Option<Response> {
    let row: Option<(uuid::Uuid, String, RepositoryVisibility)> = arsenal_store::query_as(
        "SELECT id, format::text, visibility FROM repositories WHERE key = $1",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let (id, _, visibility) = row.filter(|(_, f, _)| is_docker_format(f))?;
    let readable = crate::compat::auth::readable_repo_ids(state, user, &[(id, visibility)])
        .await
        .is_ok_and(|ids| !ids.is_empty());
    readable.then(|| ArtifactoryError::bad_request(message(key)).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_v1_routes() {
        assert!(is_v1("v1"));
        assert!(is_v1("v1/_ping"));
        assert!(is_v1("v1/repositories/ns/foo/tags/latest/json"));
        assert!(!is_v1("v2/_catalog"));
        assert!(!is_v1("v10/x"));
        assert!(!is_v1(""));
    }

    #[test]
    fn names_the_repository() {
        assert_eq!(message("d1"), "Unsupported v1 repository request for 'd1'");
    }

    #[test]
    fn only_docker_formats_are_refused() {
        assert!(is_docker_format("docker"));
        assert!(is_docker_format("podman"));
        assert!(!is_docker_format("npm"));
    }
}
