//! Artifactory security API: users, groups and v2 permission targets
//! (PLAN 1.6, REQ-SECURITY-007..025).
//!
//! - `/artifactory/api/security/users[/<name>]` ([`users`]);
//! - `/artifactory/api/security/groups[/<name>]` ([`groups`]);
//! - `/artifactory/api/v2/security/permissions[/<name>]` ([`permissions`]);
//! - `/artifactory/api/security/apiKey`, refused ([`api_keys`]);
//! - `/access/api/v2/users[/<name>[/groups]]`, the Access v2 user API
//!   ([`access_users`]).
//!
//! Both are adapters over the fork's own user and group handlers
//! (`api::handlers::{users,groups}`): creating, updating and deleting a
//! principal goes through them, so password policy, token-cache
//! invalidation, events and audit apply unchanged. The Artifactory fields the
//! fork has no column for (`profileUpdatable`, `disableUIAccess`,
//! `internalPasswordDisabled`, a group's `autoJoin` and `adminPrivileges`)
//! live in `compat_user_config` / `compat_group_config`. Every endpoint is
//! admin-only (REQ-SECURITY-005).

use arsenal_store::StorePool;
use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::error::AppError;

use super::error::ArtifactoryError;

pub mod access_users;
pub mod api_keys;
pub mod groups;
pub mod path_grants;
pub mod permissions;
pub mod users;

pub(crate) type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// The security routes, mounted by [`super::router`].
pub fn routes() -> Router<SharedState> {
    access_users::routes()
        .route("/artifactory/api/security/users", get(users::list))
        .route(
            "/artifactory/api/security/users/{name}",
            get(users::get_one)
                .put(users::create_or_replace)
                .post(users::update)
                .delete(users::delete),
        )
        .route(
            "/artifactory/api/security/apiKey",
            get(api_keys::get_key)
                .post(api_keys::refuse)
                .put(api_keys::refuse)
                .delete(api_keys::refuse),
        )
        .route("/artifactory/api/security/groups", get(groups::list))
        .route(
            "/artifactory/api/security/groups/{name}",
            get(groups::get_one)
                .put(groups::create_or_replace)
                .post(groups::update)
                .delete(groups::delete),
        )
        .route(
            "/artifactory/api/v2/security/permissions",
            get(permissions::list),
        )
        .route(
            "/artifactory/api/v2/security/permissions/{name}",
            get(permissions::get_one)
                .put(permissions::create_or_replace)
                .post(permissions::create)
                .delete(permissions::delete),
        )
        .route(
            "/artifactory/api/v2/security/permissions/users/{user}",
            get(permissions::user_view),
        )
        .route(
            "/artifactory/api/v2/security/permissions/groups/{group}",
            get(permissions::group_view),
        )
}

/// Realm of a principal managed by the fork itself.
pub const INTERNAL_REALM: &str = "internal";

/// The request body as a JSON object; anything else is a `400`.
pub(crate) fn parse_object(body: &[u8]) -> ApiResult<Map<String, Value>> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(ArtifactoryError::bad_request(
            "The request body must be a JSON object",
        )),
        Err(e) => Err(ArtifactoryError::bad_request(format!(
            "Malformed JSON: {e}"
        ))),
    }
}

/// An optional boolean field; a present non-boolean is a `400`.
pub(crate) fn opt_bool(body: &Map<String, Value>, field: &str) -> ApiResult<Option<bool>> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(ArtifactoryError::bad_request(format!(
            "'{field}' must be a boolean"
        ))),
    }
}

/// An optional string field; a present non-string is a `400`.
pub(crate) fn opt_str<'a>(body: &'a Map<String, Value>, field: &str) -> ApiResult<Option<&'a str>> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(ArtifactoryError::bad_request(format!(
            "'{field}' must be a string"
        ))),
    }
}

/// An optional array of names (`groups`, `userNames`); a present value that
/// is not an array of strings is a `400`.
pub(crate) fn opt_names(body: &Map<String, Value>, field: &str) -> ApiResult<Option<Vec<String>>> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str().map(str::to_string).ok_or_else(|| {
                    ArtifactoryError::bad_request(format!("'{field}' must be an array of names"))
                })
            })
            .collect::<ApiResult<Vec<_>>>()
            .map(Some),
        Some(_) => Err(ArtifactoryError::bad_request(format!(
            "'{field}' must be an array of names"
        ))),
    }
}

/// `200` with a `text/plain` confirmation, as the original answers deletes.
pub(crate) fn text_ok(status: StatusCode, message: String) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"))],
        message,
    )
        .into_response()
}

pub(crate) fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    AppError::Database(e.to_string()).into()
}

/// Resolve names to ids in `table` (`users.username` / `groups.name`).
/// Every name must exist: the first unknown one is a `400`, before anything
/// is written.
async fn ids_by_name(
    db: &StorePool,
    names: &[String],
    query: &'static str,
    kind: &str,
) -> ApiResult<Vec<Uuid>> {
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        let id: Option<Uuid> = arsenal_store::query_scalar(query)
            .bind(name)
            .fetch_optional(db)
            .await
            .map_err(db_err)?;
        let id = id.ok_or_else(|| {
            ArtifactoryError::bad_request(format!("{kind} '{name}' does not exist"))
        })?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

pub(crate) async fn group_ids(db: &StorePool, names: &[String]) -> ApiResult<Vec<Uuid>> {
    ids_by_name(db, names, "SELECT id FROM groups WHERE name = $1", "Group").await
}

pub(crate) async fn user_ids(db: &StorePool, names: &[String]) -> ApiResult<Vec<Uuid>> {
    ids_by_name(
        db,
        names,
        "SELECT id FROM users WHERE username = $1",
        "User",
    )
    .await
}

/// Add memberships (idempotent). Groups whose membership an identity
/// provider manages are skipped, as the native member API refuses them.
pub(crate) async fn add_memberships(state: &SharedState, pairs: &[(Uuid, Uuid)]) -> ApiResult<()> {
    for &(user_id, group_id) in pairs {
        arsenal_store::query(
            "INSERT INTO user_group_members (user_id, group_id) \
             SELECT $1, g.id FROM groups g WHERE g.id = $2 AND g.external_source IS NULL \
             ON CONFLICT DO NOTHING",
        )
        .bind(user_id)
        .bind(group_id)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    }
    state.permission_service.invalidate_cache();
    Ok(())
}

/// Make `group_ids` the user's exact set of internal groups
/// (REQ-SECURITY-011: `[]` leaves every group, autoJoin ones included).
pub(crate) async fn replace_user_groups(
    state: &SharedState,
    user_id: Uuid,
    group_ids: &[Uuid],
) -> ApiResult<()> {
    arsenal_store::query(
        "DELETE FROM user_group_members m USING groups g \
         WHERE m.group_id = g.id AND m.user_id = $1 AND g.external_source IS NULL \
           AND NOT (g.id = ANY($2))",
    )
    .bind(user_id)
    .bind(group_ids)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    let pairs: Vec<_> = group_ids.iter().map(|g| (user_id, *g)).collect();
    add_memberships(state, &pairs).await
}

/// `<base>/api/security/<kind>/<name>`, the `uri` of a list entry.
pub(crate) fn security_uri(base: &str, kind: &str, name: &str) -> String {
    format!(
        "{base}/api/security/{kind}/{}",
        urlencoding::encode(name).into_owned()
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn parse_object_accepts_objects_only() {
        assert!(parse_object(br#"{"a":1}"#).is_ok());
        for body in [&b"[1]"[..], b"\"x\"", b"{", b""] {
            let err = parse_object(body).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn typed_field_getters() {
        let b = obj(json!({"t": true, "s": "x", "n": ["a", "b"], "z": null, "bad": 1}));
        assert_eq!(opt_bool(&b, "t").unwrap(), Some(true));
        assert_eq!(opt_bool(&b, "missing").unwrap(), None);
        assert_eq!(opt_bool(&b, "z").unwrap(), None);
        assert!(opt_bool(&b, "bad").is_err());
        assert_eq!(opt_str(&b, "s").unwrap(), Some("x"));
        assert!(opt_str(&b, "bad").is_err());
        assert_eq!(
            opt_names(&b, "n").unwrap(),
            Some(vec!["a".to_string(), "b".to_string()])
        );
        assert_eq!(opt_names(&b, "missing").unwrap(), None);
        assert!(opt_names(&b, "bad").is_err());
        assert!(opt_names(&obj(json!({"n": [1]})), "n").is_err());
    }

    #[test]
    fn uris_encode_the_name() {
        assert_eq!(
            security_uri("http://h/artifactory", "users", "a b"),
            "http://h/artifactory/api/security/users/a%20b"
        );
    }

    #[tokio::test]
    async fn text_ok_is_plain_text() {
        let resp = text_ok(StatusCode::OK, "done".into());
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/plain");
    }
}
