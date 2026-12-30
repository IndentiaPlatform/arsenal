//! Licence refusals of the release surfaces the original only offers on
//! Enterprise Plus / self-hosted instances (task 9.1): release bundles v1
//! (listing, assemble, transactions, store, fat manifests), air-gap export and
//! import of v1 and v2 versions.
//!
//! The original (cloud) answers each of them with `403` "Release bundle is
//! only available on Enterprise Plus licensed Artifactory instances." once the
//! caller is authenticated; an anonymous call is `401` first. One table of
//! paths, one handler.

use axum::{
    response::{IntoResponse, Response},
    routing::any,
    Router,
};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;

use super::bundles;

/// The refusal message of every gated path.
pub const ENTERPRISE_PLUS: &str =
    "Release bundle is only available on Enterprise Plus licensed Artifactory instances.";

/// Exact Artifactory-side paths refused here (each also with `/*rest`).
pub const ARTIFACTORY_GATED: [&str; 7] = [
    "/artifactory/api/release/bundles",
    "/artifactory/api/release/bundle",
    "/artifactory/api/release/store",
    "/artifactory/api/release/fat_manifest_content",
    "/artifactory/api/release/export",
    "/artifactory/api/v2/release/export",
    "/artifactory/api/release/internal/import",
];

/// Sub-paths of each v2 bundle prefix ([`bundles::PREFIXES`]) refused here.
pub const BUNDLE_GATED: [&str; 2] = ["export", "import"];

/// Every gated path, without its `/*rest` twin.
pub fn gated_paths() -> Vec<String> {
    let mut out: Vec<String> = ARTIFACTORY_GATED.iter().map(|p| p.to_string()).collect();
    for prefix in bundles::PREFIXES {
        for sub in BUNDLE_GATED {
            out.push(format!("{prefix}/{sub}"));
        }
    }
    out
}

/// The refusal routes.
pub fn routes() -> Router<SharedState> {
    gated_paths().iter().fold(Router::new(), |r, path| {
        r.route(path, any(refuse))
            .route(&format!("{path}/{{*rest}}"), any(refuse))
    })
}

/// The licence refusal, after authentication.
pub fn refusal() -> ArtifactoryError {
    ArtifactoryError::forbidden(ENTERPRISE_PLUS)
}

async fn refuse(CompatUser(_user): CompatUser) -> Response {
    refusal().into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn refusal_is_403_naming_enterprise_plus() {
        let e = refusal();
        assert_eq!(e.status, StatusCode::FORBIDDEN);
        let body = e.body().to_string();
        assert!(body.contains("Enterprise Plus"), "{body}");
        assert!(body.to_lowercase().contains("enterprise"));
    }

    #[test]
    fn gated_paths_cover_v1_export_and_both_bundle_prefixes() {
        let p = gated_paths();
        for want in [
            "/artifactory/api/release/bundles",
            "/artifactory/api/release/bundle",
            "/artifactory/api/release/store",
            "/artifactory/api/release/fat_manifest_content",
            "/artifactory/api/release/export",
            "/artifactory/api/v2/release/export",
            "/artifactory/api/release/internal/import",
            "/lifecycle/api/v2/release_bundle/export",
            "/artifactory/api/v2/release_bundle/import",
        ] {
            assert!(p.iter().any(|x| x == want), "{want}");
        }
        // the propagate receiver (task 6.5) is not refused here
        assert!(!p.iter().any(|x| x.contains("target/retention")));
    }

    #[test]
    fn routes_build_alongside_the_bundle_and_target_routes() {
        // overlapping static/wildcard registrations would panic here
        let _ = routes()
            .merge(bundles::unlayered())
            .merge(super::super::target_ui::routes());
    }
}
