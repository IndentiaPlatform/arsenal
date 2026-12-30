//! Access v2 users: `/access/api/v2/users[/<name>[/groups]]` (REQ-TF-006,
//! 009, 023).
//!
//! Artifactory 7.84.3 and later manage users through Access, and the
//! terraform provider switches to this API by version. It is the same user
//! model as `/artifactory/api/security/users` ([`super::users`]) with
//! snake_case keys and `username` in place of `name`, so every write is
//! translated to that module's Artifactory-keyed body and goes through the
//! same create/update path (password policy, token invalidation, autoJoin).
//!
//! - `POST /users` creates (`201` + the user document); a taken name is `409`.
//! - `GET /users` lists `{users:[{username,uri,realm,status}]}`;
//!   `GET /users/<name>` returns the document, `404` when unknown.
//! - `PATCH /users/<name>` updates the given fields (`200` + document).
//! - `DELETE /users/<name>` answers `204`.
//! - `PATCH /users/<name>/groups` `{add:[..],remove:[..]}` changes the
//!   user's internal group memberships (`200` + `{username, groups}`).
//!
//! Every endpoint is admin-only and answers errors in the Access envelope.

use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, patch},
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::access::common::{IdentityReader, PageQuery};
use crate::compat::auth::CompatAdmin;
use crate::compat::error::{AccessError, ArtifactoryError};
use crate::compat::repos::handlers::artifactory_base;

use super::users::{
    apply_update, create_from, delete_named, find_user, group_names_of, realm_of, unknown_user,
    Flags, UserRow,
};
use super::{db_err, group_ids, opt_names, parse_object, replace_user_groups};

type AccessResult<T> = std::result::Result<T, AccessError>;

pub const USERS_ENDPOINT: &str = "/access/api/v2/users";

/// The Access v2 user routes, mounted by [`super::routes`].
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(USERS_ENDPOINT, get(list).post(create))
        .route(
            "/access/api/v2/users/{name}",
            get(get_one).patch(update).delete(delete),
        )
        .route("/access/api/v2/users/{name}/groups", patch(change_groups))
}

/// Access body key → Artifactory body key, for every field both share.
const KEY_MAP: [(&str, &str); 7] = [
    ("email", "email"),
    ("password", "password"),
    ("admin", "admin"),
    ("groups", "groups"),
    ("profile_updatable", "profileUpdatable"),
    ("disable_ui_access", "disableUIAccess"),
    ("internal_password_disabled", "internalPasswordDisabled"),
];

/// Translate an Access v2 user body to the Artifactory-keyed body the
/// [`super::users`] create/update path reads. Unknown keys are dropped.
pub fn to_artifactory_body(body: &Map<String, Value>) -> Map<String, Value> {
    KEY_MAP
        .iter()
        .filter_map(|(access, af)| body.get(*access).map(|v| (af.to_string(), v.clone())))
        .collect()
}

/// The Access v2 user document. Never carries the password.
pub fn access_document(row: &UserRow, groups: &[String]) -> Value {
    let flags = Flags::of(row);
    let mut doc = json!({
        "username": row.username,
        "email": row.email,
        "admin": row.is_admin,
        "profile_updatable": flags.profile_updatable,
        "disable_ui_access": flags.disable_ui_access,
        "internal_password_disabled": flags.internal_password_disabled,
        "realm": realm_of(&row.auth_provider),
        "status": "enabled",
        "groups": groups,
    });
    if let Some(at) = row.last_login_at {
        doc["last_logged_in"] = json!(at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    doc
}

/// The list body: `{users:[{username, uri, realm, status}]}`.
pub fn list_body(base: &str, rows: &[(String, String)]) -> Value {
    let users: Vec<Value> = rows
        .iter()
        .map(|(name, provider)| {
            json!({
                "username": name,
                "uri": format!("{base}{USERS_ENDPOINT}/{}", urlencoding::encode(name)),
                "realm": realm_of(provider),
                "status": "enabled",
            })
        })
        .collect();
    json!({ "users": users })
}

/// The `{add, remove}` group names of a `PATCH .../groups` body.
pub fn parse_group_change(body: &Map<String, Value>) -> AccessResult<(Vec<String>, Vec<String>)> {
    let add = opt_names(body, "add")?.unwrap_or_default();
    let remove = opt_names(body, "remove")?.unwrap_or_default();
    Ok((add, remove))
}

/// `current` with `add` joined and `remove` left; `remove` wins.
pub fn changed_groups(current: &[String], add: &[String], remove: &[String]) -> Vec<String> {
    let mut out: Vec<String> = current
        .iter()
        .chain(add)
        .filter(|g| !remove.contains(g))
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

async fn existing(state: &SharedState, name: &str) -> AccessResult<UserRow> {
    Ok(find_user(state, name)
        .await?
        .ok_or_else(|| unknown_user(name))?)
}

async fn document_of(state: &SharedState, name: &str) -> AccessResult<Value> {
    let row = existing(state, name).await?;
    let groups = group_names_of(state, row.id).await?;
    let mut doc = access_document(&row, &groups);
    crate::compat::access::users::decorate(state, row.id, row.is_admin, &mut doc).await?;
    crate::compat::later::auditor::decorate(state, row.id, &mut doc).await?;
    Ok(doc)
}

/// `GET /access/api/v2/users`.
pub async fn list(
    State(state): State<SharedState>,
    IdentityReader(_): IdentityReader,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(paging): Query<PageQuery>,
) -> AccessResult<Json<Value>> {
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT username, auth_provider::text FROM users \
         WHERE NOT is_service_account ORDER BY username",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    // The Access URIs hang off the platform root, not `/artifactory`.
    let base = artifactory_base(&headers, &uri);
    let root = base.strip_suffix("/artifactory").unwrap_or(&base);
    let (rows, cursor) = crate::compat::access::common::page(rows, |r| &r.0, &paging);
    let mut body = list_body(root, &rows);
    if let Some(cursor) = cursor {
        body["cursor"] = json!(cursor);
    }
    Ok(Json(body))
}

/// `POST /access/api/v2/users`.
pub async fn create(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let body = parse_object(&body)?;
    let name = match body.get("username") {
        Some(Value::String(n)) if !n.trim().is_empty() => n.trim().to_string(),
        _ => {
            return Err(ArtifactoryError::bad_request("'username' is required").into());
        }
    };
    if find_user(&state, &name).await?.is_some() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("User '{name}' already exists"),
        ));
    }
    crate::compat::later::auditor::check_body(&body)?;
    create_from(&state, &auth, name.clone(), &to_artifactory_body(&body)).await?;
    crate::compat::later::auditor::apply(&state, &name, &body).await?;
    let doc = document_of(&state, &name).await?;
    Ok((StatusCode::CREATED, Json(doc)).into_response())
}

/// `GET /access/api/v2/users/<name>`.
pub async fn get_one(
    State(state): State<SharedState>,
    IdentityReader(_): IdentityReader,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    Ok(Json(document_of(&state, &name).await?))
}

/// `PATCH /access/api/v2/users/<name>`.
pub async fn update(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let body = parse_object(&body)?;
    let row = existing(&state, &name).await?;
    crate::compat::later::auditor::check_body(&body)?;
    apply_update(
        &state,
        &auth,
        &row,
        &to_artifactory_body(&body),
        Flags::of(&row),
    )
    .await?;
    crate::compat::later::auditor::apply(&state, &name, &body).await?;
    Ok(Json(document_of(&state, &name).await?))
}

/// `DELETE /access/api/v2/users/<name>`.
pub async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<StatusCode> {
    delete_named(&state, auth, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PATCH /access/api/v2/users/<name>/groups`.
pub async fn change_groups(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let (add, remove) = parse_group_change(&parse_object(&body)?)?;
    let row = existing(&state, &name).await?;
    let current = group_names_of(&state, row.id).await?;
    let wanted = changed_groups(&current, &add, &remove);
    let ids = group_ids(&state.db, &wanted).await?;
    replace_user_groups(&state, row.id, &ids).await?;
    let groups = group_names_of(&state, row.id).await?;
    Ok(Json(json!({ "username": row.username, "groups": groups })))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn row() -> UserRow {
        UserRow {
            id: Uuid::nil(),
            username: "alice".into(),
            email: "alice@example.com".into(),
            is_admin: true,
            auth_provider: "local".into(),
            password_hash: Some("$argon2id$secret-hash".into()),
            last_login_at: None,
            profile_updatable: Some(false),
            disable_ui_access: None,
            internal_password_disabled: None,
        }
    }

    #[test]
    fn body_translates_snake_case_keys_and_drops_the_rest() {
        let body = parse_object(
            br#"{"username":"alice","email":"a@b.com","password":"pw","admin":false,
                "profile_updatable":true,"disable_ui_access":true,
                "internal_password_disabled":false,"groups":["g"],"status":"enabled"}"#,
        )
        .unwrap();
        let af = to_artifactory_body(&body);
        assert_eq!(af["email"], "a@b.com");
        assert_eq!(af["password"], "pw");
        assert_eq!(af["admin"], false);
        assert_eq!(af["profileUpdatable"], true);
        assert_eq!(af["disableUIAccess"], true);
        assert_eq!(af["internalPasswordDisabled"], false);
        assert_eq!(af["groups"], json!(["g"]));
        assert!(!af.contains_key("username"));
        assert!(!af.contains_key("status"));
        assert_eq!(af.len(), 7);
        assert!(to_artifactory_body(&Map::new()).is_empty());
    }

    #[test]
    fn document_uses_access_keys_and_hides_the_password() {
        let doc = access_document(&row(), &["readers".to_string()]);
        assert_eq!(doc["username"], "alice");
        assert_eq!(doc["admin"], true);
        assert_eq!(doc["profile_updatable"], false);
        assert_eq!(doc["disable_ui_access"], false);
        assert_eq!(doc["internal_password_disabled"], false);
        assert_eq!(doc["realm"], "internal");
        assert_eq!(doc["status"], "enabled");
        assert_eq!(doc["groups"], json!(["readers"]));
        assert!(doc.get("password").is_none());
        assert!(!doc.to_string().contains("secret-hash"));
        assert!(doc.get("last_logged_in").is_none());

        let mut r = row();
        r.last_login_at = Some(chrono::DateTime::from_timestamp(0, 0).unwrap());
        assert_eq!(
            access_document(&r, &[])["last_logged_in"],
            "1970-01-01T00:00:00.000Z"
        );
    }

    #[test]
    fn list_entries() {
        let v = list_body("http://h", &[("a b".into(), "saml".into())]);
        assert_eq!(
            v,
            json!({"users": [{
                "username": "a b",
                "uri": "http://h/access/api/v2/users/a%20b",
                "realm": "saml",
                "status": "enabled",
            }]})
        );
    }

    #[test]
    fn group_change_parsing_and_merge() {
        let body = parse_object(br#"{"add":["b","c"],"remove":["a"]}"#).unwrap();
        let (add, remove) = parse_group_change(&body).unwrap();
        assert_eq!(add, ["b", "c"]);
        assert_eq!(remove, ["a"]);
        let current = vec!["a".to_string(), "c".to_string()];
        assert_eq!(changed_groups(&current, &add, &remove), ["b", "c"]);
        assert_eq!(
            changed_groups(&current, &["a".into()], &["a".into()]),
            ["c"],
            "remove wins over add"
        );
        let empty = parse_group_change(&Map::new()).unwrap();
        assert!(empty.0.is_empty() && empty.1.is_empty());
        let bad = parse_object(br#"{"add":"g"}"#).unwrap();
        let err = parse_group_change(&bad).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(err.body()["errors"][0]["code"], "BAD_REQUEST");
    }
}
