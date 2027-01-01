//! Access v1 project helper routes (plan task 3.7, REQ-ACCESS-066, 090):
//!
//! - `GET /access/api/v1/projects/<k>/resources` → `{resources:{}}`, with
//!   `repositories:[{name}]` once the project holds repositories;
//!   `DELETE .../resources` unassigns every repository (`204`);
//! - `GET|POST|DELETE .../projects/<k>/user/<u>/admin` (and `group/<g>`):
//!   the project-admin flag. It is the built-in `Project Admin` role in the
//!   member's roles (`compat_ax_project_members`, task 3.4): POST adds it
//!   (making the principal a member when needed), DELETE removes it (and the
//!   membership when no role is left), GET answers `{admin}`;
//! - `PUT .../projects/<k>/repositories/<r>` assigns a repository (the
//!   attach of task 3.6); GET is not registered, so it answers `405`;
//! - `PUT .../projects/_/attach/repositories/<r>/environments/<e>` sets the
//!   repository's environment (global, or the holding project's).
//!
//! An unknown project answers `404` "Could not find project `<k>`" before
//! anything else. Admin-only like the other project routes.

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, put},
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::error::AppError;

use super::environments::find_environment;
use super::members::{principal_id, MemberKind};
use super::project_repos::{attach_to, detach_all, repositories_of, set_environments};
use super::projects::existing_project;
use super::roles::RoleScope;

type AccessResult<T> = Result<T, AccessError>;

/// The built-in role that makes a member a project admin.
pub const PROJECT_ADMIN_ROLE: &str = "Project Admin";

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

/// The `resources` document of a project holding `repositories`.
pub fn resources_document(repositories: &[String]) -> Value {
    if repositories.is_empty() {
        return json!({ "resources": {} });
    }
    let repos: Vec<Value> = repositories.iter().map(|k| json!({ "name": k })).collect();
    json!({ "resources": { "repositories": repos } })
}

/// Whether a member's roles make it a project admin.
pub fn is_admin(roles: &[String]) -> bool {
    roles.iter().any(|r| r == PROJECT_ADMIN_ROLE)
}

/// The roles after setting the admin flag to `admin` (order kept; the
/// admin role is appended when added).
pub fn with_admin(mut roles: Vec<String>, admin: bool) -> Vec<String> {
    roles.retain(|r| r != PROJECT_ADMIN_ROLE);
    if admin {
        roles.push(PROJECT_ADMIN_ROLE.to_string());
    }
    roles
}

/// The environment a repository may be given: a global one, or one of the
/// holding project's. Anything else is `400`.
pub fn environment_refusal(env: &str, known: bool) -> Option<AccessError> {
    (!known).then(|| {
        AccessError::new(
            StatusCode::BAD_REQUEST,
            format!("Environment '{env}' does not exist"),
        )
    })
}

/// The member's roles, `None` when not a member.
async fn member_roles(
    db: &StorePool,
    kind: MemberKind,
    project: Uuid,
    principal: Uuid,
) -> AccessResult<Option<Vec<String>>> {
    let sql = match kind {
        MemberKind::User => {
            "SELECT roles FROM compat_ax_project_members WHERE project_id = $1 AND user_id = $2"
        }
        MemberKind::Group => {
            "SELECT roles FROM compat_ax_project_members WHERE project_id = $1 AND group_id = $2"
        }
    };
    arsenal_store::query_scalar(sql)
        .bind(project)
        .bind(principal)
        .fetch_optional(db)
        .await
        .map_err(db_err)
}

/// Store the member's roles; no role left removes the membership.
async fn store_roles(
    db: &StorePool,
    kind: MemberKind,
    project: Uuid,
    principal: Uuid,
    roles: &[String],
) -> AccessResult<()> {
    let query = match (kind, roles.is_empty()) {
        (MemberKind::User, true) => arsenal_store::query(
            "DELETE FROM compat_ax_project_members WHERE project_id = $1 AND user_id = $2",
        ),
        (MemberKind::Group, true) => arsenal_store::query(
            "DELETE FROM compat_ax_project_members WHERE project_id = $1 AND group_id = $2",
        ),
        (MemberKind::User, false) => arsenal_store::query(
            "INSERT INTO compat_ax_project_members (project_id, user_id, roles) VALUES ($1, $2, $3) \
             ON CONFLICT (project_id, user_id) WHERE user_id IS NOT NULL \
             DO UPDATE SET roles = EXCLUDED.roles, updated_at = now()",
        ),
        (MemberKind::Group, false) => arsenal_store::query(
            "INSERT INTO compat_ax_project_members (project_id, group_id, roles) VALUES ($1, $2, $3) \
             ON CONFLICT (project_id, group_id) WHERE group_id IS NOT NULL \
             DO UPDATE SET roles = EXCLUDED.roles, updated_at = now()",
        ),
    };
    let mut query = query.bind(project).bind(principal);
    if !roles.is_empty() {
        query = query.bind(roles);
    }
    query.execute(db).await.map_err(db_err)?;
    Ok(())
}

/// Read, or set to `set`, the admin flag of a member. Unknown project first
/// (`404` project), then unknown principal (`404`).
async fn admin_flag(
    db: &StorePool,
    kind: MemberKind,
    project_key: &str,
    name: &str,
    set: Option<bool>,
) -> AccessResult<bool> {
    let project = existing_project(db, project_key).await?;
    let principal = principal_id(db, kind, name).await?;
    let roles = member_roles(db, kind, project.id, principal)
        .await?
        .unwrap_or_default();
    match set {
        None => Ok(is_admin(&roles)),
        Some(admin) => {
            let updated = with_admin(roles, admin);
            store_roles(db, kind, project.id, principal, &updated).await?;
            let (user_id, group_id) = match kind {
                MemberKind::User => (Some(principal), None),
                MemberKind::Group => (None, Some(principal)),
            };
            // No role left removes the membership, and so its native grant.
            super::member_grants::revoke(db, project.id, user_id, group_id).await?;
            super::member_grants::sync_project(db, project.id).await?;
            Ok(admin)
        }
    }
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/access/api/v1/projects/{key}/resources",
            get(read_resources).delete(delete_resources),
        )
        .route(
            "/access/api/v1/projects/{key}/user/{name}/admin",
            get(get_user_admin)
                .post(post_user_admin)
                .delete(delete_user_admin),
        )
        .route(
            "/access/api/v1/projects/{key}/group/{name}/admin",
            get(get_group_admin)
                .post(post_group_admin)
                .delete(delete_group_admin),
        )
        .route(
            "/access/api/v1/projects/{key}/repositories/{repo}",
            put(assign_repository),
        )
        .route(
            "/access/api/v1/projects/_/attach/repositories/{repo}/environments/{env}",
            put(set_repository_environment),
        )
}

/// `GET /access/api/v1/projects/<k>/resources`.
pub async fn read_resources(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    let project = existing_project(&state.db, &key).await?;
    let repos = repositories_of(&state.db, project.id).await?;
    Ok(Json(resources_document(&repos)))
}

/// `DELETE /access/api/v1/projects/<k>/resources`: unassign every repository.
pub async fn delete_resources(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<StatusCode> {
    let project = existing_project(&state.db, &key).await?;
    detach_all(&state, project.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn admin_answer(
    state: &SharedState,
    kind: MemberKind,
    key: &str,
    name: &str,
    set: Option<bool>,
) -> AccessResult<Json<Value>> {
    let admin = admin_flag(&state.db, kind, key, name, set).await?;
    if set.is_some() {
        super::member_grants::invalidate(state);
    }
    Ok(Json(json!({ "admin": admin })))
}

pub async fn get_user_admin(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    admin_answer(&state, MemberKind::User, &key, &name, None).await
}

pub async fn post_user_admin(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    admin_answer(&state, MemberKind::User, &key, &name, Some(true)).await
}

pub async fn delete_user_admin(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    admin_answer(&state, MemberKind::User, &key, &name, Some(false)).await
}

pub async fn get_group_admin(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    admin_answer(&state, MemberKind::Group, &key, &name, None).await
}

pub async fn post_group_admin(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    admin_answer(&state, MemberKind::Group, &key, &name, Some(true)).await
}

pub async fn delete_group_admin(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    admin_answer(&state, MemberKind::Group, &key, &name, Some(false)).await
}

/// `PUT /access/api/v1/projects/<k>/repositories/<r>`: assign (`204`).
pub async fn assign_repository(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, repo)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    attach_to(&state, &repo, &key).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /access/api/v1/projects/_/attach/repositories/<r>/environments/<e>`:
/// unknown repository `404`, unknown environment `400`, else `204`.
pub async fn set_repository_environment(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((repo, env)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    let db = &state.db;
    // Outer `None`: no such repository; inner: the holding project.
    let holder: Option<Option<Uuid>> = arsenal_store::query_scalar(
        "SELECT project_id FROM repositories WHERE key = $1 AND key NOT LIKE '~%'",
    )
    .bind(&repo)
    .fetch_optional(db)
    .await
    .map_err(db_err)?;
    let holder = holder.ok_or_else(|| {
        AccessError::new(
            StatusCode::NOT_FOUND,
            format!("Could not find repository `{repo}`"),
        )
    })?;
    let mut known = find_environment(db, RoleScope::Global, &env)
        .await?
        .is_some();
    if let (false, Some(p)) = (known, holder) {
        known = find_environment(db, RoleScope::Project(p), &env)
            .await?
            .is_some();
    }
    if let Some(refusal) = environment_refusal(&env, known) {
        return Err(refusal);
    }
    set_environments(db, &repo, &[env]).await?;
    // A repository changing environments changes which roles reach it.
    super::member_grants::resync_repository(&state, [holder]).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn empty_project_has_empty_resources() {
        assert_eq!(resources_document(&[]), json!({"resources": {}}));
    }

    #[test]
    fn resources_list_repositories() {
        assert_eq!(
            resources_document(&s(&["a", "b"])),
            json!({"resources": {"repositories": [{"name": "a"}, {"name": "b"}]}})
        );
    }

    #[test]
    fn admin_flag_is_the_project_admin_role() {
        assert!(!is_admin(&[]));
        assert!(!is_admin(&s(&["Developer"])));
        assert!(is_admin(&s(&["Developer", PROJECT_ADMIN_ROLE])));
    }

    #[test]
    fn setting_admin_keeps_other_roles_once() {
        let r = with_admin(s(&["Developer"]), true);
        assert_eq!(r, s(&["Developer", PROJECT_ADMIN_ROLE]));
        assert_eq!(with_admin(r.clone(), true), r);
        assert_eq!(with_admin(r, false), s(&["Developer"]));
        assert!(with_admin(s(&[PROJECT_ADMIN_ROLE]), false).is_empty());
    }

    #[test]
    fn unknown_environment_is_400() {
        assert!(environment_refusal("DEV", true).is_none());
        let e = environment_refusal("nope", false).unwrap();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.entries[0].message.contains("nope"));
    }
}
