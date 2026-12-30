//! Plan task 7.2 (REQ-ACCESS-132): the Access swagger listing, the error
//! controller and the Dependabot flag.
//!
//! - `GET /access/api/swagger.json` / `swagger.yaml`: a Swagger 2.0 listing
//!   of the Access routes the layer serves ([`LISTED`]). Any other suffix,
//!   `GET /access/api/error`, and every other single-segment
//!   `/access/api/<name>`, answer `404 NOT_FOUND` in the Access envelope
//!   (axum cannot match `swagger.{type}` inside one segment, so the handler
//!   takes the whole segment).
//! - `GET /access/api/v1/github/dependabot/config`: `{"enable": <bool>}`,
//!   `false` until set. `PUT` takes a JSON object with a boolean `enable`,
//!   stores it in `system_settings` ([`DEPENDABOT_KEY`]) and answers it.
//!   Both are admin only.

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::AccessError;

use super::common::require_admin;
use super::system::ACCESS_VERSION;

/// The `system_settings` key of the Dependabot flag.
pub const DEPENDABOT_KEY: &str = "compat.access.dependabot";

const DEPENDABOT_PATH: &str = "/access/api/v1/github/dependabot/config";

/// The routes the swagger listing names: `(path below /access, methods)`.
pub const LISTED: &[(&str, &[&str])] = &[
    ("/api/v1/system/ping", &["get"]),
    ("/api/v1/system/version", &["get"]),
    ("/api/v1/system/liveness", &["get"]),
    ("/api/v1/system/readiness", &["get"]),
    ("/api/v1/system/service_id", &["get"]),
    ("/api/v1/cert/root", &["get"]),
    ("/api/v1/cert/ca", &["get"]),
    ("/api/v1/cert/trusted", &["get"]),
    ("/api/v1/cert/trusted/{fileName}", &["delete"]),
    ("/api/v1/tokens", &["get", "post"]),
    ("/api/v1/tokens/{id}", &["get", "delete"]),
    ("/api/v1/projects", &["get", "post"]),
    ("/api/v1/projects/{projectKey}", &["get", "put", "delete"]),
    ("/api/v1/environments", &["get", "post"]),
    ("/api/v1/config/token/default_expiry", &["get", "put"]),
    ("/api/v1/github/dependabot/config", &["get", "put"]),
    ("/api/v2/users", &["get", "post"]),
    ("/api/v2/users/{username}", &["get", "patch", "delete"]),
    ("/api/v2/groups", &["get", "post"]),
    ("/api/v2/groups/{name}", &["get", "patch", "delete"]),
    ("/api/v2/permissions", &["get", "post"]),
    ("/api/v2/permissions/{name}", &["get", "put", "delete"]),
    ("/api/v1/scim/v2/Users", &["get", "post"]),
    ("/api/v1/scim/v2/Groups", &["get", "post"]),
];

/// The routes of plan task 7.2 (swagger, error controller, Dependabot).
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/access/api/{name}", get(single_segment))
        .route(DEPENDABOT_PATH, get(get_dependabot).put(put_dependabot))
}

/// The Swagger 2.0 document.
pub fn swagger_doc() -> Value {
    let mut paths = Map::new();
    for (path, methods) in LISTED {
        let mut ops = Map::new();
        for m in *methods {
            ops.insert(
                (*m).to_owned(),
                json!({
                    "operationId": operation_id(m, path),
                    "produces": ["application/json"],
                    "responses": {"200": {"description": "successful operation"}},
                }),
            );
        }
        paths.insert((*path).to_owned(), Value::Object(ops));
    }
    json!({
        "swagger": "2.0",
        "info": {"title": "Arsenal Access", "version": ACCESS_VERSION},
        "basePath": "/access",
        "paths": paths,
    })
}

fn operation_id(method: &str, path: &str) -> String {
    let mut id = method.to_owned();
    for part in path.split('/').filter(|p| !p.is_empty() && *p != "api") {
        let part = part.trim_matches(|c| c == '{' || c == '}');
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            id.push(first.to_ascii_uppercase());
            id.extend(chars.filter(|c| c.is_ascii_alphanumeric()));
        }
    }
    id
}

/// The YAML rendering; the version line is written by hand so it carries
/// the double quotes clients look for (`swagger: "2.0"`).
pub fn swagger_yaml() -> Result<String, String> {
    let mut doc = swagger_doc();
    if let Some(obj) = doc.as_object_mut() {
        obj.remove("swagger");
    }
    let rest = serde_yaml::to_string(&doc).map_err(|e| e.to_string())?;
    let rest = rest.strip_prefix("---\n").unwrap_or(&rest);
    Ok(format!("swagger: \"2.0\"\n{rest}"))
}

fn not_found() -> AccessError {
    AccessError::new(StatusCode::NOT_FOUND, "Not Found")
}

async fn single_segment(
    _user: CompatUser,
    Path(name): Path<String>,
) -> Result<Response, AccessError> {
    match name.as_str() {
        "swagger.json" => Ok(Json(swagger_doc()).into_response()),
        "swagger.yaml" => {
            let body = swagger_yaml()
                .map_err(|e| AccessError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
            Ok((
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/yaml")],
                body,
            )
                .into_response())
        }
        _ => Err(not_found()),
    }
}

/// Parse a Dependabot `PUT` body: an object with a boolean `enable`.
pub fn parse_dependabot(body: &Value) -> Result<bool, AccessError> {
    body.as_object()
        .and_then(|o| o.get("enable"))
        .and_then(Value::as_bool)
        .ok_or_else(|| {
            AccessError::new(
                StatusCode::BAD_REQUEST,
                "Body must be a JSON object with a boolean 'enable'",
            )
        })
}

async fn dependabot_flag(db: &StorePool) -> Result<bool, AccessError> {
    let v =
        arsenal_store::query_scalar::<_, Value>("SELECT value FROM system_settings WHERE key = $1")
            .bind(DEPENDABOT_KEY)
            .fetch_optional(db)
            .await
            .map_err(AccessError::internal)?;
    Ok(v.and_then(|v| v.get("enable").and_then(Value::as_bool))
        .unwrap_or(false))
}

async fn get_dependabot(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    Ok(Json(json!({ "enable": dependabot_flag(&state.db).await? })))
}

async fn put_dependabot(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    body: axum::body::Bytes,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    let body: Value = serde_json::from_slice(&body)
        .map_err(|_| AccessError::new(StatusCode::BAD_REQUEST, "Malformed JSON body"))?;
    let enable = parse_dependabot(&body)?;
    let doc = json!({ "enable": enable });
    arsenal_store::query(
        "INSERT INTO system_settings (key, value, updated_by) VALUES ($1, $2, $3) \
         ON CONFLICT (key) DO UPDATE SET value = $2, updated_by = $3, updated_at = NOW()",
    )
    .bind(DEPENDABOT_KEY)
    .bind(&doc)
    .bind(user.user_id)
    .execute(&state.db)
    .await
    .map_err(AccessError::internal)?;
    Ok(Json(doc))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swagger_json_is_2_0_with_paths() {
        let d = swagger_doc();
        assert_eq!(d["swagger"], "2.0");
        assert!(d["paths"]["/api/v1/cert/root"]["get"].is_object());
        assert_eq!(
            d["paths"]["/api/v2/users/{username}"]["patch"]["operationId"],
            "patchV2UsersUsername"
        );
    }

    #[test]
    fn swagger_yaml_carries_the_quoted_version() {
        let y = swagger_yaml().unwrap();
        assert!(y.starts_with("swagger: \"2.0\"\n"), "{y}");
        assert_eq!(y.matches("swagger:").count(), 1);
        assert!(y.contains("basePath: /access"));
        let back: Value = serde_yaml::from_str(&y).unwrap();
        assert_eq!(back["swagger"], "2.0");
    }

    #[test]
    fn dependabot_body_needs_an_object_with_a_boolean() {
        assert!(parse_dependabot(&json!({"enable": true})).unwrap());
        assert!(!parse_dependabot(&json!({"enable": false})).unwrap());
        for bad in [
            json!([true]),
            json!({"enable": "yes"}),
            json!({}),
            json!(true),
        ] {
            assert_eq!(
                parse_dependabot(&bad).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn not_found_is_the_access_envelope() {
        assert_eq!(not_found().body()["errors"][0]["code"], "NOT_FOUND");
    }
}
