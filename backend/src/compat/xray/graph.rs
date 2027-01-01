//! Artifact dependency graphs (plan task 3.3; REQ-SCAN-024,
//! REQ-XRAY-DATA-022).
//!
//! `POST /xray/api/v1/dependencyGraph/artifact` with `{"path":"default/<repo>/<path>"}`
//! answers the scanned artifact and the components found inside it;
//! `POST /xray/api/v1/dependencyGraph/artifactDelta` answers the two
//! artifacts it compares. Both read the components
//! [`crate::compat::scan::findings`] derived from the native scan.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::scan::inventory::{image, sbom};
use crate::compat::scan::sbom::export::model_parts;
use crate::compat::scan::view::{self, ComponentView};
use crate::compat::xray::summary::{
    artifact_pkg_type, by_path, internal, pkg_type_wire, scanned, split_summary_path, Located,
    NOT_INDEXED,
};
use crate::compat::xray::wire::{parse_object, BodyError};
use std::collections::{HashMap, HashSet};

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/dependencyGraph/artifact", post(artifact))
        .route("/xray/api/v1/dependencyGraph/artifactDelta", post(delta))
}

// ---------------------------------------------------------------------------
// Pure shapers
// ---------------------------------------------------------------------------

/// The `400` text of a delta whose artifacts are missing or not indexed
/// (one quote pair around both paths).
pub fn delta_error(source: &str, target: &str) -> String {
    format!("Artifacts '{source} and {target}' don't exist or aren't indexed in Xray")
}

/// The string field `key` of a body (`""` when absent or not a string).
pub fn field<'a>(body: &'a Map<String, Value>, key: &str) -> &'a str {
    body.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// The artifact block of a graph: name, wire path, capitalised package type,
/// sha256 and the root component's id without its scheme.
pub fn artifact_block(
    artifact_path: &str,
    format: &str,
    sha256: &str,
    components: &[ComponentView],
) -> Map<String, Value> {
    let name = artifact_path.rsplit('/').next().unwrap_or(artifact_path);
    let component_id = components
        .iter()
        .find(|c| c.is_root)
        .map(|c| c.short_id.clone())
        .unwrap_or_else(|| name.to_string());
    let mut m = Map::new();
    m.insert("name".into(), json!(name));
    m.insert("path".into(), json!(artifact_path));
    m.insert(
        "pkg_type".into(),
        json!(artifact_pkg_type(format, components)),
    );
    m.insert("sha256".into(), json!(sha256));
    m.insert("component_id".into(), json!(component_id));
    m
}

/// The name a component is listed with: a model's file name, else its id.
pub fn component_name(c: &ComponentView) -> String {
    match model_parts(&c.component_id) {
        Some((_, file, _)) => file.to_string(),
        None => c.short_id.clone(),
    }
}

/// The CPEs of a component: one per OS package of an image
/// (`cpe:2.3:a:<name>:<name>:<version>:*:*:*:*:*:*:*`), none otherwise.
pub fn cpes(c: &ComponentView) -> Vec<String> {
    if c.pkg_type != image::ALPINE {
        return Vec::new();
    }
    let mut parts = c.short_id.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(_), Some(name), Some(version)) => {
            vec![format!("cpe:2.3:a:{name}:{name}:{version}:*:*:*:*:*:*:*")]
        }
        _ => Vec::new(),
    }
}

/// One nested component of a graph.
pub fn component_node(c: &ComponentView) -> Value {
    let mut doc = json!({
        "component_name": component_name(c),
        "component_id": c.short_id,
        "package_type": pkg_type_wire(&c.pkg_type),
        "components": [],
    });
    let cpes = cpes(c);
    if !cpes.is_empty() {
        doc["cpes"] = json!(cpes);
    }
    doc
}

/// The chain key of an imported SBOM component (`None` for the rest).
fn sbom_key(c: &ComponentView) -> Option<&str> {
    sbom::chain_key(c.path.as_deref()?, &c.short_id)
}

/// The non-root components as graph nodes: flat, except that a component
/// of an imported SBOM hangs below the component it depends on.
pub fn nested_nodes(components: &[ComponentView]) -> Vec<Value> {
    let nested: Vec<&ComponentView> = components.iter().filter(|c| !c.is_root).collect();
    let keys: HashSet<&str> = nested.iter().filter_map(|c| sbom_key(c)).collect();
    let mut children: HashMap<&str, Vec<&ComponentView>> = HashMap::new();
    let mut top = Vec::new();
    for c in &nested {
        let parent = c
            .path
            .as_deref()
            .and_then(|p| sbom::parent_path(p, &c.short_id))
            .filter(|p| keys.contains(p));
        match parent {
            Some(p) => children.entry(p).or_default().push(c),
            None => top.push(*c),
        }
    }
    fn node(
        c: &ComponentView,
        children: &HashMap<&str, Vec<&ComponentView>>,
        depth: usize,
    ) -> Value {
        let mut doc = component_node(c);
        if depth < 64 {
            if let Some(kids) = sbom_key(c).and_then(|k| children.get(k)) {
                doc["components"] =
                    Value::Array(kids.iter().map(|k| node(k, children, depth + 1)).collect());
            }
        }
        doc
    }
    top.into_iter().map(|c| node(c, &children, 0)).collect()
}

/// The `dependencyGraph/artifact` answer; `components` is left out for a
/// leaf package, as the original does.
pub fn graph_doc(
    artifact_path: &str,
    format: &str,
    sha256: &str,
    components: &[ComponentView],
) -> Value {
    let mut out = Map::new();
    out.insert(
        "artifact".into(),
        Value::Object(artifact_block(artifact_path, format, sha256, components)),
    );
    let nested = nested_nodes(components);
    if !nested.is_empty() {
        out.insert("components".into(), Value::Array(nested));
    }
    Value::Object(out)
}

/// One side of a delta: the artifact block with its (empty) `cpes`.
pub fn delta_side(
    artifact_path: &str,
    format: &str,
    sha256: &str,
    components: &[ComponentView],
) -> Value {
    let mut m = artifact_block(artifact_path, format, sha256, components);
    m.insert("cpes".into(), json!([]));
    Value::Object(m)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// The scanned, readable artifact a `default/<repo>/<path>` names.
async fn scanned_at(
    state: &SharedState,
    auth: &AuthExtension,
    wire_path: &str,
) -> Result<Option<(Located, Vec<ComponentView>)>, XrayError> {
    let Some((repo, path)) = split_summary_path(wire_path) else {
        return Ok(None);
    };
    let Some(a) = by_path(state, repo, path).await? else {
        return Ok(None);
    };
    if !scanned(state, auth, &a).await? {
        return Ok(None);
    }
    let components = view::components(&state.db, a.id).await.map_err(internal)?;
    Ok(Some((a, components)))
}

async fn artifact(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    body: Bytes,
) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Json)?;
        let p = field(&body, "path");
        let Some((a, comps)) = scanned_at(&state, &auth, p).await? else {
            return Err(XrayError::new(StatusCode::BAD_REQUEST, NOT_INDEXED));
        };
        Ok(Json(graph_doc(&a.wire_path(), &a.format, &a.sha256, &comps)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn delta(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    body: Bytes,
) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Json)?;
        let (s, t) = (
            field(&body, "source_artifact_path"),
            field(&body, "target_artifact_path"),
        );
        let missing = || XrayError::new(StatusCode::BAD_REQUEST, delta_error(s, t));
        let source = scanned_at(&state, &auth, s).await?.ok_or_else(missing)?;
        let target = scanned_at(&state, &auth, t).await?.ok_or_else(missing)?;
        let side = |(a, c): &(Located, Vec<ComponentView>)| {
            delta_side(&a.wire_path(), &a.format, &a.sha256, c)
        };
        Ok::<_, XrayError>(
            Json(json!({
                "source_artifact": side(&source),
                "target_artifact": side(&target),
            }))
            .into_response(),
        )
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn comp(short: &str, ty: &str, root: bool) -> ComponentView {
        ComponentView {
            component_id: format!("{ty}://{short}"),
            short_id: short.into(),
            pkg_type: ty.into(),
            licenses: vec![],
            is_root: root,
            path: None,
        }
    }

    #[test]
    fn delta_errors_quote_both_paths_once() {
        assert_eq!(
            delta_error("default/r/a.tgz", "default/r/b.tgz"),
            "Artifacts 'default/r/a.tgz and default/r/b.tgz' don't exist or aren't indexed in Xray"
        );
        assert_eq!(
            delta_error("", ""),
            "Artifacts ' and ' don't exist or aren't indexed in Xray"
        );
    }

    #[test]
    fn a_leaf_package_has_no_components() {
        let sha = "b".repeat(64);
        let d = graph_doc(
            "default/r/lodash/-/lodash-4.17.15.tgz",
            "npm",
            &sha,
            &[comp("lodash:4.17.15", "npm", true)],
        );
        assert_eq!(
            d,
            json!({"artifact": {
                "name": "lodash-4.17.15.tgz",
                "path": "default/r/lodash/-/lodash-4.17.15.tgz",
                "pkg_type": "Npm",
                "sha256": sha,
                "component_id": "lodash:4.17.15",
            }})
        );
    }

    #[test]
    fn dependencies_are_nested_under_the_artifact() {
        let d = graph_doc(
            "default/g/a.zip",
            "generic",
            "c",
            &[
                comp("a.zip", "generic", true),
                comp("lodash:4.17.15", "npm", false),
            ],
        );
        assert_eq!(d["artifact"]["pkg_type"], "Generic");
        assert_eq!(
            d["components"],
            json!([{
                "component_name": "lodash:4.17.15",
                "component_id": "lodash:4.17.15",
                "package_type": "Npm",
                "components": [],
            }])
        );
    }

    #[test]
    fn sbom_components_nest_along_their_chain() {
        let with = |short: &str, path: &str| ComponentView {
            path: Some(path.to_string()),
            ..comp(short, "npm", false)
        };
        let d = graph_doc(
            "default/g/s/v.cdx.json",
            "generic",
            "c",
            &[
                comp("v.cdx.json", "generic", true),
                with(
                    "minimist:1.2.0",
                    "/app:1/npm:/minimist:1.2.0/minimist:1.2.0",
                ),
                with(
                    "lodash:4.17.15",
                    "/app:1/npm:/minimist:1.2.0/lodash:4.17.15/lodash:4.17.15",
                ),
                with("a:1", "x.tgz"),
            ],
        );
        let c = d["components"].as_array().unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0]["component_id"], "minimist:1.2.0");
        assert_eq!(c[0]["components"][0]["component_id"], "lodash:4.17.15");
        assert_eq!(c[0]["components"][0]["components"], json!([]));
        assert_eq!(c[1]["component_id"], "a:1");
    }

    #[test]
    fn image_layers_list_os_packages_with_cpes_and_models_by_file() {
        let sha = "a".repeat(64);
        let d = graph_doc(
            "default/d/alpine/3.10/manifest.json",
            "docker",
            "c",
            &[
                comp("alpine:3.10", "docker", true),
                comp("3.10:busybox:1.30.1-r5", "alpine", false),
                ComponentView {
                    component_id: format!("model://pickle:model.pkl:{sha}"),
                    short_id: format!("pickle:model.pkl:{sha}"),
                    pkg_type: "mlmodel".into(),
                    licenses: vec![],
                    is_root: false,
                    path: None,
                },
            ],
        );
        assert_eq!(d["artifact"]["pkg_type"], "Docker");
        assert_eq!(d["artifact"]["component_id"], "alpine:3.10");
        assert_eq!(d["artifact"]["name"], "manifest.json");
        let c = &d["components"];
        assert_eq!(c[0]["package_type"], "Alpine");
        assert_eq!(c[0]["component_id"], "3.10:busybox:1.30.1-r5");
        assert_eq!(
            c[0]["cpes"],
            json!(["cpe:2.3:a:busybox:busybox:1.30.1-r5:*:*:*:*:*:*:*"])
        );
        assert_eq!(c[1]["package_type"], "Model");
        assert_eq!(c[1]["component_name"], "model.pkl");
        assert_eq!(c[1]["component_id"], format!("pickle:model.pkl:{sha}"));
        assert!(c[1].get("cpes").is_none());
    }

    #[test]
    fn delta_sides_carry_cpes_and_fall_back_to_the_file_name() {
        let d = delta_side("default/r/x.bin", "generic", "d", &[]);
        assert_eq!(d["component_id"], "x.bin");
        assert_eq!(d["cpes"], json!([]));
        assert_eq!(d["name"], "x.bin");
    }

    #[test]
    fn missing_fields_read_as_empty() {
        let b = parse_object(br#"{"path":3,"x":" a "}"#, BodyError::Json).unwrap();
        assert_eq!(field(&b, "path"), "");
        assert_eq!(field(&b, "x"), "a");
        assert_eq!(field(&b, "nope"), "");
    }
}
