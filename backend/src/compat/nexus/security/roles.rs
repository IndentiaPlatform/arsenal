//! `/v1/security/roles` over the native `roles` table
//! (REQ-NEXUS-SECURITY-008..012, groundwork for 026).
//!
//! A Nexus role is a native `roles` row (`name` = the Nexus role id,
//! `description`) plus its `nexus_role_config` side row (migration 641:
//! display name, source, privilege names, child role ids, read-only flag).
//! User membership is the native `user_roles`, so deleting a role removes it
//! from every user through the foreign key. Native-only roles (no side row)
//! are not Nexus roles: they are not listed, but their names are taken.
//!
//! Every change re-projects the Nexus grants onto the native permission rows
//! ([`super::reproject`]); the Nexus privilege engine itself reads the roles
//! fresh on each request ([`crate::compat::nexus::authz::NativeCatalog`]).

use std::collections::{HashMap, HashSet};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{self, NexusJson, Violations};

use super::users::{SOURCE_DEFAULT, SOURCE_LDAP};

pub const ROLES: &str = "/service/rest/v1/security/roles";
pub const ROLE: &str = "/service/rest/v1/security/roles/{id}";
pub const ASSIGNABLE: &str = "/service/rest/v1/security/roles/assignable";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(ROLES, get(list_roles).post(create_role))
        .route(ASSIGNABLE, get(assignable_roles))
        .route(ROLE, get(get_role).put(update_role).delete(delete_role))
}

/// `RoleXOResponse`: exactly the fields Nexus renders, in its order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, arsenal_store::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ApiRole {
    pub id: String,
    pub source: String,
    pub name: String,
    pub description: String,
    pub read_only: bool,
    pub privileges: Vec<String>,
    pub roles: Vec<String>,
}

/// `RoleXORequest` (create and update).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleRequest {
    pub id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub privileges: Option<Vec<String>>,
    pub roles: Option<Vec<String>>,
}

impl RoleRequest {
    /// Bean validation: `@NotEmpty id, name` (`RoleXORequest.<op>.arg1.<f>`).
    pub fn validate(&self, op: &str) -> NexusResult<()> {
        let mut v = Violations::new(format!("RoleXORequest.{op}.arg1"));
        v.not_empty("id", self.id.as_deref())
            .not_empty("name", self.name.as_deref());
        v.finish()
    }

    fn privileges(&self) -> Vec<String> {
        dedup(self.privileges.clone().unwrap_or_default())
    }

    fn child_roles(&self) -> Vec<String> {
        dedup(self.roles.clone().unwrap_or_default())
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct SourceQuery {
    pub source: Option<String>,
}

/// The role source asked for: `default` (also when absent), `LDAP` (holds
/// no roles), or the `400 Source '<s>' not found.` error.
pub fn check_source(source: Option<&str>) -> NexusResult<&'static str> {
    match source.filter(|s| !s.is_empty()) {
        None | Some(SOURCE_DEFAULT) => Ok(SOURCE_DEFAULT),
        Some(SOURCE_LDAP) => Ok(SOURCE_LDAP),
        Some(other) => Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            format!("Source '{other}' not found."),
        )),
    }
}

fn dedup(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|i| seen.insert(i.clone()))
        .collect()
}

fn not_found(id: &str) -> NexusError {
    NexusError::star(StatusCode::NOT_FOUND, format!("Role '{id}' not found."))
}

fn read_only(id: &str) -> NexusError {
    NexusError::star(
        StatusCode::BAD_REQUEST,
        format!("Role '{id}' is internal and cannot be modified or deleted."),
    )
}

fn self_contained(id: &str) -> NexusError {
    NexusError::star(
        StatusCode::BAD_REQUEST,
        format!(
            "Role '{id}' cannot contain itself either directly or indirectly through child roles."
        ),
    )
}

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

/// Whether `id` would reach itself through `children`, given every other
/// role's child list in `graph` (cycle-safe; unknown roles end a path).
pub fn contains_itself(
    id: &str,
    children: &[String],
    graph: &HashMap<String, Vec<String>>,
) -> bool {
    let mut seen = HashSet::new();
    let mut stack: Vec<&str> = children.iter().map(String::as_str).collect();
    while let Some(r) = stack.pop() {
        if r == id {
            return true;
        }
        if !seen.insert(r) {
            continue;
        }
        if let Some(next) = graph.get(r) {
            stack.extend(next.iter().map(String::as_str));
        }
    }
    false
}

// ------------------------------------------------------------------ storage

const ROLE_SELECT: &str = "SELECT r.name AS id, c.source, c.name, \
        COALESCE(r.description, r.name) AS description, c.read_only, \
        c.privileges, c.child_roles AS roles \
     FROM roles r JOIN nexus_role_config c ON c.role_id = r.id \
     WHERE ($1::text IS NULL OR r.name = $1) ORDER BY r.name";

/// The Nexus roles (all, or the one named `id`).
pub async fn load(
    db: &arsenal_store::StorePool,
    id: Option<&str>,
) -> Result<Vec<ApiRole>, arsenal_store::Error> {
    arsenal_store::query_as::<_, ApiRole>(ROLE_SELECT)
        .bind(id)
        .fetch_all(db)
        .await
}

async fn load_one(db: &arsenal_store::StorePool, id: &str) -> NexusResult<ApiRole> {
    load(db, Some(id))
        .await
        .map_err(db_err)?
        .pop()
        .ok_or_else(|| not_found(id))
}

/// Whether a native role named `id` exists (Nexus role or not).
async fn native_exists(db: &arsenal_store::StorePool, id: &str) -> NexusResult<bool> {
    arsenal_store::query_scalar("SELECT EXISTS (SELECT 1 FROM roles WHERE name = $1)")
        .bind(id)
        .fetch_one(db)
        .await
        .map_err(db_err)
}

/// Whether the privilege named `name` exists: stored, built-in, or
/// generated for a live repository of that format (N4.3).
pub async fn privilege_exists(db: &arsenal_store::StorePool, name: &str) -> NexusResult<bool> {
    Ok(super::privileges::lookup(db, name)
        .await
        .map_err(db_err)?
        .is_some())
}

/// The first of `children` that is not a Nexus role.
async fn first_unknown_role(
    db: &arsenal_store::StorePool,
    children: &[String],
) -> NexusResult<Option<String>> {
    let known: Vec<String> = arsenal_store::query_scalar(
        "SELECT r.name FROM roles r JOIN nexus_role_config c ON c.role_id = r.id \
         WHERE r.name = ANY($1)",
    )
    .bind(children)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(children.iter().find(|c| !known.contains(c)).cloned())
}

/// Every Nexus role's child list.
async fn role_graph(db: &arsenal_store::StorePool) -> NexusResult<HashMap<String, Vec<String>>> {
    let rows: Vec<(String, Vec<String>)> = arsenal_store::query_as(
        "SELECT r.name, c.child_roles FROM roles r JOIN nexus_role_config c ON c.role_id = r.id",
    )
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(rows.into_iter().collect())
}

// ----------------------------------------------------------------- handlers

async fn list_roles(
    State(state): State<SharedState>,
    Query(q): Query<SourceQuery>,
) -> NexusResult<Response> {
    if check_source(q.source.as_deref())? == SOURCE_LDAP {
        return Ok(json::pretty::<[ApiRole]>(&[]));
    }
    let roles = load(&state.db, None).await.map_err(db_err)?;
    Ok(json::pretty(&roles))
}

async fn assignable_roles(State(state): State<SharedState>) -> NexusResult<Response> {
    let roles = load(&state.db, None).await.map_err(db_err)?;
    Ok(json::pretty(&roles))
}

async fn get_role(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    Query(q): Query<SourceQuery>,
) -> NexusResult<Response> {
    if check_source(q.source.as_deref())? == SOURCE_LDAP {
        return Err(not_found(&id));
    }
    Ok(json::pretty(&load_one(&state.db, &id).await?))
}

async fn create_role(
    State(state): State<SharedState>,
    NexusJson(body): NexusJson<RoleRequest>,
) -> NexusResult<Response> {
    body.validate("create")?;
    let id = body.id.clone().unwrap_or_default();
    let name = body.name.clone().unwrap_or_default();
    if native_exists(&state.db, &id).await? {
        return Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            format!("Role '{id}' already exists, use a unique roleId."),
        ));
    }
    let privileges = body.privileges();
    for p in &privileges {
        if !privilege_exists(&state.db, p).await? {
            return Err(NexusError::star(
                StatusCode::BAD_REQUEST,
                format!("Privilege '{p}' contained in role '{id}' not found."),
            ));
        }
    }
    let children = body.child_roles();
    if let Some(r) = first_unknown_role(&state.db, &children).await? {
        return Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            format!("Role '{r}' contained in role '{id}' not found."),
        ));
    }
    let description = body.description.clone();

    let mut tx = state.db.begin().await.map_err(db_err)?;
    let role_id: Uuid = arsenal_store::query_scalar(
        "INSERT INTO roles (name, description, is_system) VALUES ($1, $2, false) RETURNING id",
    )
    .bind(&id)
    .bind(&description)
    .fetch_one(&mut *tx)
    .await
    .map_err(
        |e| match e.as_database_error().and_then(|d| d.constraint()) {
            Some(_) => NexusError::star(
                StatusCode::BAD_REQUEST,
                format!("Role '{id}' already exists, use a unique roleId."),
            ),
            None => db_err(e),
        },
    )?;
    arsenal_store::query(
        "INSERT INTO nexus_role_config (role_id, name, source, privileges, child_roles) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(role_id)
    .bind(&name)
    .bind(SOURCE_DEFAULT)
    .bind(&privileges)
    .bind(&children)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    super::reproject(&state).await;
    Ok(json::pretty(&load_one(&state.db, &id).await?))
}

async fn update_role(
    State(state): State<SharedState>,
    Path(path_id): Path<String>,
    NexusJson(body): NexusJson<RoleRequest>,
) -> NexusResult<Response> {
    body.validate("update")?;
    let id = body.id.clone().unwrap_or_default();
    if id != path_id {
        return Err(NexusError::star(
            StatusCode::CONFLICT,
            format!("The Role id '{id}' does not match the id used in the path '{path_id}'."),
        ));
    }
    let current = load_one(&state.db, &id).await?;
    if current.read_only {
        return Err(read_only(&id));
    }
    // Unknown privileges are dropped on update (unlike create).
    let mut privileges = Vec::new();
    for p in body.privileges() {
        if privilege_exists(&state.db, &p).await? {
            privileges.push(p);
        }
    }
    let children = body.child_roles();
    if contains_itself(&id, &children, &role_graph(&state.db).await?) {
        return Err(self_contained(&id));
    }
    if let Some(r) = first_unknown_role(&state.db, &children).await? {
        return Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            format!("Role '{r}' contained in role '{id}' not found."),
        ));
    }
    let description = body.description.clone();
    let name = body.name.clone().unwrap_or_default();

    let mut tx = state.db.begin().await.map_err(db_err)?;
    arsenal_store::query("UPDATE roles SET description = $2, updated_at = NOW() WHERE name = $1")
        .bind(&id)
        .bind(&description)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    arsenal_store::query(
        "UPDATE nexus_role_config c SET name = $2, privileges = $3, child_roles = $4, \
             updated_at = NOW() \
         FROM roles r WHERE r.id = c.role_id AND r.name = $1",
    )
    .bind(&id)
    .bind(&name)
    .bind(&privileges)
    .bind(&children)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    super::reproject(&state).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_role(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> NexusResult<Response> {
    let current = load_one(&state.db, &id).await?;
    if current.read_only {
        return Err(read_only(&id));
    }
    let mut tx = state.db.begin().await.map_err(db_err)?;
    // Users lose it through the `user_roles` foreign key; parent roles
    // drop it from their child lists.
    arsenal_store::query(
        "UPDATE nexus_role_config SET child_roles = array_remove(child_roles, $1), \
             updated_at = NOW() WHERE $1 = ANY(child_roles)",
    )
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    arsenal_store::query("DELETE FROM roles WHERE name = $1 AND NOT is_system")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    super::reproject(&state).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn entries(err: NexusError) -> Vec<(String, String)> {
        err.into_entries()
            .into_iter()
            .map(|e| (e.id, e.message))
            .collect()
    }

    #[test]
    fn role_object_has_exactly_the_nexus_fields_in_order() {
        let r = ApiRole {
            id: "r".into(),
            source: "default".into(),
            name: "R".into(),
            description: "r".into(),
            read_only: false,
            privileges: vec![],
            roles: vec![],
        };
        let s = json::to_pretty_string(&r);
        let keys: Vec<&str> = s
            .lines()
            .filter_map(|l| l.trim().strip_prefix('"'))
            .filter_map(|l| l.split('"').next())
            .collect();
        assert_eq!(
            keys,
            [
                "id",
                "source",
                "name",
                "description",
                "readOnly",
                "privileges",
                "roles"
            ]
        );
    }

    #[test]
    fn validation_reports_every_empty_field() {
        let mut e = entries(RoleRequest::default().validate("create").unwrap_err());
        e.sort();
        assert_eq!(
            e,
            [
                (
                    "RoleXORequest.create.arg1.id".to_string(),
                    "must not be empty".to_string()
                ),
                (
                    "RoleXORequest.create.arg1.name".to_string(),
                    "must not be empty".to_string()
                ),
            ]
        );
        let ok = RoleRequest {
            id: Some("r".into()),
            name: Some("n".into()),
            ..Default::default()
        };
        assert!(ok.validate("create").is_ok());
        let blank = RoleRequest {
            id: Some(String::new()),
            name: Some("n".into()),
            ..Default::default()
        };
        assert_eq!(
            entries(blank.validate("update").unwrap_err()),
            [(
                "RoleXORequest.update.arg1.id".to_string(),
                "must not be empty".to_string()
            )]
        );
    }

    #[test]
    fn sources() {
        assert_eq!(check_source(None).unwrap(), SOURCE_DEFAULT);
        assert_eq!(check_source(Some("")).unwrap(), SOURCE_DEFAULT);
        assert_eq!(check_source(Some("default")).unwrap(), SOURCE_DEFAULT);
        assert_eq!(check_source(Some("LDAP")).unwrap(), SOURCE_LDAP);
        let e = check_source(Some("bogus")).unwrap_err();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            entries(e),
            [("*".to_string(), "\"Source 'bogus' not found.\"".to_string())]
        );
    }

    #[test]
    fn duplicates_are_dropped_in_order() {
        let r = RoleRequest {
            privileges: Some(vec!["b".into(), "a".into(), "b".into()]),
            ..Default::default()
        };
        assert_eq!(r.privileges(), ["b", "a"]);
        assert!(r.child_roles().is_empty());
    }

    #[test]
    fn cycle_detection() {
        let g: HashMap<String, Vec<String>> = [
            ("a".to_string(), vec!["b".to_string()]),
            ("b".to_string(), vec!["c".to_string()]),
            ("c".to_string(), vec![]),
            ("x".to_string(), vec!["y".to_string()]),
            ("y".to_string(), vec!["x".to_string()]),
        ]
        .into_iter()
        .collect();
        // c gaining a would close a -> b -> c -> a
        assert!(contains_itself("c", &["a".into()], &g));
        assert!(contains_itself("c", &["c".into()], &g));
        assert!(!contains_itself("a", &["c".into()], &g));
        // an existing unrelated cycle does not loop forever
        assert!(!contains_itself("a", &["x".into()], &g));
        assert!(!contains_itself("a", &["unknown".into()], &g));
    }

    #[test]
    fn error_texts() {
        assert_eq!(
            entries(not_found("r")),
            [("*".to_string(), "\"Role 'r' not found.\"".to_string())]
        );
        assert_eq!(
            entries(read_only("nx-admin")),
            [(
                "*".to_string(),
                "\"Role 'nx-admin' is internal and cannot be modified or deleted.\"".to_string()
            )]
        );
        assert_eq!(self_contained("r").status(), StatusCode::BAD_REQUEST);
    }
}
