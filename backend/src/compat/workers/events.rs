//! Artifactory's Workers event catalogue (REQ-WORKERS-001..008).
//!
//! `GET /artifactory/api/v1/workers/events` lists one descriptor per event a
//! worker can bind to, sorted by `name`: its filter rules, whether it runs
//! asynchronously, a TypeScript sample and a sample payload. The data is the
//! embedded [`CATALOGUE`] (written for this fork; the event names, request
//! type names and attribute table follow the observed catalogue). Any
//! authenticated caller may read it; there is no per-event route and the list
//! is read-only.

use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;

use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;

/// The event catalogue, a JSON array sorted by `name`.
pub const CATALOGUE: &str = include_str!("catalogue.json");

/// The catalogue route.
pub const PATH: &str = "/artifactory/api/v1/workers/events";

const METHOD_NOT_ALLOWED: &str = "Method Not Allowed";

/// Answer for `method` on the catalogue route, for an authenticated caller.
pub fn catalogue_answer(method: &Method) -> Response {
    if method == Method::GET || method == Method::HEAD {
        ([(header::CONTENT_TYPE, "application/json")], CATALOGUE).into_response()
    } else {
        ArtifactoryError::new(StatusCode::METHOD_NOT_ALLOWED, METHOD_NOT_ALLOWED).into_response()
    }
}

/// There is no per-event route: `/events/<name>` is `404`.
fn no_event_route() -> Response {
    ArtifactoryError::new(StatusCode::NOT_FOUND, "Not Found").into_response()
}

/// Routes behind the compat auth layer.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(
            PATH,
            any(|_: CompatUser, method: Method| async move { catalogue_answer(&method) }),
        )
        .route(
            &format!("{PATH}/{{*rest}}"),
            any(|_: CompatUser| async { no_event_route() }),
        )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::{BTreeMap, HashSet};

    fn catalogue() -> Vec<Value> {
        serde_json::from_str(CATALOGUE).expect("catalogue.json parses")
    }

    fn by_name() -> BTreeMap<String, Value> {
        catalogue()
            .into_iter()
            .map(|e| (e["name"].as_str().unwrap().to_string(), e))
            .collect()
    }

    /// `(request type, filter, mandatory, async)` of `name`.
    fn attrs(name: &str) -> (String, String, bool, bool) {
        let e = by_name()
            .remove(name)
            .unwrap_or_else(|| panic!("{name} missing"));
        (
            e["executionRequestType"].as_str().unwrap().to_string(),
            e["filterType"].as_str().unwrap().to_string(),
            e["mandatoryFilter"].as_bool().unwrap(),
            e["isAsync"].as_bool().unwrap(),
        )
    }

    fn check(rows: &[(&str, &str, &str, bool, bool)]) {
        for (name, t, f, m, a) in rows {
            assert_eq!(
                attrs(name),
                (t.to_string(), f.to_string(), *m, *a),
                "{name}"
            );
        }
    }

    #[test]
    fn descriptors_have_the_catalogue_shape_and_are_sorted_and_unique() {
        let all = catalogue();
        assert_eq!(all.len(), 36);
        let names: Vec<&str> = all.iter().map(|e| e["name"].as_str().unwrap()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len());
        for e in &all {
            let t = e["executionRequestType"].as_str().unwrap();
            assert_eq!(e["service"], "artifactory");
            assert!(!e["meta"]["description"].as_str().unwrap().is_empty());
            assert!(e["meta"]["docUrl"].as_str().unwrap().starts_with("http"));
            assert!(t.ends_with("Request") && t.chars().next().unwrap().is_ascii_uppercase());
            assert!(matches!(e["filterType"].as_str(), Some("repo" | "none")));
            assert_eq!(e["supportProjects"], true);
            assert!(e["payloadDocumentation"]
                .as_str()
                .unwrap()
                .contains(&format!("interface {t}")));
            let payload: Value =
                serde_json::from_str(e["sample"]["payload"].as_str().unwrap()).unwrap();
            assert!(payload.is_object(), "{}", e["name"]);
        }
    }

    #[test]
    fn sample_code_is_a_default_exported_async_function_of_the_request_type() {
        for e in catalogue() {
            let name = e["name"].as_str().unwrap();
            let mut t = e["executionRequestType"].as_str().unwrap().to_string();
            if name == "BEFORE_DOWNLOAD_REQUEST" {
                t.push_str("Request");
            }
            let r = format!("{}Response", t.strip_suffix("Request").unwrap());
            let code = e["sample"]["code"]
                .as_str()
                .unwrap()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let one_line = format!(
                "export default async (context: PlatformContext, data: {t}): Promise<{r}> =>"
            );
            let split = format!(
                "export default async ( context: PlatformContext, data: {t} ): Promise<{r}> =>"
            );
            assert!(code.contains(&one_line) || code.contains(&split), "{name}");
        }
    }

    #[test]
    fn upload_download_and_remote_events() {
        check(&[
            (
                "BEFORE_DOWNLOAD_REQUEST",
                "BeforeDownloadRequest",
                "repo",
                true,
                false,
            ),
            (
                "BEFORE_DOWNLOAD",
                "BeforeDownloadRequest",
                "repo",
                true,
                true,
            ),
            ("AFTER_DOWNLOAD", "AfterDownloadRequest", "repo", true, true),
            (
                "AFTER_DOWNLOAD_ERROR",
                "AfterDownloadErrorRequest",
                "repo",
                true,
                false,
            ),
            ("BEFORE_UPLOAD", "BeforeUploadRequest", "repo", true, true),
            ("BEFORE_CREATE", "BeforeCreateRequest", "repo", true, false),
            ("AFTER_CREATE", "AfterCreateRequest", "repo", true, true),
            (
                "BEFORE_REMOTE_DOWNLOAD",
                "BeforeRemoteDownloadRequest",
                "repo",
                true,
                false,
            ),
            (
                "AFTER_REMOTE_DOWNLOAD",
                "AfterRemoteDownloadRequest",
                "repo",
                true,
                true,
            ),
            (
                "BEFORE_REMOTE_INFO",
                "BeforeRemoteInfoRequest",
                "repo",
                true,
                false,
            ),
            (
                "ALT_REMOTE_PATH",
                "AltRemotePathRequest",
                "repo",
                true,
                false,
            ),
            (
                "ALT_REMOTE_CONTENT",
                "AltRemoteContentRequest",
                "repo",
                true,
                false,
            ),
            (
                "ALT_ALL_RESPONSES",
                "AltAllResponsesRequest",
                "repo",
                true,
                true,
            ),
        ]);
        let names = by_name();
        for absent in [
            "BEFORE_UPLOAD_REQUEST",
            "AFTER_SAVE",
            "ALT_RESPONSE",
            "BEFORE_REMOTE_INFO_REQUEST",
            "BEFORE_CREATE_PROPERTY",
        ] {
            assert!(!names.contains_key(absent), "{absent}");
        }
        assert!(names.keys().all(|n| !n.contains("REPOSITORY")));
    }

    #[test]
    fn item_repository_replication_and_build_events() {
        check(&[
            ("BEFORE_COPY", "BeforeCopyRequest", "repo", true, false),
            ("AFTER_COPY", "AfterCopyRequest", "repo", true, true),
            ("BEFORE_MOVE", "BeforeMoveRequest", "repo", true, false),
            ("AFTER_MOVE", "AfterMoveRequest", "repo", true, true),
            ("BEFORE_DELETE", "BeforeDeleteRequest", "repo", true, true),
            ("AFTER_DELETE", "AfterDeleteRequest", "repo", true, true),
            (
                "BEFORE_PROPERTY_CREATE",
                "BeforePropertyCreateRequest",
                "repo",
                true,
                true,
            ),
            (
                "AFTER_PROPERTY_DELETE",
                "AfterPropertyDeleteRequest",
                "repo",
                true,
                true,
            ),
            (
                "BEFORE_REPO_CREATE",
                "BeforeRepoCreateRequest",
                "none",
                false,
                false,
            ),
            (
                "AFTER_REPO_DELETE",
                "AfterRepoDeleteRequest",
                "none",
                false,
                true,
            ),
            (
                "BEFORE_FILE_REPLICATION",
                "BeforeFileReplicationRequest",
                "repo",
                true,
                false,
            ),
            (
                "BEFORE_STATISTICS_REPLICATION",
                "BeforeStatisticsReplicationRequest",
                "repo",
                true,
                false,
            ),
            (
                "BEFORE_BUILD_INFO_SAVE",
                "BeforeBuildInfoSaveRequest",
                "none",
                false,
                false,
            ),
            (
                "AFTER_BUILD_INFO_SAVE",
                "AfterBuildInfoSaveRequest",
                "none",
                false,
                true,
            ),
        ]);
        let e = by_name().remove("AFTER_BUILD_INFO_SAVE").unwrap();
        let p: Value = serde_json::from_str(e["sample"]["payload"].as_str().unwrap()).unwrap();
        assert!(p["build"]["name"].is_string() && p["build"]["number"].is_string());
        assert!(p["build"]["started"].is_string() && p["build"]["modules"].is_array());
    }

    #[tokio::test]
    async fn get_serves_the_catalogue_and_other_methods_answer_405() {
        let resp = catalogue_answer(&Method::GET);
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = catalogue_answer(&Method::POST);
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        #[allow(clippy::disallowed_methods)] // test: tiny bounded error body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["errors"][0]["message"], METHOD_NOT_ALLOWED);
        assert_eq!(no_event_route().status(), StatusCode::NOT_FOUND);
    }
}
