//! Access v1 project roles and project environments (plan task 3.5,
//! REQ-ACCESS-025, 026):
//!
//! - `GET /access/api/v1/projects/<k>/roles` → the global roles (`ADMIN`,
//!   `PREDEFINED`, `CUSTOM_GLOBAL`) followed by the project's own `CUSTOM`
//!   roles;
//! - `POST .../roles` `{name, type:"CUSTOM", environments, actions}` → `201`
//!   and the role; `GET|PUT|DELETE .../roles/<r>` read (a global role is
//!   readable here too), replace (`200`) and delete (`204`) a project role.
//!   A global role cannot be changed or deleted through a project (`400`);
//! - `GET .../environments` → `[{name}]`: the global environments, then the
//!   project's; `POST .../environments` `{name}` → `201`, the name must be
//!   `<k>-...` (`400` otherwise); `POST .../environments/<e>/rename`
//!   `{new_name}` → `200`; `DELETE .../environments/<e>` → `204`.
//!
//! Everything is [`RoleScope::Project`] over the functions of
//! [`super::roles`] and [`super::environments`], so the rules (action
//! vocabulary, environment references, limits, `409` on a taken name) are
//! the global ones. Routes are admin-only (`CompatAdmin`) like the rest of
//! the project API; delegation to project admins is not done.

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use serde_json::Value;

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::compat::security::parse_object;
use crate::error::AppError;

use super::environments::{
    check_project_prefix, create_environment, delete_environment, list_environments, parse_create,
    parse_rename, rename_environment, Environment,
};
use super::projects::existing_project;
use super::roles::{
    create_role, delete_role, find_role, list_roles, replace_role, Role, RoleScope,
};

type AccessResult<T> = Result<T, AccessError>;

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

/// The scope of project `key` (`404` "Could not find project").
async fn project_scope(db: &StorePool, key: &str) -> AccessResult<RoleScope> {
    Ok(RoleScope::Project(existing_project(db, key).await?.id))
}

/// The role list of a project: global roles first, then its own.
pub fn merged_roles(global: Vec<Role>, project: Vec<Role>) -> Value {
    Value::Array(
        global
            .iter()
            .chain(project.iter())
            .map(Role::document)
            .collect(),
    )
}

/// The environment list of a project: global environments first, then its
/// own.
pub fn merged_environments(global: Vec<Environment>, project: Vec<Environment>) -> Value {
    Value::Array(
        global
            .iter()
            .chain(project.iter())
            .map(Environment::document)
            .collect(),
    )
}

/// The error for a change through a project to a role that only exists
/// globally (`Some`), or `None` when it is no global role either.
pub fn global_role_refusal(global: Option<&Role>, project_key: &str) -> Option<AccessError> {
    global.map(|r| {
        AccessError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "Role {} is a global role and cannot be changed or deleted in project '{project_key}'",
                r.name
            ),
        )
    })
}

/// `400` when `name` is a global role, else passes the project-scope error
/// (`404`) through.
async fn refine_missing(
    db: &StorePool,
    key: &str,
    name: &str,
    err: AccessError,
) -> AccessResult<AccessError> {
    if err.status != StatusCode::NOT_FOUND {
        return Ok(err);
    }
    let global = find_role(db, RoleScope::Global, name).await?;
    Ok(global_role_refusal(global.as_ref(), key).unwrap_or(err))
}

/// The project role and environment routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/access/api/v1/projects/{key}/roles",
            get(list_project_roles).post(create_project_role),
        )
        .route(
            "/access/api/v1/projects/{key}/roles/{name}",
            get(get_project_role)
                .put(replace_project_role)
                .delete(delete_project_role),
        )
        .route(
            "/access/api/v1/projects/{key}/environments",
            get(list_project_environments).post(create_project_environment),
        )
        .route(
            "/access/api/v1/projects/{key}/environments/{name}",
            delete(delete_project_environment),
        )
        .route(
            "/access/api/v1/projects/{key}/environments/{name}/rename",
            post(rename_project_environment),
        )
}

/// `GET /access/api/v1/projects/<k>/roles`.
pub async fn list_project_roles(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    let scope = project_scope(&state.db, &key).await?;
    let global = list_roles(&state.db, RoleScope::Global).await?;
    let own = list_roles(&state.db, scope).await?;
    Ok(Json(merged_roles(global, own)))
}

/// `POST /access/api/v1/projects/<k>/roles`.
pub async fn create_project_role(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
    body: Bytes,
) -> AccessResult<Response> {
    let scope = project_scope(&state.db, &key).await?;
    let role = create_role(&state.db, scope, &body).await?;
    Ok((StatusCode::CREATED, Json(role.document())).into_response())
}

/// `GET /access/api/v1/projects/<k>/roles/<r>`: the project's role, or the
/// global one of that name.
pub async fn get_project_role(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    let scope = project_scope(&state.db, &key).await?;
    let role = match find_role(&state.db, scope, &name).await? {
        Some(r) => Some(r),
        None => find_role(&state.db, RoleScope::Global, &name).await?,
    };
    role.map(|r| Json(r.document())).ok_or_else(|| {
        AccessError::new(
            StatusCode::NOT_FOUND,
            format!("Role {name} not found in project '{key}'"),
        )
    })
}

/// `PUT /access/api/v1/projects/<k>/roles/<r>`.
pub async fn replace_project_role(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let scope = project_scope(&state.db, &key).await?;
    match replace_role(&state.db, scope, &name, &body).await {
        Ok(role) => {
            resync(&state, scope).await?;
            Ok(Json(role.document()))
        }
        Err(e) => Err(refine_missing(&state.db, &key, &name, e).await?),
    }
}

/// `DELETE /access/api/v1/projects/<k>/roles/<r>`. Members lose the role.
pub async fn delete_project_role(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    let scope = project_scope(&state.db, &key).await?;
    if let Err(e) = delete_role(&state.db, scope, &name).await {
        return Err(refine_missing(&state.db, &key, &name, e).await?);
    }
    arsenal_store::query(
        "UPDATE compat_ax_project_members \
         SET roles = array_remove(roles, $2), updated_at = now() \
         WHERE project_id = $1 AND $2 = ANY(roles)",
    )
    .bind(scope.project_id())
    .bind(&name)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    resync(&state, scope).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Rewrite the native member grants of the role's project (task 4.1).
async fn resync(state: &SharedState, scope: RoleScope) -> AccessResult<()> {
    if let Some(project_id) = scope.project_id() {
        super::member_grants::sync_project(&state.db, project_id).await?;
        super::member_grants::invalidate(state);
    }
    Ok(())
}

/// `GET /access/api/v1/projects/<k>/environments`.
pub async fn list_project_environments(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    let scope = project_scope(&state.db, &key).await?;
    let global = list_environments(&state.db, RoleScope::Global).await?;
    let own = list_environments(&state.db, scope).await?;
    Ok(Json(merged_environments(global, own)))
}

/// `POST /access/api/v1/projects/<k>/environments`.
pub async fn create_project_environment(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
    body: Bytes,
) -> AccessResult<Response> {
    let name = parse_create(&parse_object(&body)?)?;
    let scope = project_scope(&state.db, &key).await?;
    check_project_prefix(&key, &name)?;
    let env = create_environment(&state.db, scope, &name).await?;
    Ok((StatusCode::CREATED, Json(env.document())).into_response())
}

/// `POST /access/api/v1/projects/<k>/environments/<e>/rename`.
pub async fn rename_project_environment(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let new_name = parse_rename(&parse_object(&body)?)?;
    let scope = project_scope(&state.db, &key).await?;
    check_project_prefix(&key, &new_name)?;
    let env = rename_environment(&state.db, scope, &name, &new_name).await?;
    Ok(Json(env.document()))
}

/// `DELETE /access/api/v1/projects/<k>/environments/<e>`.
pub async fn delete_project_environment(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, name)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    let scope = project_scope(&state.db, &key).await?;
    delete_environment(&state.db, scope, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn role(name: &str, role_type: &str) -> Role {
        Role {
            name: name.into(),
            role_type: role_type.into(),
            description: String::new(),
            environments: vec!["DEV".into()],
            actions: vec!["READ_REPOSITORY".into()],
        }
    }

    fn env(name: &str, builtin: bool) -> Environment {
        Environment {
            name: name.into(),
            builtin,
        }
    }

    #[test]
    fn project_role_list_puts_global_roles_first() {
        let doc = merged_roles(
            vec![role("Developer", "PREDEFINED"), role("g1", "CUSTOM_GLOBAL")],
            vec![role("p1", "CUSTOM")],
        );
        let names: Vec<_> = doc
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["name"].as_str().unwrap(), r["type"].as_str().unwrap()))
            .collect();
        assert_eq!(
            names,
            [
                ("Developer", "PREDEFINED"),
                ("g1", "CUSTOM_GLOBAL"),
                ("p1", "CUSTOM")
            ]
        );
        assert_eq!(merged_roles(vec![], vec![]), json!([]));
    }

    #[test]
    fn project_environment_list_puts_global_ones_first() {
        let doc = merged_environments(
            vec![env("DEV", true), env("PROD", true)],
            vec![env("p1-QA", false)],
        );
        assert_eq!(
            doc,
            json!([{"name":"DEV"},{"name":"PROD"},{"name":"p1-QA"}])
        );
    }

    #[test]
    fn global_roles_cannot_be_changed_through_a_project() {
        let dev = role("Developer", "PREDEFINED");
        let err = global_role_refusal(Some(&dev), "p1").unwrap();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(global_role_refusal(None, "p1").is_none());
    }

    #[test]
    fn project_roles_must_be_custom() {
        let scope = RoleScope::Project(uuid::Uuid::nil());
        let body = json!({"name":"r","type":"CUSTOM","environments":["DEV"],
                          "actions":["READ_REPOSITORY"]});
        let parsed =
            super::super::roles::parse_role(body.as_object().unwrap(), scope, None).unwrap();
        assert_eq!(parsed.role_type, "CUSTOM");
        for t in ["CUSTOM_GLOBAL", "PREDEFINED", "ADMIN"] {
            let body = json!({"name":"r","type":t});
            assert!(
                super::super::roles::parse_role(body.as_object().unwrap(), scope, None).is_err(),
                "{t}"
            );
        }
    }

    #[test]
    fn project_environment_names_and_renames_need_the_prefix() {
        assert!(check_project_prefix("ap26", "ap26-QA").is_ok());
        assert_eq!(
            check_project_prefix("ap26", "QA").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        let new_name = parse_rename(json!({"new_name":"ap26-QB"}).as_object().unwrap()).unwrap();
        assert!(check_project_prefix("ap26", &new_name).is_ok());
    }
}
