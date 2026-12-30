//! Access v1 global roles (plan task 3.1, REQ-ACCESS-019, 020, 161):
//!
//! - `GET /access/api/v1/roles` → an array of `{name, description, type,
//!   environments, actions}`: the seeded `ADMIN` / `PREDEFINED` roles and
//!   every `CUSTOM_GLOBAL` one;
//! - `POST /access/api/v1/roles` `{name, type:"CUSTOM_GLOBAL", description,
//!   environments, actions}` → `201` + the role. Any other `type`, an unknown
//!   environment or an unknown action is `400` and creates nothing; a taken
//!   name is `409`;
//! - `GET|PUT|DELETE /access/api/v1/roles/<r>`: the role, a replace of
//!   description/environments/actions (`200` + role) and a delete (`204`).
//!   Built-in roles (`ADMIN`, `PREDEFINED`) cannot be changed or deleted
//!   (`400`).
//!
//! Rows are `compat_ax_roles` with `project_id IS NULL` (migration 1000);
//! the parsing and the action vocabulary are pure so project roles (task
//! 3.5) reuse them with `RoleScope::Project`.

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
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

use super::common::validate_name;
use crate::compat::later::pipeline_actions;

type AccessResult<T> = Result<T, AccessError>;

pub const ROLES_ENDPOINT: &str = "/access/api/v1/roles";

/// The wire action names a role may carry (REQ-ACCESS-161, advanced mode).
/// The UI "basic" groupings (`WRITE_APPLICATION`, `WRITE_ARTIFACT`, ...) are
/// not wire names and are refused like any unknown name.
pub const ROLE_ACTIONS: &[&str] = &[
    "READ_REPOSITORY",
    "ANNOTATE_REPOSITORY",
    "DEPLOY_CACHE_REPOSITORY",
    "DELETE_OVERWRITE_REPOSITORY",
    "READ_BUILD",
    "ANNOTATE_BUILD",
    "DEPLOY_BUILD",
    "DELETE_BUILD",
    "DISTRIBUTE_DESTINATION",
    "DELETE_DESTINATION",
    "READ_APPLICATION",
    "CREATE_APPLICATION",
    "DELETE_APPLICATION",
    "BIND_APPLICATION",
];

/// Role types that are seeded and never changed through the API.
pub const BUILTIN_TYPES: &[&str] = &["ADMIN", "PREDEFINED"];

/// Where a role lives: the global list or one project's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleScope {
    Global,
    Project(Uuid),
}

impl RoleScope {
    /// The only `type` a role created in this scope may have.
    pub fn custom_type(self) -> &'static str {
        match self {
            RoleScope::Global => "CUSTOM_GLOBAL",
            RoleScope::Project(_) => "CUSTOM",
        }
    }

    pub fn project_id(self) -> Option<Uuid> {
        match self {
            RoleScope::Global => None,
            RoleScope::Project(id) => Some(id),
        }
    }
}

/// A role as stored and answered.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct Role {
    pub name: String,
    #[store(rename = "type")]
    pub role_type: String,
    pub description: String,
    pub environments: Vec<String>,
    pub actions: Vec<String>,
}

impl Role {
    pub fn is_builtin(&self) -> bool {
        BUILTIN_TYPES.contains(&self.role_type.as_str())
    }

    /// The wire document.
    pub fn document(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "type": self.role_type,
            "environments": self.environments,
            "actions": self.actions,
        })
    }
}

fn bad_request(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn not_found(name: &str) -> AccessError {
    AccessError::new(StatusCode::NOT_FOUND, format!("Role {name} not found"))
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

/// Every action must be a wire name of [`ROLE_ACTIONS`]; duplicates are
/// dropped, order kept. An empty list is valid.
pub fn validate_actions(actions: &[String]) -> AccessResult<Vec<String>> {
    let mut out: Vec<String> = Vec::with_capacity(actions.len());
    for action in actions {
        if !ROLE_ACTIONS.contains(&action.as_str())
            && !pipeline_actions::is_action(action)
            && !crate::compat::xray::projects::is_role_action(action)
        {
            return Err(bad_request(pipeline_actions::UNKNOWN_ACTION));
        }
        if !out.contains(action) {
            out.push(action.clone());
        }
    }
    Ok(out)
}

/// The validated fields of a create (`path_name` none) or replace body.
/// Environments are checked against the store separately
/// ([`unknown_environments`]).
pub fn parse_role(
    body: &Map<String, Value>,
    scope: RoleScope,
    path_name: Option<&str>,
) -> AccessResult<Role> {
    let body_name = opt_str(body, "name")?.map(str::trim);
    let name = match (path_name, body_name) {
        (Some(p), Some(b)) if !b.is_empty() && b != p => {
            return Err(bad_request(format!(
                "Role name '{b}' does not match the path name '{p}'"
            )))
        }
        (Some(p), _) => p.to_string(),
        (None, Some(b)) => b.to_string(),
        (None, None) => return Err(bad_request("'name' is required")),
    };
    validate_name("Role", &name)?;
    let expected = scope.custom_type();
    match opt_str(body, "type")? {
        Some(t) if t == expected => {}
        // A replace may leave the type out; a create must name it.
        None if path_name.is_some() => {}
        Some(t) => {
            return Err(bad_request(format!(
                "Role type '{t}' is not allowed here; expected {expected}"
            )))
        }
        None => return Err(bad_request("'type' is required")),
    }
    let environments = opt_names(body, "environments")?.unwrap_or_default();
    let mut unique_envs: Vec<String> = Vec::with_capacity(environments.len());
    for env in environments {
        if !unique_envs.contains(&env) {
            unique_envs.push(env);
        }
    }
    let actions = validate_actions(&opt_names(body, "actions")?.unwrap_or_default())?;
    if let Some(m) = pipeline_actions::admin_action_refusal(expected, &actions) {
        return Err(bad_request(m));
    }
    Ok(Role {
        name,
        role_type: expected.to_string(),
        description: opt_str(body, "description")?.unwrap_or("").to_string(),
        environments: unique_envs,
        actions,
    })
}

/// The environments of `wanted` that are not in `known`.
pub fn missing_environments<'a>(wanted: &'a [String], known: &[String]) -> Vec<&'a str> {
    wanted
        .iter()
        .filter(|w| !known.contains(w))
        .map(String::as_str)
        .collect()
}

/// Names of the environments a role in `scope` may reference: the global
/// ones plus, for a project, its own.
async fn known_environments(db: &StorePool, scope: RoleScope) -> AccessResult<Vec<String>> {
    arsenal_store::query_scalar(
        "SELECT name FROM compat_ax_environments \
         WHERE project_id IS NULL OR project_id = $1",
    )
    .bind(scope.project_id())
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// `400` when the role names an environment that does not exist.
pub async fn check_environments(db: &StorePool, scope: RoleScope, role: &Role) -> AccessResult<()> {
    let known = known_environments(db, scope).await?;
    let missing = missing_environments(&role.environments, &known);
    if missing.is_empty() {
        Ok(())
    } else {
        Err(bad_request(format!(
            "Unknown environment(s): {}",
            missing.join(", ")
        )))
    }
}

/// Global roles, or the roles of one project (without the global ones).
pub async fn list_roles(db: &StorePool, scope: RoleScope) -> AccessResult<Vec<Role>> {
    arsenal_store::query_as::<_, Role>(
        "SELECT name, type, description, environments, actions FROM compat_ax_roles \
         WHERE project_id IS NOT DISTINCT FROM $1 ORDER BY created_at, name",
    )
    .bind(scope.project_id())
    .fetch_all(db)
    .await
    .map_err(db_err)
}

pub async fn find_role(db: &StorePool, scope: RoleScope, name: &str) -> AccessResult<Option<Role>> {
    arsenal_store::query_as::<_, Role>(
        "SELECT name, type, description, environments, actions FROM compat_ax_roles \
         WHERE project_id IS NOT DISTINCT FROM $1 AND name = $2",
    )
    .bind(scope.project_id())
    .bind(name)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

async fn existing(db: &StorePool, scope: RoleScope, name: &str) -> AccessResult<Role> {
    find_role(db, scope, name)
        .await?
        .ok_or_else(|| not_found(name))
}

fn refuse_builtin(role: &Role) -> AccessResult<()> {
    if role.is_builtin() {
        Err(bad_request(format!(
            "Role {} is a built-in role and cannot be changed or deleted",
            role.name
        )))
    } else {
        Ok(())
    }
}

/// Validate and insert a new custom role (`409` when the name is taken in
/// the scope, or, for a project role, by a global role).
pub async fn create_role(db: &StorePool, scope: RoleScope, body: &[u8]) -> AccessResult<Role> {
    let role = parse_role(&parse_object(body)?, scope, None)?;
    check_environments(db, scope, &role).await?;
    let taken = find_role(db, scope, &role.name).await?.is_some()
        || (scope != RoleScope::Global
            && find_role(db, RoleScope::Global, &role.name)
                .await?
                .is_some());
    if taken {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Role {} already exists", role.name),
        ));
    }
    let inserted = arsenal_store::query(
        "INSERT INTO compat_ax_roles \
         (project_id, name, type, description, environments, actions) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
    )
    .bind(scope.project_id())
    .bind(&role.name)
    .bind(&role.role_type)
    .bind(&role.description)
    .bind(&role.environments)
    .bind(&role.actions)
    .execute(db)
    .await
    .map_err(db_err)?;
    if inserted.rows_affected() == 0 {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Role {} already exists", role.name),
        ));
    }
    Ok(role)
}

/// Replace a custom role's description, environments and actions.
pub async fn replace_role(
    db: &StorePool,
    scope: RoleScope,
    name: &str,
    body: &[u8],
) -> AccessResult<Role> {
    let current = existing(db, scope, name).await?;
    if current.is_builtin() {
        return Err(bad_request(pipeline_actions::description_not_editable(
            name,
        )));
    }
    let role = parse_role(&parse_object(body)?, scope, Some(name))?;
    check_environments(db, scope, &role).await?;
    arsenal_store::query(
        "UPDATE compat_ax_roles \
         SET description = $3, environments = $4, actions = $5, updated_at = now() \
         WHERE project_id IS NOT DISTINCT FROM $1 AND name = $2",
    )
    .bind(scope.project_id())
    .bind(name)
    .bind(&role.description)
    .bind(&role.environments)
    .bind(&role.actions)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(role)
}

/// Delete a custom role (`404` unknown, `400` built-in).
pub async fn delete_role(db: &StorePool, scope: RoleScope, name: &str) -> AccessResult<()> {
    let current = existing(db, scope, name).await?;
    refuse_builtin(&current)?;
    arsenal_store::query(
        "DELETE FROM compat_ax_roles \
         WHERE project_id IS NOT DISTINCT FROM $1 AND name = $2",
    )
    .bind(scope.project_id())
    .bind(name)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// The global role routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(ROLES_ENDPOINT, get(list).post(create))
        .route(
            "/access/api/v1/roles/{name}",
            get(get_one).put(replace).delete(delete),
        )
}

/// `GET /access/api/v1/roles`.
pub async fn list(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let roles = list_roles(&state.db, RoleScope::Global).await?;
    Ok(Json(Value::Array(
        roles.iter().map(Role::document).collect(),
    )))
}

/// `POST /access/api/v1/roles`.
pub async fn create(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let role = create_role(&state.db, RoleScope::Global, &body).await?;
    Ok((StatusCode::CREATED, Json(role.document())).into_response())
}

/// `GET /access/api/v1/roles/<r>`.
pub async fn get_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    Ok(Json(
        existing(&state.db, RoleScope::Global, &name)
            .await?
            .document(),
    ))
}

/// `PUT /access/api/v1/roles/<r>`.
pub async fn replace(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let role = replace_role(&state.db, RoleScope::Global, &name, &body).await?;
    super::member_grants::sync_all(&state.db).await?;
    super::member_grants::invalidate(&state);
    Ok(Json(role.document()))
}

/// `DELETE /access/api/v1/roles/<r>`.
pub async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<StatusCode> {
    delete_role(&state.db, RoleScope::Global, &name).await?;
    super::member_grants::sync_all(&state.db).await?;
    super::member_grants::invalidate(&state);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn every_advanced_action_round_trips_and_empty_is_ok() {
        let all = strings(ROLE_ACTIONS);
        assert_eq!(validate_actions(&all).unwrap(), all);
        assert!(validate_actions(&[]).unwrap().is_empty());
        assert_eq!(
            validate_actions(&strings(&["READ_BUILD", "READ_BUILD"])).unwrap(),
            ["READ_BUILD"]
        );
    }

    #[test]
    fn unknown_and_basic_grouping_actions_are_refused() {
        for bad in [
            "NO_SUCH_ACTION",
            "WRITE_APPLICATION",
            "WRITE_ARTIFACT",
            "read_repository",
            "",
        ] {
            let err = validate_actions(&strings(&["READ_REPOSITORY", bad])).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{bad:?}");
        }
    }

    #[test]
    fn create_requires_the_scope_type() {
        let ok = parse_role(
            &obj(json!({"name":"r1","type":"CUSTOM_GLOBAL","description":"d",
                         "environments":["DEV","DEV","PROD"],"actions":["READ_REPOSITORY"]})),
            RoleScope::Global,
            None,
        )
        .unwrap();
        assert_eq!(ok.role_type, "CUSTOM_GLOBAL");
        assert_eq!(ok.environments, ["DEV", "PROD"]);
        assert_eq!(ok.description, "d");
        for t in [
            json!("CUSTOM"),
            json!("PREDEFINED"),
            json!("ADMIN"),
            json!(1),
            Value::Null,
        ] {
            let body = obj(json!({"name":"r1","type":t,"actions":[]}));
            let err = parse_role(&body, RoleScope::Global, None).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{body:?}");
        }
        let project = RoleScope::Project(Uuid::nil());
        assert!(parse_role(&obj(json!({"name":"r","type":"CUSTOM"})), project, None).is_ok());
        assert!(parse_role(
            &obj(json!({"name":"r","type":"CUSTOM_GLOBAL"})),
            project,
            None
        )
        .is_err());
    }

    #[test]
    fn create_refuses_bad_names_and_shapes() {
        for body in [
            json!({"type":"CUSTOM_GLOBAL"}),
            json!({"name":"","type":"CUSTOM_GLOBAL"}),
            json!({"name":"a/b","type":"CUSTOM_GLOBAL"}),
            json!({"name":"r","type":"CUSTOM_GLOBAL","actions":"READ_BUILD"}),
            json!({"name":"r","type":"CUSTOM_GLOBAL","environments":[1]}),
            json!({"name":"r","type":"CUSTOM_GLOBAL","actions":["WRITE_ARTIFACT"]}),
        ] {
            let err = parse_role(&obj(body.clone()), RoleScope::Global, None).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{body}");
        }
    }

    #[test]
    fn replace_takes_the_path_name_and_may_omit_the_type() {
        let r = parse_role(
            &obj(json!({"environments":["DEV"],"actions":[]})),
            RoleScope::Global,
            Some("r1"),
        )
        .unwrap();
        assert_eq!(r.name, "r1");
        assert_eq!(r.role_type, "CUSTOM_GLOBAL");
        let err =
            parse_role(&obj(json!({"name":"other"})), RoleScope::Global, Some("r1")).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(parse_role(&obj(json!({"name":"r1"})), RoleScope::Global, Some("r1")).is_ok());
    }

    #[test]
    fn missing_environments_are_named() {
        let known = strings(&["DEV", "PROD"]);
        assert!(missing_environments(&strings(&["DEV", "PROD"]), &known).is_empty());
        assert_eq!(
            missing_environments(&strings(&["DEV", "NO-SUCH-ENV"]), &known),
            ["NO-SUCH-ENV"]
        );
    }

    #[test]
    fn builtin_roles_cannot_change_and_documents_carry_every_field() {
        let mut role = Role {
            name: "Developer".into(),
            role_type: "PREDEFINED".into(),
            description: "d".into(),
            environments: strings(&["DEV"]),
            actions: strings(&["READ_REPOSITORY"]),
        };
        assert_eq!(
            refuse_builtin(&role).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            role.document(),
            json!({"name":"Developer","description":"d","type":"PREDEFINED",
                   "environments":["DEV"],"actions":["READ_REPOSITORY"]})
        );
        role.role_type = "ADMIN".into();
        assert!(refuse_builtin(&role).is_err());
        role.role_type = "CUSTOM_GLOBAL".into();
        assert!(refuse_builtin(&role).is_ok());
    }

    #[test]
    fn seeded_roles_use_only_upper_case_wire_actions() {
        let seed = include_str!("../../../store/src/seed.sql");
        for line in seed
            .lines()
            .filter(|l| l.starts_with("INSERT INTO \"compat_ax_roles\""))
        {
            let actions = line
                .split('\'')
                .filter(|part| part.starts_with('['))
                .nth(1)
                .unwrap();
            let parsed: Vec<String> = serde_json::from_str(actions).unwrap();
            for action in parsed {
                assert!(
                    ROLE_ACTIONS.contains(&action.as_str()) || pipeline_actions::is_action(&action),
                    "{action}"
                );
            }
        }
        for name in [
            "Developer",
            "Contributor",
            "Viewer",
            "Release Manager",
            "Security Manager",
            "Model Developer",
            "Model Governor",
            "Project Admin",
        ] {
            assert!(seed.contains(&format!("'{name}'")), "{name}");
        }
    }
}
