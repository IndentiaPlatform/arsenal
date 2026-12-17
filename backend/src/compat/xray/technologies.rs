//! Supported technologies and feature entitlements (plan task 3.6;
//! REQ-XRAY-DATA-002, 003, 090, 091).
//!
//! - `GET /xray/api/v1/supportedTechnologies` answers the embedded
//!   `data/supported_technologies.json`: every package type the original
//!   lists with the file extensions (or file names) that identify it. As on
//!   the original there is no `swift`, and the `generic` entry lists only the
//!   `.tar.<c>` forms of compressed tarballs, never a bare `.gz`/`.xz`.
//! - `GET /xray/api/v1/entitlements/feature/<id>` answers
//!   `{"entitled":false,"feature_id":"<id>"}` for every id: no Advanced
//!   Security feature is offered, and an unknown id is not an error.
//!
//! Both sit behind the compat auth layer.

use axum::extract::Path;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

/// The supportedTechnologies document, verbatim.
pub const SUPPORTED_TECHNOLOGIES: &str = include_str!("data/supported_technologies.json");

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(
            "/xray/api/v1/supportedTechnologies",
            get(supported_technologies),
        )
        .route(
            "/xray/api/v1/entitlements/feature/:feature_id",
            get(entitlement),
        )
}

async fn supported_technologies() -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        SUPPORTED_TECHNOLOGIES,
    )
        .into_response()
}

/// The entitlement answer for `feature_id`: never entitled.
pub fn entitlement_doc(feature_id: &str) -> Value {
    json!({ "entitled": false, "feature_id": feature_id })
}

async fn entitlement(Path(feature_id): Path<String>) -> Json<Value> {
    Json(entitlement_doc(&feature_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    fn doc() -> Value {
        serde_json::from_str(SUPPORTED_TECHNOLOGIES).unwrap()
    }

    fn exts(doc: &Value, t: &str) -> Vec<String> {
        doc["supported_package_types"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["type"] == t)
            .flat_map(|p| p["extensions"].as_array().unwrap().iter())
            .map(|e| e["extension"].as_str().unwrap().to_owned())
            .collect()
    }

    fn has(doc: &Value, t: &str, want: &[&str]) {
        let got = exts(doc, t);
        for w in want {
            assert!(got.iter().any(|g| g == w), "{t} lacks {w}");
        }
    }

    #[test]
    fn every_entry_is_well_formed_and_unique() {
        let d = doc();
        let types = d["supported_package_types"].as_array().unwrap();
        let mut seen = std::collections::HashSet::new();
        for p in types {
            let t = p["type"].as_str().unwrap();
            assert!(!t.is_empty());
            assert!(seen.insert(t.to_owned()), "duplicate type {t}");
            let e = p["extensions"].as_array().unwrap();
            assert!(!e.is_empty(), "{t} has no extensions");
            let mut es = std::collections::HashSet::new();
            for x in e {
                let x = x["extension"].as_str().unwrap();
                assert!(!x.is_empty());
                assert!(es.insert(x), "{t}: duplicate {x}");
            }
        }
        for t in [
            "npm",
            "maven",
            "pypi",
            "docker",
            "go",
            "nuget",
            "conan",
            "huggingfaceml",
        ] {
            assert!(seen.contains(t), "missing {t}");
        }
        assert!(!seen.contains("swift") && !seen.contains("swiftpm"));
    }

    #[test]
    fn jvm_dotnet_and_c_types_list_their_extensions() {
        let d = doc();
        for t in ["maven", "gradle", "ivy", "sbt"] {
            has(
                &d,
                t,
                &[".jar", ".war", ".ear", ".aar", ".zip", ".tar.gz", ".7z"],
            );
        }
        has(&d, "maven", &[".module"]);
        has(&d, "nuget", &[".nupkg"]);
        has(&d, "conan", &["conanmanifest.txt"]);
    }

    #[test]
    fn other_types_list_their_extensions() {
        let d = doc();
        for (t, e) in [
            ("npm", &[".tgz", ".tar.gz"][..]),
            ("bower", &[".tgz", ".tar.gz"]),
            ("pypi", &[".whl", ".egg", ".tar.gz"]),
            ("conda", &[".conda", ".tar.bz2"]),
            ("cran", &[".tar.gz", ".zip"]),
            ("gems", &[".gem"]),
            ("go", &[".zip"]),
            ("cargo", &[".crate"]),
            ("composer", &[".zip", ".tar.gz"]),
            ("pub", &[".tar.gz"]),
            ("cocoapods", &[".zip", ".tar.gz"]),
            ("hex", &[".tar.gz"]),
            ("terraformbackend", &["state.latest.json"]),
            ("debian", &[".deb"]),
            ("rpm", &[".rpm"]),
            ("yum", &[".rpm"]),
            ("alpine", &[".apk"]),
            ("docker", &["manifest.json", "list.manifest.json"]),
            ("oci", &["manifest.json", "list.manifest.json"]),
            ("huggingfaceml", &[".jfrog_huggingface_model_info.json"]),
        ] {
            has(&d, t, e);
        }
    }

    #[test]
    fn generic_lists_archives_models_and_sboms_but_no_bare_compression() {
        let d = doc();
        has(
            &d,
            "generic",
            &[
                ".zip",
                ".tar",
                ".7z",
                ".rar",
                ".aar",
                ".cpio",
                ".iso",
                ".img",
                ".ova",
                ".vmdk",
                ".squashfs",
                ".tar.gz",
                ".tar.bz2",
                ".tar.xz",
                ".tar.lzma",
                ".tar.zst",
            ],
        );
        has(
            &d,
            "generic",
            &[
                ".ckpt",
                ".dill",
                ".flax",
                ".ggml",
                ".gguf",
                ".h5",
                ".hdf5",
                ".joblib",
                ".keras",
                ".mpk",
                ".msgpack",
                ".nemo",
                ".npy",
                ".npz",
                ".onnx",
                ".pb",
                ".pdparams",
                ".pkl",
                ".pt",
                ".pth",
                ".safetensors",
                ".tflite",
            ],
        );
        has(&d, "generic", &[".cdx.json", ".cdx.xml", ".spdx.json"]);
        let g = exts(&d, "generic");
        for bare in [".gz", ".bz2", ".xz", ".lzma", ".zst", ".bin", ".qcow2"] {
            assert!(!g.iter().any(|e| e == bare), "generic lists {bare}");
        }
    }

    #[test]
    fn entitlements_are_never_granted() {
        assert_eq!(
            entitlement_doc("sbom"),
            json!({"entitled": false, "feature_id": "sbom"})
        );
    }

    #[tokio::test]
    async fn routes_answer_the_documents() {
        let app: Router = routes();
        let resp = app
            .clone()
            .oneshot(
                Request::get("/xray/api/v1/supportedTechnologies")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v, doc());
        let resp = app
            .oneshot(
                Request::get("/xray/api/v1/entitlements/feature/xyz-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v, json!({"entitled": false, "feature_id": "xyz-1"}));
    }
}
