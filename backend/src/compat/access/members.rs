//! Access v1 project members (plan task 3.4, REQ-ACCESS-024):
//!
//! - `PUT /access/api/v1/projects/<k>/users/<u>` `{name, roles:[...]}` →
//!   `200` + `{name, roles}`; the same for `.../groups/<g>`. A PUT replaces
//!   the member's roles. Every role must exist in the project scope: a
//!   global role (`ADMIN`, `PREDEFINED`, `CUSTOM_GLOBAL`) or one of the
//!   project's `CUSTOM` roles; an unknown one is `400` and changes nothing;
//! - `GET .../users/<u>` / `.../groups/<g>` → `{name, roles}`, `404` when
//!   the user or group is not a member;
//! - `GET .../users` / `.../groups` → `{members:[{name, roles}]}`;
//! - `DELETE .../users/<u>` / `.../groups/<g>` → `204`, `404` when not a
//!   member.
//!
//! Rows are `compat_ax_project_members` (migration 1000); they go with the
//! project, the user or the group (`ON DELETE CASCADE`). The routes are
//! admin-only like the project routes; project admins acting through
//! `manage_members` are not delegated yet.

use std::collections::HashSet;

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::compat::security::{opt_names, opt_str, parse_object};
use crate::error::AppError;

use super::projects::existing_project;
use super::roles::{list_roles, RoleScope};

type AccessResult<T> = Result<T, AccessError>;

/// Whether a member is a user or a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    User,
    Group,
}

impl MemberKind {
    fn label(self) -> &'static str {
        match self {
            MemberKind::User => "User",
            MemberKind::Group => "Group",
        }
    }
}

fn bad_request(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn not_found(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::NOT_FOUND, message)
}

fn not_a_member(kind: MemberKind, name: &str, project: &str) -> AccessError {
    not_found(format!(
        "{} '{name}' is not a member of project '{project}'",
        kind.label()
    ))
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

/// The roles of a member PUT body. A `name` in the body must match the
/// path; `roles` is a required, non-empty array of names (duplicates are
/// dropped, order kept).
pub fn parse_member_body(body: &Map<String, Value>, path_name: &str) -> AccessResult<Vec<String>> {
    if let Some(name) = opt_str(body, "name")? {
        if name != path_name {
            return Err(bad_request(format!(
                "Member name '{name}' does not match '{path_name}'"
            )));
        }
    }
    let roles = opt_names(body, "roles")?.ok_or_else(|| bad_request("'roles' is required"))?;
    let mut seen = HashSet::new();
    let roles: Vec<String> = roles
        .into_iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty() && seen.insert(r.clone()))
        .collect();
    if roles.is_empty() {
        return Err(bad_request("'roles' must name at least one role"));
    }
    Ok(roles)
}

/// The wanted roles that are not in `known`.
pub fn unknown_roles<'a>(wanted: &'a [String], known: &HashSet<String>) -> Vec<&'a str> {
    wanted
        .iter()
        .filter(|r| !known.contains(r.as_str()))
        .map(String::as_str)
        .collect()
}

/// One member as answered.
pub fn member_document(name: &str, roles: &[String]) -> Value {
    json!({ "name": name, "roles": roles })
}

/// The list answer, members sorted by name.
pub fn members_document(mut members: Vec<(String, Vec<String>)>) -> Value {
    members.sort_by(|a, b| a.0.cmp(&b.0));
    json!({
        "members": members
            .iter()
            .map(|(n, r)| member_document(n, r))
            .collect::<Vec<_>>(),
    })
}

/// The role names a member of `project_id` may hold: the global roles plus
/// the project's own.
async fn known_roles(db: &StorePool, project_id: Uuid) -> AccessResult<HashSet<String>> {
    let mut names: HashSet<String> = list_roles(db, RoleScope::Global)
        .await?
        .into_iter()
        .map(|r| r.name)
        .collect();
    names.extend(
        list_roles(db, RoleScope::Project(project_id))
            .await?
            .into_iter()
            .map(|r| r.name),
    );
    Ok(names)
}

/// The id of user or group `name`, `404` when it does not exist.
pub(super) async fn principal_id(
    db: &StorePool,
    kind: MemberKind,
    name: &str,
) -> AccessResult<Uuid> {
    let sql = match kind {
        MemberKind::User => "SELECT id FROM users WHERE username = $1",
        MemberKind::Group => "SELECT id FROM groups WHERE name = $1",
    };
    arsenal_store::query_scalar(sql)
        .bind(name)
        .fetch_optional(db)
        .await
        .map_err(db_err)?
        .ok_or_else(|| not_found(format!("{} '{name}' not found", kind.label())))
}

/// Replace (or add) the roles of a member.
pub async fn put_member(
    db: &StorePool,
    kind: MemberKind,
    project_key: &str,
    name: &str,
    body: &[u8],
) -> AccessResult<Value> {
    let roles = parse_member_body(&parse_object(body)?, name)?;
    let project = existing_project(db, project_key).await?;
    let known = known_roles(db, project.id).await?;
    let unknown = unknown_roles(&roles, &known);
    if !unknown.is_empty() {
        return Err(bad_request(format!(
            "Role(s) {} do not exist in project '{project_key}'",
            unknown.join(", ")
        )));
    }
    let principal = principal_id(db, kind, name).await?;
    let sql = match kind {
        MemberKind::User => {
            "INSERT INTO compat_ax_project_members (project_id, user_id, roles) VALUES ($1, $2, $3) \
             ON CONFLICT (project_id, user_id) WHERE user_id IS NOT NULL \
             DO UPDATE SET roles = EXCLUDED.roles, updated_at = now()"
        }
        MemberKind::Group => {
            "INSERT INTO compat_ax_project_members (project_id, group_id, roles) VALUES ($1, $2, $3) \
             ON CONFLICT (project_id, group_id) WHERE group_id IS NOT NULL \
             DO UPDATE SET roles = EXCLUDED.roles, updated_at = now()"
        }
    };
    arsenal_store::query(sql)
        .bind(project.id)
        .bind(principal)
        .bind(&roles)
        .execute(db)
        .await
        .map_err(db_err)?;
    super::member_grants::sync_project(db, project.id).await?;
    Ok(member_document(name, &roles))
}

/// Every member of one kind: `(name, roles)`.
pub async fn list_members(
    db: &StorePool,
    kind: MemberKind,
    project_key: &str,
) -> AccessResult<Vec<(String, Vec<String>)>> {
    let project = existing_project(db, project_key).await?;
    let sql = match kind {
        MemberKind::User => {
            "SELECT u.username, m.roles FROM compat_ax_project_members m \
             JOIN users u ON u.id = m.user_id WHERE m.project_id = $1"
        }
        MemberKind::Group => {
            "SELECT g.name, m.roles FROM compat_ax_project_members m \
             JOIN groups g ON g.id = m.group_id WHERE m.project_id = $1"
        }
    };
    arsenal_store::query_as(sql)
        .bind(project.id)
        .fetch_all(db)
        .await
        .map_err(db_err)
}

/// One member's roles, `404` when not a member.
pub async fn get_member(
    db: &StorePool,
    kind: MemberKind,
    project_key: &str,
    name: &str,
) -> AccessResult<Value> {
    list_members(db, kind, project_key)
        .await?
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(n, r)| member_document(&n, &r))
        .ok_or_else(|| not_a_member(kind, name, project_key))
}

/// Remove a member, `404` when not a member.
pub async fn delete_member(
    db: &StorePool,
    kind: MemberKind,
    project_key: &str,
    name: &str,
) -> AccessResult<()> {
    let project = existing_project(db, project_key).await?;
    let sql = match kind {
        MemberKind::User => {
            "DELETE FROM compat_ax_project_members m USING users u \
             WHERE m.project_id = $1 AND m.user_id = u.id AND u.username = $2 \
             RETURNING m.user_id, m.group_id"
        }
        MemberKind::Group => {
            "DELETE FROM compat_ax_project_members m USING groups g \
             WHERE m.project_id = $1 AND m.group_id = g.id AND g.name = $2 \
             RETURNING m.user_id, m.group_id"
        }
    };
    let done: Option<(Option<Uuid>, Option<Uuid>)> = arsenal_store::query_as(sql)
        .bind(project.id)
        .bind(name)
        .fetch_optional(db)
        .await
        .map_err(db_err)?;
    let Some((user_id, group_id)) = done else {
        return Err(not_a_member(kind, name, project_key));
    };
    super::member_grants::revoke(db, project.id, user_id, group_id).await
}

/// The member routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/access/api/v1/projects/{key}/users", get(list_users))
        .route(
            "/access/api/v1/projects/{key}/users/{name}",
            get(get_user).put(put_user).delete(delete_user),
        )
        .route("/access/api/v1/projects/{key}/groups", get(list_groups))
        .route(
            "/access/api/v1/projects/{key}/groups/{name}",
            get(get_group).put(put_group).delete(delete_group),
        )
}

async fn list_of(state: &SharedState, kind: MemberKind, key: &str) -> AccessResult<Json<Value>> {
    Ok(Json(members_document(
        list_members(&state.db, kind, key).await?,
    )))
}

pub async fn list_users(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    list_of(&state, MemberKind::User, &key).await
}

pub async fn list_groups(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    list_of(&state, MemberKind::Group, &key).await
}

pub async fn get_user(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    Ok(Json(
        get_member(&state.db, MemberKind::User, &key, &name).await?,
    ))
}

pub async fn get_group(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    Ok(Json(
        get_member(&state.db, MemberKind::Group, &key, &name).await?,
    ))
}

pub async fn put_user(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let doc = put_member(&state.db, MemberKind::User, &key, &name, &body).await?;
    super::member_grants::invalidate(&state);
    Ok(Json(doc))
}

pub async fn put_group(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let doc = put_member(&state.db, MemberKind::Group, &key, &name, &body).await?;
    super::member_grants::invalidate(&state);
    Ok(Json(doc))
}

pub async fn delete_user(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    delete_member(&state.db, MemberKind::User, &key, &name).await?;
    super::member_grants::invalidate(&state);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_group(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    delete_member(&state.db, MemberKind::Group, &key, &name).await?;
    super::member_grants::invalidate(&state);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn status(e: AccessError) -> StatusCode {
        use axum::response::IntoResponse;
        e.into_response().status()
    }

    #[test]
    fn body_roles_parsed_deduplicated_and_trimmed() {
        let roles = parse_member_body(
            &obj(json!({"name": "bob", "roles": ["Viewer", " Viewer ", "Developer"]})),
            "bob",
        )
        .unwrap();
        assert_eq!(roles, vec!["Viewer", "Developer"]);
    }

    #[test]
    fn body_name_may_be_absent() {
        let roles = parse_member_body(&obj(json!({"roles": ["Viewer"]})), "bob").unwrap();
        assert_eq!(roles, vec!["Viewer"]);
    }

    #[test]
    fn body_refusals_are_400() {
        for body in [
            json!({"name": "alice", "roles": ["Viewer"]}),
            json!({"name": "bob"}),
            json!({"roles": []}),
            json!({"roles": ["  "]}),
            json!({"roles": "Viewer"}),
            json!({"roles": [1]}),
        ] {
            let e = parse_member_body(&obj(body.clone()), "bob").unwrap_err();
            assert_eq!(status(e), StatusCode::BAD_REQUEST, "{body}");
        }
    }

    #[test]
    fn unknown_roles_are_reported_in_order() {
        let known: HashSet<String> = ["Viewer", "Developer"].map(String::from).into();
        let wanted = vec!["Nope".to_string(), "Viewer".into(), "Other".into()];
        assert_eq!(unknown_roles(&wanted, &known), vec!["Nope", "Other"]);
        assert!(unknown_roles(&["Developer".to_string()], &known).is_empty());
    }

    #[test]
    fn documents_have_the_wire_shape() {
        assert_eq!(
            member_document("bob", &["Viewer".to_string()]),
            json!({"name": "bob", "roles": ["Viewer"]})
        );
        let doc = members_document(vec![
            ("zed".into(), vec!["Viewer".into()]),
            ("amy".into(), vec!["Developer".into(), "Contributor".into()]),
        ]);
        assert_eq!(
            doc,
            json!({"members": [
                {"name": "amy", "roles": ["Developer", "Contributor"]},
                {"name": "zed", "roles": ["Viewer"]},
            ]})
        );
        assert_eq!(members_document(vec![]), json!({"members": []}));
    }

    #[test]
    fn not_a_member_is_404() {
        assert_eq!(
            status(not_a_member(MemberKind::Group, "g", "p")),
            StatusCode::NOT_FOUND
        );
    }
}
