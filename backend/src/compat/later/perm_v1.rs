//! Classic (v1) permission targets (REQ-LATER-MISC-015, 033; plan task 3.9).
//!
//! - `PUT /artifactory/api/security/permissions/<n>` with
//!   `{name, includesPattern, excludesPattern, repositories, principals:{users, groups}}`
//!   creates or replaces the target (`201`, empty body);
//! - `GET <n>` answers the v1 shape with defaults `includesPattern:"**"`,
//!   `excludesPattern:""` and single-letter actions;
//! - `GET /artifactory/api/security/permissions` lists `[{name, uri}]`, the
//!   `uri` naming this v1 path;
//! - `DELETE <n>` answers `200` text "Successfully deleted permission Target
//!   '<n>'"; unknown targets are `404`.
//!
//! There is one store: a v1 target is the `repo` section of the v2 target of
//! the same name (`compat/security/permissions.rs`), so validation, grant
//! enforcement and the built-ins (`Anything`, `Any Remote`, seeded by
//! migration 1203 without principals) are shared. A v1 replace keeps the
//! `build` / `releaseBundle` sections a v2 write gave the target.

use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::handlers::artifactory_base;
use crate::compat::security::{db_err, parse_object, permissions, text_ok, ApiResult};

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/security/permissions", get(list_handler))
        .route(
            "/artifactory/api/security/permissions/{name}",
            get(get_handler).put(put_handler).delete(delete_handler),
        )
}

/// The v1 letter of a canonical v2 action.
pub fn action_letter(action: &str) -> &str {
    match action {
        "read" => "r",
        "write" => "w",
        "annotate" => "n",
        "delete" => "d",
        "manage" => "m",
        "managedXrayMeta" => "mxm",
        "distribute" => "x",
        other => other,
    }
}

/// A v1 pattern field (`"a/**,b/**"`) as a v2 pattern list.
fn patterns(value: Option<&Value>) -> Result<Option<Vec<Value>>, ArtifactoryError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(
            s.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| json!(p))
                .collect(),
        )),
        Some(Value::Array(a)) => Ok(Some(a.clone())),
        Some(_) => Err(ArtifactoryError::bad_request(
            "'includesPattern' / 'excludesPattern' must be a string",
        )),
    }
}

/// The v2 body for a v1 body `v1`; `stored` is the target's current v2
/// document, whose non-`repo` sections are kept.
pub fn to_v2(
    name: &str,
    v1: &Map<String, Value>,
    stored: Option<&Value>,
) -> Result<Value, ArtifactoryError> {
    let mut repo = Map::new();
    repo.insert(
        "repositories".into(),
        v1.get("repositories").cloned().unwrap_or_else(|| json!([])),
    );
    if let Some(p) = patterns(v1.get("includesPattern"))? {
        repo.insert("include-patterns".into(), Value::Array(p));
    }
    if let Some(p) = patterns(v1.get("excludesPattern"))? {
        repo.insert("exclude-patterns".into(), Value::Array(p));
    }
    let actions = match v1.get("principals") {
        None | Some(Value::Null) => json!({}),
        Some(p @ Value::Object(_)) => p.clone(),
        Some(_) => {
            return Err(ArtifactoryError::bad_request(
                "'principals' must be an object",
            ))
        }
    };
    repo.insert("actions".into(), actions);
    let mut doc = Map::new();
    doc.insert(
        "name".into(),
        v1.get("name").cloned().unwrap_or_else(|| json!(name)),
    );
    if let Some(Value::Object(s)) = stored {
        for kind in ["build", "releaseBundle"] {
            if let Some(section) = s.get(kind).filter(|v| !v.is_null()) {
                doc.insert(kind.into(), section.clone());
            }
        }
    }
    doc.insert("repo".into(), Value::Object(repo));
    Ok(Value::Object(doc))
}

fn letters(map: Option<&Value>) -> Value {
    let Some(Value::Object(m)) = map else {
        return json!({});
    };
    Value::Object(
        m.iter()
            .map(|(principal, actions)| {
                let given = actions.as_array().cloned().unwrap_or_default();
                let out: Vec<Value> = given
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|a| json!(action_letter(a)))
                    .collect();
                (principal.clone(), Value::Array(out))
            })
            .collect(),
    )
}

fn joined(list: Option<&Value>, default: &str) -> String {
    match list.and_then(Value::as_array) {
        Some(a) if !a.is_empty() => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(","),
        _ => default.to_string(),
    }
}

/// The v1 view of a v2 document (defaults filled in by the v2 store).
pub fn to_v1(v2: &Value) -> Value {
    let repo = v2.get("repo").cloned().unwrap_or_else(|| json!({}));
    let actions = repo.get("actions").cloned().unwrap_or_else(|| json!({}));
    json!({
        "name": v2.get("name").cloned().unwrap_or(Value::Null),
        "includesPattern": joined(repo.get("include-patterns"), "**"),
        "excludesPattern": joined(repo.get("exclude-patterns"), ""),
        "repositories": repo.get("repositories").cloned().unwrap_or_else(|| json!([])),
        "principals": {
            "users": letters(actions.get("users")),
            "groups": letters(actions.get("groups")),
        },
    })
}

/// `<base>/api/security/permissions/<name>`.
pub fn v1_uri(base: &str, name: &str) -> String {
    format!(
        "{base}/api/security/permissions/{}",
        urlencoding::encode(name).into_owned()
    )
}

async fn stored(state: &SharedState, name: &str) -> ApiResult<Option<Value>> {
    arsenal_store::query_scalar("SELECT document FROM compat_permission_targets WHERE name = $1")
        .bind(name)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)
}

async fn list_handler(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Json<Value>> {
    let names: Vec<String> =
        arsenal_store::query_scalar("SELECT name FROM compat_permission_targets ORDER BY name")
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    let base = artifactory_base(&headers, &uri);
    Ok(Json(Value::Array(
        names
            .iter()
            .map(|n| json!({"name": n, "uri": v1_uri(&base, n)}))
            .collect(),
    )))
}

async fn get_handler(
    State(state): State<SharedState>,
    admin: CompatAdmin,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let Json(doc) = permissions::get_one(State(state), admin, Path(name)).await?;
    Ok(Json(to_v1(&doc)))
}

async fn put_handler(
    State(state): State<SharedState>,
    admin: CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let v1 = parse_object(&body)?;
    let current = stored(&state, &name).await?;
    let v2 = to_v2(&name, &v1, current.as_ref())?;
    let body = Bytes::from(serde_json::to_vec(&v2).unwrap_or_default());
    permissions::create_or_replace(
        State(state),
        crate::compat::auth::CompatUser(admin.0),
        Path(name),
        body,
    )
    .await?;
    Ok(StatusCode::CREATED.into_response())
}

async fn delete_handler(
    State(state): State<SharedState>,
    admin: CompatAdmin,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    permissions::delete(State(state), admin, Path(name.clone())).await?;
    Ok(text_ok(
        StatusCode::OK,
        format!("Successfully deleted permission Target '{name}'"),
    ))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::security::permissions::Target;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn v1_body_becomes_a_repo_section() {
        let v2 = to_v2(
            "t",
            &obj(
                json!({"name": "t", "repositories": ["a"], "includesPattern": "x/**, y/**",
                        "principals": {"users": {"u": ["r", "w"]}}}),
            ),
            None,
        )
        .unwrap();
        let t = Target::parse("t", v2.as_object().unwrap()).unwrap();
        let repo = &t.sections["repo"];
        assert_eq!(repo.repositories, ["a"]);
        assert_eq!(repo.include, ["x/**", "y/**"]);
        assert!(repo.exclude.is_empty());
        assert_eq!(repo.users["u"], ["read", "write"]);
        assert!(!t.sections.contains_key("build"));
    }

    #[test]
    fn v1_replace_keeps_other_sections() {
        let stored = json!({"name": "t", "repo": {"repositories": ["old"]},
                            "build": {"repositories": ["artifactory-build-info"]}});
        let v2 = to_v2("t", &obj(json!({"repositories": ["a"]})), Some(&stored)).unwrap();
        assert_eq!(
            v2["build"]["repositories"],
            json!(["artifactory-build-info"])
        );
        assert_eq!(v2["repo"]["repositories"], json!(["a"]));
        assert_eq!(v2["name"], "t");
    }

    #[test]
    fn v1_refusals() {
        assert!(to_v2("t", &obj(json!({"principals": []})), None).is_err());
        assert!(to_v2("t", &obj(json!({"includesPattern": 3})), None).is_err());
    }

    #[test]
    fn v2_document_renders_v1_defaults_and_letters() {
        let t = Target::parse(
            "t",
            json!({"repo": {"repositories": ["a"], "actions": {
                "users": {"u": ["read", "manage"]}, "groups": {"g": ["delete"]}}}})
            .as_object()
            .unwrap(),
        )
        .unwrap();
        let v1 = to_v1(&t.document());
        assert_eq!(
            v1,
            json!({"name": "t", "includesPattern": "**", "excludesPattern": "",
                   "repositories": ["a"],
                   "principals": {"users": {"u": ["r", "m"]}, "groups": {"g": ["d"]}}})
        );
    }

    #[test]
    fn v1_view_joins_patterns() {
        let v1 = to_v1(&json!({"name": "t", "repo": {"repositories": [],
            "include-patterns": ["a/**", "b/**"], "exclude-patterns": ["c"]}}));
        assert_eq!(v1["includesPattern"], "a/**,b/**");
        assert_eq!(v1["excludesPattern"], "c");
        assert_eq!(
            to_v1(&json!({"name": "b"}))["principals"]["users"],
            json!({})
        );
    }

    #[test]
    fn letters_cover_every_action() {
        for a in permissions::ACTIONS {
            assert_eq!(
                permissions::canonical_action(action_letter(a)),
                Some(a),
                "{a}"
            );
        }
        assert_eq!(
            v1_uri("http://h/artifactory", "Any Remote"),
            "http://h/artifactory/api/security/permissions/Any%20Remote"
        );
    }
}
