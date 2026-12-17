//! `/service/rest/swagger.{json,yaml}`: the REST API document
//! (REQ-NEXUS-SYSTEM-049, 050).
//!
//! Nexus serves its OpenAPI 3 document anonymously. Code generators and API
//! clients built from it rely on the paths and on every body field it
//! declares, so the fork serves the document of the version it reports in
//! `Server` verbatim: `swagger.json` and `swagger.yaml` are the two forms
//! that version publishes, committed side by side. Only the exact lower-case
//! suffixes are served; anything else falls through to the generic Siesta
//! 404, and other methods get the Siesta 405. A caller without credentials
//! reaches all of these whether anonymous access is on or not (the auth layer
//! asks [`is_document_path`]); a credential that does not validate is still
//! the `401` challenge.

use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

use crate::compat::nexus::error::NexusError;

pub const JSON_PATH: &str = "/service/rest/swagger.json";
pub const YAML_PATH: &str = "/service/rest/swagger.yaml";

/// The document as JSON (minified).
const JSON_DOC: &str = include_str!("swagger.json");
/// The same document as YAML.
const YAML_DOC: &str = include_str!("swagger.yaml");

/// True for `/service/rest/swagger*` (the document and its misspellings,
/// which Nexus answers with the 404 rather than a challenge).
pub fn is_document_path(path: &str) -> bool {
    path.strip_prefix(crate::compat::nexus::REST_PREFIX)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| rest.starts_with("swagger"))
}

/// The two document routes.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(JSON_PATH, get(json_doc).fallback(method_not_allowed))
        .route(YAML_PATH, get(yaml_doc).fallback(method_not_allowed))
}

async fn json_doc() -> Response {
    document(JSON_DOC, "application/json")
}

async fn yaml_doc() -> Response {
    document(YAML_DOC, "application/yaml")
}

fn document(body: &'static str, content_type: &'static str) -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        body,
    )
        .into_response()
}

async fn method_not_allowed() -> Response {
    NexusError::siesta(StatusCode::METHOD_NOT_ALLOWED).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    fn doc() -> Value {
        serde_json::from_str(JSON_DOC).expect("swagger.json parses")
    }

    #[test]
    fn version_matches_the_server_header() {
        let version = doc()["info"]["version"].as_str().unwrap().to_owned();
        assert!(crate::compat::nexus::SERVER_HEADER.starts_with(&format!("Nexus/{version} ")));
    }

    #[test]
    fn document_has_the_nexus_shape() {
        let d = doc();
        assert!(d["openapi"].as_str().unwrap().starts_with("3."));
        assert_eq!(d["info"]["title"], "Nexus Repository Manager REST API");
        assert_eq!(d["servers"], serde_json::json!([{"url": "/service/rest"}]));
        let paths = d["paths"].as_object().unwrap();
        for p in [
            "/v1/status",
            "/v1/tasks",
            "/v1/capabilities",
            "/v1/email",
            "/v1/repositories",
        ] {
            assert!(paths.contains_key(p), "{p}");
        }
        assert!(paths["/v1/tasks/{id}/run"].get("post").is_some());
    }

    #[test]
    fn yaml_is_the_same_document() {
        let yaml: Value = serde_yaml::from_str(YAML_DOC).expect("swagger.yaml parses");
        assert_eq!(yaml, doc());
        assert!(YAML_DOC.starts_with("openapi: 3."));
    }

    async fn call(method: &str, path: &str) -> Response {
        routes::<()>()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[test]
    fn document_paths_are_the_swagger_family() {
        assert!(is_document_path(JSON_PATH));
        assert!(is_document_path("/service/rest/swagger.YAML"));
        assert!(!is_document_path("/service/rest/v1/swagger.json"));
        assert!(!is_document_path("/service/restswagger.json"));
    }

    #[tokio::test]
    async fn serves_both_forms_with_their_content_types() {
        for (path, ct) in [
            (JSON_PATH, "application/json"),
            (YAML_PATH, "application/yaml"),
        ] {
            let r = call("GET", path).await;
            assert_eq!(r.status(), StatusCode::OK);
            assert_eq!(r.headers()[header::CONTENT_TYPE], ct);
        }
    }

    #[tokio::test]
    async fn other_methods_get_the_siesta_405() {
        let r = call("POST", JSON_PATH).await;
        assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
}
