//! Upload specs, `GET /v1/formats/upload-specs` and
//! `GET /v1/formats/{format}/upload-specs` (REQ-NEXUS-CONTENT-010, 011).
//!
//! Static data: `upload_specs.json` is the oracle's answer (Nexus 3.97.2
//! Community), 18 formats in its order, without docker (no upload) and
//! cargo. The component upload ([`super::upload`]) validates against the
//! same specs.

use std::sync::OnceLock;

use axum::{
    extract::Path,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::Value;

use crate::compat::nexus::error::NexusError;

/// The oracle's `GET /v1/formats/upload-specs`, compact.
const SPECS_JSON: &str = include_str!("upload_specs.json");

/// Every upload spec, parsed once.
pub fn all() -> &'static [Value] {
    static SPECS: OnceLock<Vec<Value>> = OnceLock::new();
    SPECS.get_or_init(|| serde_json::from_str(SPECS_JSON).expect("upload_specs.json is valid"))
}

/// The spec of `format`, `None` when the format has no upload.
pub fn of(format: &str) -> Option<&'static Value> {
    all()
        .iter()
        .find(|s| s.get("format").and_then(Value::as_str) == Some(format))
}

/// One upload field of a spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub kind: String,
    pub optional: bool,
}

fn fields(spec: &Value, key: &str) -> Vec<Field> {
    spec.get(key)
        .and_then(Value::as_array)
        .map(|fs| {
            fs.iter()
                .map(|f| Field {
                    name: f["name"].as_str().unwrap_or_default().to_string(),
                    kind: f["type"].as_str().unwrap_or_default().to_string(),
                    optional: f["optional"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The component fields of a spec, in order.
pub fn component_fields(spec: &Value) -> Vec<Field> {
    fields(spec, "componentFields")
}

/// The asset fields of a spec, in order (the `FILE` field included).
pub fn asset_fields(spec: &Value) -> Vec<Field> {
    fields(spec, "assetFields")
}

fn json(body: String) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// `GET /v1/formats/upload-specs` (REQ-NEXUS-CONTENT-010).
pub async fn list() -> Response {
    json(SPECS_JSON.trim_end().to_string())
}

/// `GET /v1/formats/{format}/upload-specs` → one spec, Siesta `404` for a
/// format without upload (REQ-NEXUS-CONTENT-011).
pub async fn get(Path(format): Path<String>) -> Response {
    match of(&format) {
        Some(spec) => json(spec.to_string()),
        None => NexusError::siesta(StatusCode::NOT_FOUND).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oracle_order_without_docker_and_cargo() {
        let names: Vec<&str> = all()
            .iter()
            .map(|s| s["format"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "apt",
                "maven2",
                "raw",
                "alpine",
                "ansiblegalaxy",
                "composer",
                "conda",
                "go",
                "helm",
                "npm",
                "nuget",
                "pypi",
                "pub",
                "r",
                "rubygems",
                "swift",
                "terraform",
                "yum"
            ]
        );
        assert!(of("docker").is_none());
        assert!(of("cargo").is_none());
    }

    #[test]
    fn every_field_carries_the_full_object() {
        for spec in all() {
            for key in ["componentFields", "assetFields"] {
                for f in spec[key].as_array().unwrap() {
                    let mut keys: Vec<&String> = f.as_object().unwrap().keys().collect();
                    keys.sort();
                    assert_eq!(
                        keys,
                        [
                            "description",
                            "group",
                            "groupHelpText",
                            "name",
                            "optional",
                            "options",
                            "type"
                        ]
                    );
                }
            }
        }
    }

    #[test]
    fn raw_and_maven_fields() {
        let raw = of("raw").unwrap();
        assert_eq!(
            component_fields(raw),
            [Field {
                name: "directory".into(),
                kind: "STRING".into(),
                optional: false
            }]
        );
        let names = |fs: Vec<Field>| fs.into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert_eq!(names(asset_fields(raw)), ["filename", "asset"]);
        let mvn = of("maven2").unwrap();
        assert_eq!(
            names(component_fields(mvn)),
            [
                "groupId",
                "artifactId",
                "version",
                "generate-pom",
                "packaging"
            ]
        );
        assert_eq!(
            names(asset_fields(mvn)),
            ["classifier", "extension", "asset"]
        );
        assert!(component_fields(mvn)
            .iter()
            .any(|f| f.name == "generate-pom" && f.kind == "BOOLEAN" && f.optional));
    }

    #[tokio::test]
    async fn unknown_formats_get_the_siesta_404() {
        let r = get(Path("docker".to_string())).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let r = get(Path("raw".to_string())).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()[header::CONTENT_TYPE], "application/json");
    }
}
