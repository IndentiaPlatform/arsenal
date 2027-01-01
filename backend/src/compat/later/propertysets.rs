//! Property sets (REQ-LATER-MISC-022, 056; plan task 3.8).
//!
//! - `POST|GET /artifactory/api/propertysets`, `GET|PUT
//!   /artifactory/api/propertysets/<n>`: create (`201 {"info":...}`), list
//!   `[{name, propertiesCount}]`, read the create shape, replace. There is no
//!   REST delete: any other method answers `405`.
//! - `POST /artifactory/ui/propertysets/deletePropertySet
//!   {"propertySetNames":[...]}`: the UI bulk delete. It has no "assigned to
//!   a repository" guard: a deleted set also leaves every repository's
//!   `propertySets` (the field itself round-trips through the repository
//!   configuration, `compat/repos/model.rs` optional fields).
//!
//! Answers use the property-set API's own `{"error"}` / `{"info"}` bodies.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::security::{db_err, ApiResult};

/// The property types a property may have.
pub const PROPERTY_TYPES: [&str; 3] = ["ANY_VALUE", "SINGLE_SELECT", "MULTI_SELECT"];

pub fn routes() -> Router<SharedState> {
    // The UI bulk delete replaced the access wave's write refusal at the R.2
    // merge: it keeps that table's gateway mirror (`/ui/api/v1/ui/...`) and
    // its `OPTIONS` `Allow: POST` (REQ-ACCESS-097).
    let ui_delete = crate::compat::platform::ui::af::af_route(
        Router::new(),
        "/propertysets/deletePropertySet",
        post(delete_handler)
            .options(|| async { (StatusCode::OK, [(axum::http::header::ALLOW, "POST")]) }),
    );
    Router::new()
        .route(
            "/artifactory/api/propertysets",
            get(list_handler).post(create_handler),
        )
        .route(
            "/artifactory/api/propertysets/{name}",
            get(get_handler).put(update_handler),
        )
        .merge(ui_delete)
}

fn answer(status: StatusCode, key: &str, message: String) -> Response {
    (status, Json(json!({ key: message }))).into_response()
}

fn not_found(name: &str) -> Response {
    answer(
        StatusCode::NOT_FOUND,
        "error",
        format!("Property set '{name}' does not exists"),
    )
}

/// The JSON object of a request body, or the `400` answer.
fn object(body: &[u8]) -> Result<Map<String, Value>, Response> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(answer(
            StatusCode::BAD_REQUEST,
            "error",
            "Invalid property set definition".into(),
        )),
    }
}

/// One property in the stored (create) shape.
fn property(v: &Value) -> Result<Value, String> {
    let o = v.as_object().ok_or("A property must be an object")?;
    let name = o
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("Property name is required")?;
    let ptype = match o.get("propertyType") {
        None | Some(Value::Null) => "ANY_VALUE",
        Some(Value::String(t)) => PROPERTY_TYPES
            .into_iter()
            .find(|p| p.eq_ignore_ascii_case(t))
            .ok_or_else(|| format!("Invalid property type '{t}'"))?,
        Some(_) => return Err("Invalid property type".into()),
    };
    let mut values = Vec::new();
    match o.get("predefinedValues") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            for pv in a {
                let value = pv
                    .get("value")
                    .and_then(Value::as_str)
                    .ok_or("A predefined value needs a value")?;
                let default = pv
                    .get("defaultValue")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                values.push(json!({ "value": value, "defaultValue": default }));
            }
        }
        Some(_) => return Err("predefinedValues must be an array".into()),
    }
    Ok(json!({ "name": name, "predefinedValues": values, "propertyType": ptype }))
}

/// The name and the normalised properties of a definition; `path_name`
/// (update) wins over the body's `name`.
pub fn definition(
    body: &Map<String, Value>,
    path_name: Option<&str>,
) -> Result<(String, Vec<Value>), String> {
    let name = path_name
        .map(str::to_string)
        .or_else(|| {
            body.get("name")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .ok_or("Property set name is required")?;
    let props = match body.get("properties") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.iter().map(property).collect::<Result<_, _>>()?,
        Some(_) => return Err("properties must be an array".into()),
    };
    Ok((name, props))
}

/// Status and body of the UI bulk delete for the names `sent`, of which
/// `missing` did not exist: an empty list `200` with no body; the info line
/// names the one set or counts every name sent; a missing name makes it
/// `404` with that name's error next to the info.
pub fn delete_outcome(sent: &[String], missing: &[String]) -> (StatusCode, Option<Value>) {
    if sent.is_empty() {
        return (StatusCode::OK, None);
    }
    let info = match sent {
        [one] => format!("Successfully removed property set '{one}'"),
        _ => format!("Successfully removed {} property sets", sent.len()),
    };
    match missing.first() {
        None => (StatusCode::OK, Some(json!({ "info": info }))),
        Some(m) => (
            StatusCode::NOT_FOUND,
            Some(json!({ "error": format!("Property set '{m}' does not exist."), "info": info })),
        ),
    }
}

async fn list_handler(_: CompatAdmin, State(state): State<SharedState>) -> ApiResult<Response> {
    let rows: Vec<(String, i32)> = arsenal_store::query_as(
        "SELECT name, jsonb_array_length(properties) FROM compat_lt_property_sets \
         ORDER BY created_at, name",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(name, n)| json!({ "name": name, "propertiesCount": n }))
        .collect();
    Ok(Json(list).into_response())
}

async fn load(state: &SharedState, name: &str) -> ApiResult<Option<Value>> {
    arsenal_store::query_scalar("SELECT properties FROM compat_lt_property_sets WHERE name = $1")
        .bind(name)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)
}

async fn get_handler(
    _: CompatAdmin,
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    Ok(match load(&state, &name).await? {
        Some(props) => Json(json!({ "name": name, "properties": props })).into_response(),
        None => not_found(&name),
    })
}

async fn create_handler(
    _: CompatAdmin,
    State(state): State<SharedState>,
    body: Bytes,
) -> ApiResult<Response> {
    let body = match object(&body) {
        Ok(b) => b,
        Err(r) => return Ok(r),
    };
    let (name, props) = match definition(&body, None) {
        Ok(d) => d,
        Err(e) => return Ok(answer(StatusCode::BAD_REQUEST, "error", e)),
    };
    let done = arsenal_store::query(
        "INSERT INTO compat_lt_property_sets (name, properties) VALUES ($1, $2) \
         ON CONFLICT (name) DO NOTHING",
    )
    .bind(&name)
    .bind(Value::Array(props))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(if done.rows_affected() == 0 {
        answer(
            StatusCode::BAD_REQUEST,
            "error",
            format!("Property set '{name}' already exists"),
        )
    } else {
        answer(
            StatusCode::CREATED,
            "info",
            format!("Successfully add property Set '{name}'"),
        )
    })
}

async fn update_handler(
    _: CompatAdmin,
    State(state): State<SharedState>,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let body = match object(&body) {
        Ok(b) => b,
        Err(r) => return Ok(r),
    };
    let (name, props) = match definition(&body, Some(&name)) {
        Ok(d) => d,
        Err(e) => return Ok(answer(StatusCode::BAD_REQUEST, "error", e)),
    };
    let done = arsenal_store::query(
        "UPDATE compat_lt_property_sets SET properties = $2, updated_at = now() WHERE name = $1",
    )
    .bind(&name)
    .bind(Value::Array(props))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(if done.rows_affected() == 0 {
        not_found(&name)
    } else {
        answer(
            StatusCode::OK,
            "info",
            format!("Successfully updated property set '{name}'"),
        )
    })
}

/// Remove the sets `names` from every repository's `propertySets`.
async fn unassign(state: &SharedState, names: &[String]) -> ApiResult<()> {
    arsenal_store::query(
        r#"UPDATE compat_repo_config SET config = json_set(config,'$.propertySets',
    (SELECT json_group_array(e.value) FROM json_each(config->'propertySets') e
     WHERE e.value NOT IN (SELECT value FROM json_each($1)))), updated_at=clock_time()
   WHERE json_type(config,'$.propertySets')='array'
     AND EXISTS (SELECT 1 FROM json_each(config->'propertySets') e JOIN json_each($1) keys ON e.value=keys.value)"#,
    )
    .bind(names)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

async fn delete_handler(
    _: CompatAdmin,
    State(state): State<SharedState>,
    body: Bytes,
) -> ApiResult<Response> {
    let sent: Vec<String> = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.get("propertySetNames").cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let deleted: Vec<String> = arsenal_store::query_scalar(
        "DELETE FROM compat_lt_property_sets WHERE name = ANY($1) RETURNING name",
    )
    .bind(&sent)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    if !deleted.is_empty() {
        unassign(&state, &deleted).await?;
    }
    let missing: Vec<String> = sent
        .iter()
        .filter(|n| !deleted.contains(n))
        .cloned()
        .collect();
    Ok(match delete_outcome(&sent, &missing) {
        (status, Some(body)) => (status, Json(body)).into_response(),
        (status, None) => status.into_response(),
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn definition_normalises_properties_in_order() {
        let (name, props) = definition(
            &obj(json!({"name": "s", "properties": [
                {"name": "color", "propertyType": "single_select",
                 "predefinedValues": [{"value": "red", "defaultValue": true}, {"value": "green"}]},
                {"name": "free"}
            ]})),
            None,
        )
        .unwrap();
        assert_eq!(name, "s");
        assert_eq!(
            Value::Array(props),
            json!([
                {"name": "color", "propertyType": "SINGLE_SELECT", "predefinedValues": [
                    {"value": "red", "defaultValue": true}, {"value": "green", "defaultValue": false}]},
                {"name": "free", "propertyType": "ANY_VALUE", "predefinedValues": []}
            ])
        );
    }

    #[test]
    fn definition_refusals() {
        assert!(definition(&obj(json!({"properties": []})), None).is_err());
        assert!(definition(&obj(json!({"name": " "})), None).is_err());
        assert!(definition(
            &obj(json!({"name": "s", "properties": [{"name": "a", "propertyType": "X"}]})),
            None
        )
        .is_err());
        assert!(definition(&obj(json!({"name": "s", "properties": [{}]})), None).is_err());
        assert!(definition(&obj(json!({"name": "s", "properties": {}})), None).is_err());
        // the path name wins on update, the body may omit it
        let (n, p) = definition(&obj(json!({})), Some("p")).unwrap();
        assert_eq!((n.as_str(), p.len()), ("p", 0));
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn delete_outcomes() {
        assert_eq!(delete_outcome(&[], &[]), (StatusCode::OK, None));
        assert_eq!(
            delete_outcome(&names(&["a"]), &[]),
            (
                StatusCode::OK,
                Some(json!({"info": "Successfully removed property set 'a'"}))
            )
        );
        assert_eq!(
            delete_outcome(&names(&["a"]), &names(&["a"])),
            (
                StatusCode::NOT_FOUND,
                Some(json!({"error": "Property set 'a' does not exist.",
                            "info": "Successfully removed property set 'a'"}))
            )
        );
        assert_eq!(
            delete_outcome(&names(&["b", "a"]), &names(&["a"])),
            (
                StatusCode::NOT_FOUND,
                Some(json!({"error": "Property set 'a' does not exist.",
                            "info": "Successfully removed 2 property sets"}))
            )
        );
        assert_eq!(
            delete_outcome(&names(&["b", "a"]), &[]).1,
            Some(json!({"info": "Successfully removed 2 property sets"}))
        );
    }
}
