//! P2 (Eclipse update sites), plan J7 (JVM-014, OS-026).
//!
//! P2 has no local class (F0.2 class matrix); a P2 remote proxies an update
//! site like a generic remote (plain content reads, no hook). A P2 virtual
//! aggregates only the sub-repositories configured in `p2Urls`, which the
//! REST API cannot set (JVM-016 [LATER]), so its root has nothing to
//! aggregate: it refuses compressed metadata outright and answers the
//! non-compressed composite metadata with "no sub P2 repositories".

use async_trait::async_trait;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{FmtRepo, FormatHooks};

/// Compressed metadata a P2 virtual root never serves.
const COMPRESSED_ROOT: [&str; 4] = [
    "content.jar",
    "artifacts.jar",
    "compositeContent.jar",
    "compositeArtifacts.jar",
];

/// Composite metadata a P2 virtual root builds from its sub-repositories.
const COMPOSITE_ROOT: [&str; 2] = ["compositeContent.xml", "compositeArtifacts.xml"];

/// The `p2.index` a P2 virtual root serves: a Java properties text that
/// sends P2 clients to the composite metadata (`!` escaped as `\!`, OS-035).
pub const VIRTUAL_P2_INDEX: &str = "version = 1\n\
metadata.repository.factory.order = compositeContent.xml,\\!\n\
artifact.repository.factory.order = compositeArtifacts.xml,\\!\n";

/// The refusal of a read at a P2 virtual's root, if `path` is root metadata.
pub fn virtual_root_refusal(path: &str) -> Option<String> {
    let path = path.trim_start_matches('/');
    if COMPRESSED_ROOT.contains(&path) {
        return Some(format!(
            "The P2 virtual repository root serves only non-compressed composite content and \
             artifacts metadata: {path} is not available"
        ));
    }
    COMPOSITE_ROOT.contains(&path).then(|| {
        "There are no sub P2 repositories to aggregate: configure P2 URLs on the virtual \
         repository"
            .to_string()
    })
}

/// The answer of a P2 virtual to a read of `path`: root metadata is refused
/// whatever the members hold; an auth challenge (`401`/`403`) from the
/// native layer stands, so `forceP2Authentication` and anonymous refusals
/// keep precedence (OS-026).
pub fn virtual_answer(repo: &FmtRepo, path: &str, response: Response) -> Response {
    if repo.rclass != "virtual"
        || matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        )
    {
        return response;
    }
    if path.trim_start_matches('/') == "p2.index" {
        return (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "text/plain")],
            VIRTUAL_P2_INDEX,
        )
            .into_response();
    }
    match virtual_root_refusal(path) {
        Some(m) => ArtifactoryError::not_found(m).into_response(),
        None => response,
    }
}

/// The content hooks of `p2`. The refusal runs after the read (H14), the
/// one hook both virtual read paths (member walk and native) reach after
/// authentication.
pub struct P2Hooks;

#[async_trait]
impl FormatHooks for P2Hooks {
    async fn after_read(
        &self,
        _state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        response: Response,
    ) -> Response {
        virtual_answer(repo, path, response)
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn repo(rclass: &str) -> FmtRepo {
        FmtRepo {
            id: Uuid::nil(),
            key: "p2v".into(),
            rclass: rclass.into(),
            package_type: "p2".into(),
            config: serde_json::json!({}),
        }
    }

    #[test]
    fn compressed_root_metadata_is_refused() {
        for p in COMPRESSED_ROOT {
            let m = virtual_root_refusal(p).unwrap();
            assert!(m.contains("non-compressed"), "{p}");
        }
        assert!(virtual_root_refusal("/content.jar").is_some());
    }

    #[test]
    fn composite_xml_has_nothing_to_aggregate() {
        for p in COMPOSITE_ROOT {
            assert!(virtual_root_refusal(p)
                .unwrap()
                .contains("no sub P2 repositories"));
        }
    }

    #[test]
    fn other_paths_pass() {
        for p in [
            "",
            "plugins/a_1.0.jar",
            "sub/content.jar",
            "content.xml",
            "p2.index",
        ] {
            assert!(virtual_root_refusal(p).is_none(), "{p}");
        }
    }

    #[tokio::test]
    async fn only_virtuals_answer_root_metadata() {
        let state = crate::compat::tests::test_state();
        let ok = || StatusCode::OK.into_response();
        let got = P2Hooks
            .after_read(&state, &repo("virtual"), "content.jar", ok())
            .await;
        assert_eq!(got.status(), StatusCode::NOT_FOUND);
        let got = P2Hooks
            .after_read(&state, &repo("remote"), "compositeContent.jar", ok())
            .await;
        assert_eq!(got.status(), StatusCode::OK);
        let got = P2Hooks
            .after_read(&state, &repo("virtual"), "plugins/a.jar", ok())
            .await;
        assert_eq!(got.status(), StatusCode::OK);
    }

    #[test]
    fn virtual_p2_index_points_at_composites() {
        assert!(VIRTUAL_P2_INDEX.starts_with("version = 1\n"));
        assert!(VIRTUAL_P2_INDEX
            .contains("metadata.repository.factory.order = compositeContent.xml,\\!\n"));
        assert!(VIRTUAL_P2_INDEX
            .contains("artifact.repository.factory.order = compositeArtifacts.xml,\\!\n"));
        let got = virtual_answer(
            &repo("virtual"),
            "p2.index",
            StatusCode::NOT_FOUND.into_response(),
        );
        assert_eq!(got.status(), StatusCode::OK);
        let got = virtual_answer(&repo("remote"), "p2.index", StatusCode::OK.into_response());
        assert_eq!(got.status(), StatusCode::OK);
    }

    #[test]
    fn auth_challenges_stand() {
        for s in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
            let got = virtual_answer(&repo("virtual"), "compositeContent.xml", s.into_response());
            assert_eq!(got.status(), s);
        }
        let got = virtual_answer(
            &repo("virtual"),
            "compositeContent.xml",
            StatusCode::NOT_FOUND.into_response(),
        );
        assert_eq!(got.status(), StatusCode::NOT_FOUND);
    }
}
