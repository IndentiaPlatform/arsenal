//! Access UI identity views (plan task 12.2, REQ-ACCESS-059): users,
//! groups, permissions and roles under `/access/api/ui/...` and the gateway.
//!
//! Reads only, admin only (the UI's identity screens are admin screens),
//! built from the native tables (`users`, `groups`, `user_group_members`,
//! `compat_group_config`) and the Access wave's stores. Where the v1/v2
//! Access route already answers the UI's shape and message (a permission,
//! a role), its handler is registered as is.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::access::common::PageQuery;
use crate::compat::access::roles::{list_roles, RoleScope};
use crate::compat::access::{permissions, roles};
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::AccessError;
use crate::compat::security::groups::{group_document, GroupRow};
use crate::compat::security::users::realm_of;
use crate::error::AppError;

use super::views::ACCESS_UI;
use super::{ui_page, ui_route};

type AccessResult<T> = Result<T, AccessError>;

/// The custom-data key the UI stores its state under; the fork keeps none.
pub const UI_STATE_MISSING: &str = "Couldn't find custom data with key userCustomData";

/// The identity view routes.
pub fn routes() -> Router<SharedState> {
    let views: [(&str, axum::routing::MethodRouter<SharedState>); 14] = [
        ("/users", get(users)),
        ("/users/total_count", get(users_total)),
        ("/users/admins", get(users_admins)),
        ("/users/realms", get(users_realms)),
        ("/users/{name}", get(user_one)),
        ("/user/ui_state", get(ui_state)),
        ("/groups", get(groups)),
        ("/groups/info/admins", get(groups_admins)),
        ("/groups/{name}", get(group_one)),
        ("/permissions", get(permission_names)),
        ("/permissions/users", get(permission_users)),
        ("/permissions/groups", get(permission_groups)),
        ("/permissions/{name}", get(permissions::get_one)),
        ("/roles", get(role_list)),
    ];
    let router = views.into_iter().fold(Router::new(), |r, (p, m)| {
        ui_route(r, &format!("{ACCESS_UI}{p}"), m)
    });
    ui_route(
        router,
        &format!("{ACCESS_UI}/roles/{{name}}"),
        get(roles::get_one),
    )
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

fn not_found(message: String) -> AccessError {
    AccessError::new(StatusCode::NOT_FOUND, message)
}

/// One user as the UI lists it.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct UiUser {
    pub username: String,
    pub auth_provider: String,
    /// Effective admin: the user flag or an `admin_privileges` group.
    pub admin: bool,
    pub is_active: bool,
    pub last_login_at: Option<DateTime<Utc>>,
    pub groups: Vec<String>,
}

/// The UI user document `{username, realm, status, groups, admin, lastLoginTime}`.
pub fn user_doc(u: &UiUser) -> Value {
    json!({
        "username": u.username,
        "realm": realm_of(&u.auth_provider),
        "status": if u.is_active { "enabled" } else { "disabled" },
        "groups": u.groups,
        "admin": u.admin,
        "lastLoginTime": u.last_login_at.map_or(0, |t| t.timestamp_millis()),
    })
}

/// The realms the UI offers: `internal` and every realm a user is in.
pub fn realms_doc(providers: &[String]) -> Value {
    let mut realms: Vec<String> = providers.iter().map(|p| realm_of(p)).collect();
    realms.push("internal".into());
    realms.sort();
    realms.dedup();
    json!({ "realms": realms })
}

/// Every interactive user (service accounts are not identities of the UI),
/// or only `name` when given.
pub(crate) async fn ui_users(state: &SharedState, name: Option<&str>) -> AccessResult<Vec<UiUser>> {
    arsenal_store::query_as::<_, UiUser>(
        "SELECT u.username, u.auth_provider::text AS auth_provider, \
           (u.is_admin OR EXISTS (SELECT 1 FROM user_group_members m \
              JOIN compat_group_config c ON c.group_id = m.group_id \
              WHERE m.user_id = u.id AND c.admin_privileges)) AS admin, \
           u.is_active, u.last_login_at, \
           ARRAY(SELECT g.name::text FROM user_group_members m JOIN groups g ON g.id = m.group_id \
                 WHERE m.user_id = u.id ORDER BY g.name) AS groups \
         FROM users u WHERE NOT u.is_service_account AND ($1::text IS NULL OR u.username = $1) \
         ORDER BY u.username",
    )
    .bind(name)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

async fn users(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Query(paging): Query<PageQuery>,
) -> AccessResult<Json<Value>> {
    let (rows, cursor) = ui_page(ui_users(&state, None).await?, |u| &u.username, &paging);
    let users: Vec<Value> = rows.iter().map(user_doc).collect();
    Ok(Json(json!({ "users": users, "cursor": cursor })))
}

async fn users_total(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let n: i64 =
        arsenal_store::query_scalar("SELECT COUNT(*) FROM users WHERE NOT is_service_account")
            .fetch_one(&state.db)
            .await
            .map_err(db_err)?;
    Ok(Json(json!({ "total_count": n })))
}

async fn users_admins(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let names: Vec<String> = ui_users(&state, None)
        .await?
        .into_iter()
        .filter(|u| u.admin)
        .map(|u| u.username)
        .collect();
    Ok(Json(json!(names)))
}

async fn users_realms(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let providers: Vec<String> = arsenal_store::query_scalar(
        "SELECT DISTINCT auth_provider::text FROM users WHERE NOT is_service_account",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(realms_doc(&providers)))
}

async fn user_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    ui_users(&state, Some(&name))
        .await?
        .first()
        .map(|u| Json(user_doc(u)))
        .ok_or_else(|| not_found(format!("User not found: {name}")))
}

/// The UI's per-user custom data: the fork stores none, so every user's
/// read is the original's "nothing stored yet" answer.
async fn ui_state(CompatUser(_): CompatUser) -> AccessError {
    not_found(UI_STATE_MISSING.into())
}

/// The UI group document: the Artifactory one plus `external`.
pub fn ui_group_doc(row: &GroupRow) -> Value {
    let mut doc = group_document(row, None);
    doc["external"] = json!(row.external_source.is_some());
    doc
}

pub(crate) async fn ui_groups(
    state: &SharedState,
    name: Option<&str>,
) -> AccessResult<Vec<GroupRow>> {
    arsenal_store::query_as::<_, GroupRow>(
        "SELECT g.id, g.name, g.description, g.external_source, c.auto_join, c.admin_privileges \
         FROM groups g LEFT JOIN compat_group_config c ON c.group_id = g.id \
         WHERE ($1::text IS NULL OR g.name = $1) ORDER BY g.name",
    )
    .bind(name)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

async fn groups(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Query(paging): Query<PageQuery>,
) -> AccessResult<Json<Value>> {
    let (rows, cursor) = ui_page(ui_groups(&state, None).await?, |g| &g.name, &paging);
    let groups: Vec<Value> = rows.iter().map(ui_group_doc).collect();
    Ok(Json(json!({ "groups": groups, "cursor": cursor })))
}

async fn groups_admins(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let names: Vec<String> = ui_groups(&state, None)
        .await?
        .into_iter()
        .filter(|g| g.admin_privileges.unwrap_or(false))
        .map(|g| g.name)
        .collect();
    Ok(Json(json!(names)))
}

async fn group_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    ui_groups(&state, Some(&name))
        .await?
        .first()
        .map(|g| Json(ui_group_doc(g)))
        .ok_or_else(|| not_found("Group not found".into()))
}

async fn permission_names(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Query(paging): Query<PageQuery>,
) -> AccessResult<Json<Value>> {
    let names: Vec<String> =
        arsenal_store::query_scalar("SELECT name FROM compat_permission_targets")
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    let (names, cursor) = ui_page(names, |n| n.as_str(), &paging);
    let permissions: Vec<Value> = names.iter().map(|n| json!({ "name": n })).collect();
    Ok(Json(
        json!({ "permissions": permissions, "cursor": cursor }),
    ))
}

/// A principal the permission editor offers: `{name, admin}`.
pub fn principal_doc(name: &str, admin: bool) -> Value {
    json!({ "name": name, "admin": admin })
}

async fn permission_users(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let users = ui_users(&state, None).await?;
    Ok(Json(Value::Array(
        users
            .iter()
            .map(|u| principal_doc(&u.username, u.admin))
            .collect(),
    )))
}

async fn permission_groups(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let groups = ui_groups(&state, None).await?;
    Ok(Json(Value::Array(
        groups
            .iter()
            .map(|g| principal_doc(&g.name, g.admin_privileges.unwrap_or(false)))
            .collect(),
    )))
}

async fn role_list(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let roles = list_roles(&state.db, RoleScope::Global).await?;
    let roles: Vec<Value> = roles.iter().map(roles::Role::document).collect();
    Ok(Json(json!({ "roles": roles })))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn user(admin: bool, active: bool) -> UiUser {
        UiUser {
            username: "u1".into(),
            auth_provider: "local".into(),
            admin,
            is_active: active,
            last_login_at: None,
            groups: vec!["readers".into()],
        }
    }

    #[test]
    fn user_doc_has_the_ui_fields() {
        let doc = user_doc(&user(true, false));
        for key in [
            "username",
            "realm",
            "status",
            "groups",
            "admin",
            "lastLoginTime",
        ] {
            assert!(doc.get(key).is_some(), "{key}");
        }
        assert_eq!(doc["status"], "disabled");
        assert_eq!(doc["admin"], true);
        assert_eq!(doc["groups"], json!(["readers"]));
        assert_eq!(user_doc(&user(false, true))["status"], "enabled");
    }

    #[test]
    fn realms_always_offer_internal_once() {
        let doc = realms_doc(&["local".into(), "local".into()]);
        let realms = doc["realms"].as_array().unwrap();
        assert_eq!(
            realms.iter().filter(|r| *r == "internal").count(),
            1,
            "{doc}"
        );
        assert!(realms_doc(&[])["realms"]
            .as_array()
            .unwrap()
            .contains(&json!("internal")));
    }

    #[test]
    fn group_doc_marks_external_groups() {
        let mut row = GroupRow {
            id: uuid::Uuid::nil(),
            name: "g".into(),
            description: None,
            external_source: None,
            auto_join: None,
            admin_privileges: Some(true),
        };
        let doc = ui_group_doc(&row);
        assert_eq!(doc["external"], false);
        assert_eq!(doc["adminPrivileges"], true);
        assert_eq!(doc["autoJoin"], false);
        row.external_source = Some("ldap".into());
        assert_eq!(ui_group_doc(&row)["external"], true);
    }

    #[test]
    fn principal_doc_has_name_and_admin() {
        assert_eq!(
            principal_doc("a", true),
            json!({"name": "a", "admin": true})
        );
    }

    #[test]
    fn ui_state_message_is_the_originals() {
        assert!(UI_STATE_MISSING.contains("userCustomData"));
    }

    #[test]
    fn routes_build_without_conflicts() {
        let _ = routes();
    }
}
