//! Access v1 global environments (plan task 3.2, REQ-ACCESS-021, and the
//! environment limits of REQ-ACCESS-063):
//!
//! - `GET /access/api/v1/environments` → `[{name}]`, the built-in `DEV` and
//!   `PROD` first, then the custom ones in creation order;
//! - `POST /access/api/v1/environments` `{name}` → `201 {name}`; a taken name
//!   is `409`, a missing or illegal one `400`;
//! - `POST /access/api/v1/environments/<e>/rename` `{new_name}` (or
//!   `newName`) → `200 {name}`; roles that name the environment follow it;
//! - `DELETE /access/api/v1/environments/<e>` → `204`; a built-in one is
//!   `403`, one a role still names `409`, an unknown one `404`;
//! - `GET /access/api/v1/config/environments` → the limits.
//!
//! Rows are `compat_ax_environments` (migration 1000). Every function takes a
//! [`RoleScope`], so project environments (task 3.5) only add routes and the
//! `<key>-` prefix check ([`check_project_prefix`]).

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::AccessError;
use crate::compat::security::{opt_str, parse_object};
use crate::error::AppError;

use super::common::validate_name;
use super::roles::RoleScope;

type AccessResult<T> = Result<T, AccessError>;

pub const ENVIRONMENTS_ENDPOINT: &str = "/access/api/v1/environments";
pub const ENVIRONMENTS_CONFIG_ENDPOINT: &str = "/access/api/v1/config/environments";

/// How many custom global environments may exist (REQ-ACCESS-063).
pub const GLOBAL_ENVIRONMENTS_LIMIT: i64 = 64;
/// How many environments one project may own (REQ-ACCESS-063).
pub const PROJECT_ENVIRONMENTS_LIMIT: i64 = 64;

/// An environment as stored and answered.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct Environment {
    pub name: String,
    pub builtin: bool,
}

impl Environment {
    /// The wire document.
    pub fn document(&self) -> Value {
        json!({ "name": self.name })
    }
}

fn bad_request(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Environment {name} not found"),
    )
}

fn conflict(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::CONFLICT,
        crate::compat::later::access_rules::environment_taken(name),
    )
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

/// The limits document of `GET .../config/environments`.
pub fn limits_document() -> Value {
    json!({
        "globalEnvironmentsLimit": GLOBAL_ENVIRONMENTS_LIMIT,
        "projectEnvironmentsLimit": PROJECT_ENVIRONMENTS_LIMIT,
    })
}

/// A validated environment name: trimmed, non-empty, no illegal character.
pub fn validate_environment_name(name: &str) -> AccessResult<String> {
    let name = name.trim();
    validate_name("Environment", name)?;
    if let Some(m) = crate::compat::later::access_rules::environment_name_too_long(name) {
        return Err(bad_request(m));
    }
    Ok(name.to_string())
}

/// The name of a create body (`{name}`).
pub fn parse_create(body: &Map<String, Value>) -> AccessResult<String> {
    match opt_str(body, "name")? {
        Some(name) => validate_environment_name(name),
        None => Err(bad_request("'name' is required")),
    }
}

/// The new name of a rename body: `new_name`, or `newName` (the stage and UI
/// spelling, REQ-ACCESS-130).
pub fn parse_rename(body: &Map<String, Value>) -> AccessResult<String> {
    let new_name = match opt_str(body, "new_name")? {
        Some(n) => Some(n),
        None => opt_str(body, "newName")?,
    };
    match new_name {
        Some(name) => validate_environment_name(name),
        None => Err(bad_request("'new_name' is required")),
    }
}

/// A project environment must be named `<project key>-<something>`
/// (REQ-ACCESS-026).
pub fn check_project_prefix(project_key: &str, name: &str) -> AccessResult<()> {
    let prefix = format!("{project_key}-");
    if name.len() > prefix.len() && name.starts_with(&prefix) {
        Ok(())
    } else {
        Err(bad_request(format!(
            "Environment name '{name}' must start with the project key prefix '{prefix}'"
        )))
    }
}

/// `403` for a built-in environment (DEV, PROD), which is never renamed or
/// deleted.
pub fn refuse_builtin(env: &Environment) -> AccessResult<()> {
    if env.builtin {
        Err(AccessError::new(
            StatusCode::FORBIDDEN,
            format!(
                "Environment {} is a built-in environment and cannot be changed or deleted",
                env.name
            ),
        ))
    } else {
        Ok(())
    }
}

/// The environments of one scope, in display order.
pub async fn list_environments(db: &StorePool, scope: RoleScope) -> AccessResult<Vec<Environment>> {
    arsenal_store::query_as::<_, Environment>(
        "SELECT name, builtin FROM compat_ax_environments \
         WHERE project_id IS NOT DISTINCT FROM $1 \
         ORDER BY builtin DESC, position, created_at, name",
    )
    .bind(scope.project_id())
    .fetch_all(db)
    .await
    .map_err(db_err)
}

pub async fn find_environment(
    db: &StorePool,
    scope: RoleScope,
    name: &str,
) -> AccessResult<Option<Environment>> {
    arsenal_store::query_as::<_, Environment>(
        "SELECT name, builtin FROM compat_ax_environments \
         WHERE project_id IS NOT DISTINCT FROM $1 AND name = $2",
    )
    .bind(scope.project_id())
    .bind(name)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

async fn existing(db: &StorePool, scope: RoleScope, name: &str) -> AccessResult<Environment> {
    find_environment(db, scope, name)
        .await?
        .ok_or_else(|| not_found(name))
}

/// A name is taken when the scope has it or, for a project environment, a
/// global environment does.
async fn name_taken(db: &StorePool, scope: RoleScope, name: &str) -> AccessResult<bool> {
    // Names are unique ignoring case (REQ-LATER-MISC-032).
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_ax_environments \
         WHERE lower(name) = lower($2) AND (project_id IS NOT DISTINCT FROM $1 OR project_id IS NULL))",
    )
    .bind(scope.project_id())
    .bind(name)
    .fetch_one(db)
    .await
    .map_err(db_err)
}

/// Insert a custom environment (`409` taken, `400` over the limit).
pub async fn create_environment(
    db: &StorePool,
    scope: RoleScope,
    name: &str,
) -> AccessResult<Environment> {
    if name_taken(db, scope, name).await? {
        return Err(conflict(name));
    }
    let (count, next): (i64, i32) = arsenal_store::query_as(
        "SELECT count(*) FILTER (WHERE NOT builtin), COALESCE(max(position), -1) + 1 \
         FROM compat_ax_environments WHERE project_id IS NOT DISTINCT FROM $1",
    )
    .bind(scope.project_id())
    .fetch_one(db)
    .await
    .map_err(db_err)?;
    let limit = match scope {
        RoleScope::Global => GLOBAL_ENVIRONMENTS_LIMIT,
        RoleScope::Project(_) => PROJECT_ENVIRONMENTS_LIMIT,
    };
    if count >= limit {
        return Err(bad_request(format!(
            "The environments limit ({limit}) has been reached"
        )));
    }
    let inserted = arsenal_store::query(
        "INSERT INTO compat_ax_environments (project_id, name, builtin, position) \
         VALUES ($1, $2, false, $3) ON CONFLICT DO NOTHING",
    )
    .bind(scope.project_id())
    .bind(name)
    .bind(next)
    .execute(db)
    .await
    .map_err(db_err)?;
    if inserted.rows_affected() == 0 {
        return Err(conflict(name));
    }
    Ok(Environment {
        name: name.to_string(),
        builtin: false,
    })
}

/// Rename a custom environment; the roles that name it are updated in the
/// same transaction.
pub async fn rename_environment(
    db: &StorePool,
    scope: RoleScope,
    name: &str,
    new_name: &str,
) -> AccessResult<Environment> {
    let current = existing(db, scope, name).await?;
    refuse_builtin(&current)?;
    if new_name == name {
        return Ok(current);
    }
    if !new_name.eq_ignore_ascii_case(name) && name_taken(db, scope, new_name).await? {
        return Err(conflict(new_name));
    }
    let mut tx = db.begin().await.map_err(db_err)?;
    arsenal_store::query(
        "UPDATE compat_ax_environments SET name = $3 \
         WHERE project_id IS NOT DISTINCT FROM $1 AND name = $2",
    )
    .bind(scope.project_id())
    .bind(name)
    .bind(new_name)
    .execute(&mut *tx)
    .await
    .map_err(|e| match &e {
        arsenal_store::Error::Database(d) if d.is_unique_violation() => conflict(new_name),
        _ => db_err(e),
    })?;
    // A global environment may be named by global and project roles; a
    // project environment only by that project's roles.
    arsenal_store::query(
        "UPDATE compat_ax_roles \
         SET environments = array_replace(environments, $2, $3), updated_at = now() \
         WHERE $2 = ANY(environments) AND ($1::uuid IS NULL OR project_id = $1)",
    )
    .bind(scope.project_id())
    .bind(name)
    .bind(new_name)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Environment {
        name: new_name.to_string(),
        builtin: false,
    })
}

/// Delete a custom environment (`404` unknown, `403` built-in, `409` while a
/// role still names it).
pub async fn delete_environment(db: &StorePool, scope: RoleScope, name: &str) -> AccessResult<()> {
    let current = existing(db, scope, name).await?;
    refuse_builtin(&current)?;
    // A repository still assigned to it blocks the delete (REQ-LATER-MISC-032).
    let attached: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_repo_config WHERE config -> 'environments' ? $1)",
    )
    .bind(name)
    .fetch_one(db)
    .await
    .map_err(db_err)?;
    if attached {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            crate::compat::later::access_rules::environment_attached(name),
        ));
    }
    let referenced: Vec<String> = arsenal_store::query_scalar(
        "SELECT name FROM compat_ax_roles \
         WHERE $2 = ANY(environments) AND ($1::uuid IS NULL OR project_id = $1) \
         ORDER BY name",
    )
    .bind(scope.project_id())
    .bind(name)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    if !referenced.is_empty() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!(
                "Environment {name} is used by role(s): {}",
                referenced.join(", ")
            ),
        ));
    }
    arsenal_store::query(
        "DELETE FROM compat_ax_environments \
         WHERE project_id IS NOT DISTINCT FROM $1 AND name = $2 AND NOT builtin",
    )
    .bind(scope.project_id())
    .bind(name)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// The global environment routes and the environment limits.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(ENVIRONMENTS_ENDPOINT, get(list).post(create))
        .route("/access/api/v1/environments/{name}", delete(remove))
        .route("/access/api/v1/environments/{name}/rename", post(rename))
        .route(ENVIRONMENTS_CONFIG_ENDPOINT, get(limits))
}

/// `GET /access/api/v1/environments`: any authenticated caller.
pub async fn list(
    State(state): State<SharedState>,
    CompatUser(_): CompatUser,
) -> AccessResult<Json<Value>> {
    let envs = list_environments(&state.db, RoleScope::Global).await?;
    Ok(Json(Value::Array(
        envs.iter().map(Environment::document).collect(),
    )))
}

/// `POST /access/api/v1/environments`.
pub async fn create(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let name = parse_create(&parse_object(&body)?)?;
    let env = create_environment(&state.db, RoleScope::Global, &name).await?;
    Ok((StatusCode::CREATED, Json(env.document())).into_response())
}

/// `POST /access/api/v1/environments/<e>/rename`.
pub async fn rename(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let new_name = parse_rename(&parse_object(&body)?)?;
    let env = rename_environment(&state.db, RoleScope::Global, &name, &new_name).await?;
    Ok(Json(env.document()))
}

/// `DELETE /access/api/v1/environments/<e>`.
pub async fn remove(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<StatusCode> {
    delete_environment(&state.db, RoleScope::Global, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /access/api/v1/config/environments`.
pub async fn limits(CompatUser(_): CompatUser) -> Json<Value> {
    Json(limits_document())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn create_body_needs_a_legal_name() {
        assert_eq!(parse_create(&obj(json!({"name":" QA "}))).unwrap(), "QA");
        for bad in [
            json!({}),
            json!({"name":""}),
            json!({"name":"  "}),
            json!({"name":"a/b"}),
            json!({"name":7}),
        ] {
            let err = parse_create(&obj(bad.clone())).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn rename_accepts_both_spellings_and_prefers_new_name() {
        assert_eq!(parse_rename(&obj(json!({"new_name":"A"}))).unwrap(), "A");
        assert_eq!(parse_rename(&obj(json!({"newName":"B"}))).unwrap(), "B");
        assert_eq!(
            parse_rename(&obj(json!({"new_name":"A","newName":"B"}))).unwrap(),
            "A"
        );
        for bad in [json!({}), json!({"name":"A"}), json!({"new_name":"x|y"})] {
            let err = parse_rename(&obj(bad.clone())).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn project_environments_carry_the_key_prefix() {
        assert!(check_project_prefix("p1", "p1-qa").is_ok());
        for bad in ["qa", "p1-", "p1qa", "p2-qa", "P1-qa"] {
            let err = check_project_prefix("p1", bad).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn builtin_environments_are_refused_with_403() {
        let dev = Environment {
            name: "DEV".into(),
            builtin: true,
        };
        assert_eq!(
            refuse_builtin(&dev).unwrap_err().status,
            StatusCode::FORBIDDEN
        );
        let qa = Environment {
            name: "QA".into(),
            builtin: false,
        };
        assert!(refuse_builtin(&qa).is_ok());
        assert_eq!(qa.document(), json!({"name":"QA"}));
    }

    #[test]
    fn limits_are_numbers() {
        let doc = limits_document();
        assert!(doc["globalEnvironmentsLimit"].is_number());
        assert!(doc["projectEnvironmentsLimit"].is_number());
    }
}
