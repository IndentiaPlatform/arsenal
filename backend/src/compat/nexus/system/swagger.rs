//! `/service/rest/swagger.{json,yaml}`: OpenAPI 3.0 document for Arsenal's
//! Nexus-compatible REST endpoints.
//!
//! Built directly from [`crate::compat::nexus::authz::ENDPOINTS`] so the
//! served OpenAPI document describes Arsenal's own endpoints without shipping
//! third-party documentation. Only the exact lower-case suffixes are served;
//! anything else falls through to the generic Siesta 404, and other methods
//! get the Siesta 405. A caller without credentials reaches all of these
//! whether anonymous access is on or not (the auth layer asks
//! [`is_document_path`]); a credential that does not validate is still the
//! `401` challenge.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde_json::{json, Map, Value};

use crate::compat::nexus::authz::ENDPOINTS;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::system::info::nexus_version;
use crate::compat::nexus::REST_PREFIX;

pub const JSON_PATH: &str = "/service/rest/swagger.json";
pub const YAML_PATH: &str = "/service/rest/swagger.yaml";

/// Build the OpenAPI 3.0.1 document from Arsenal's endpoint table.
pub fn document_value() -> Value {
    let mut paths: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    for ep in ENDPOINTS {
        let rel = ep
            .pattern
            .strip_prefix(REST_PREFIX)
            .unwrap_or(ep.pattern)
            .to_string();
        let method = ep.method.to_ascii_lowercase();
        let op = json!({
            "tags": [ep.tag],
            "summary": ep.description,
            "responses": {
                "200": { "description": "OK" }
            }
        });
        paths.entry(rel).or_default().insert(method, op);
    }
    let mut paths_obj = Map::new();
    for (path, methods) in paths {
        let mut ops = Map::new();
        for (m, op) in methods {
            ops.insert(m, op);
        }
        paths_obj.insert(path, Value::Object(ops));
    }
    json!({
        "openapi": "3.0.1",
        "info": {
            "title": "Arsenal Nexus-Compatible REST API",
            "version": nexus_version(),
        },
        "servers": [{ "url": REST_PREFIX }],
        "paths": paths_obj,
    })
}

fn json_string() -> &'static str {
    static DOC: OnceLock<String> = OnceLock::new();
    DOC.get_or_init(|| {
        serde_json::to_string(&document_value()).expect("OpenAPI document serializes to JSON")
    })
}

fn yaml_string() -> &'static str {
    static DOC: OnceLock<String> = OnceLock::new();
    DOC.get_or_init(|| {
        let mut doc = document_value();
        if let Some(obj) = doc.as_object_mut() {
            obj.remove("openapi");
        }
        let rendered = serde_yaml::to_string(&doc).expect("OpenAPI document serializes to YAML");
        let rest = rendered.strip_prefix("---\n").unwrap_or(&rendered);
        format!("openapi: 3.0.1\n{rest}")
    })
}

/// True for `/service/rest/swagger*` (the document and its misspellings,
/// which answer with 404 rather than a challenge).
pub fn is_document_path(path: &str) -> bool {
    path.strip_prefix(REST_PREFIX)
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
    document(json_string(), "application/json")
}

async fn yaml_doc() -> Response {
    document(yaml_string(), "application/yaml")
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

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    fn doc() -> Value {
        serde_json::from_str(json_string()).expect("swagger.json parses")
    }

    #[test]
    fn version_matches_the_server_header() {
        let version = doc()["info"]["version"].as_str().unwrap().to_owned();
        assert!(crate::compat::nexus::SERVER_HEADER.starts_with(&format!("Arsenal/{version} ")));
    }

    #[test]
    fn document_has_the_openapi_shape() {
        let d = doc();
        assert!(d["openapi"].as_str().unwrap().starts_with("3."));
        assert_eq!(d["info"]["title"], "Arsenal Nexus-Compatible REST API");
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
        let yaml: Value = serde_yaml::from_str(yaml_string()).expect("swagger.yaml parses");
        assert_eq!(yaml, doc());
        assert!(yaml_string().starts_with("openapi: 3."));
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
