//! Access v1 projects (plan task 3.3, REQ-ACCESS-022, 023, 030):
//!
//! - `POST /access/api/v1/projects` → `201` with the project document, the
//!   defaults filled in (`storage_quota_bytes:-1`, `soft_limit:false`,
//!   `storage_quota_email_notification:true`, every `admin_privileges` flag
//!   true); a bad key is `400`, a taken one `409`;
//! - `GET|PUT|DELETE /access/api/v1/projects/<k>`; PUT merges the given
//!   fields; DELETE answers `204` and refuses (`400`, listing them) a project
//!   that still holds repositories;
//! - `GET /access/api/v1/projects` → `[project]`;
//! - `GET /access/api/v2/projects?role_name=<r>` → the projects in which the
//!   caller (directly or through a group) holds role `<r>`; without
//!   `role_name` it is `400`.
//!
//! A project is the native `projects` row (key, name, description,
//! `quota_bytes`) plus `compat_ax_project_config` (migrations 1000, 1001).
//! Every route is admin-only for now; project admins arrive with members
//! (task 3.4). Other waves that keep per-project rows clean up through
//! [`on_delete_hooks`].

use arsenal_store::{Graph, StorePool, Transaction};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::compat::security::{opt_bool, opt_str, parse_object};
use crate::error::AppError;

type AccessResult<T> = Result<T, AccessError>;

pub const PROJECTS_ENDPOINT: &str = "/access/api/v1/projects";
pub const PROJECTS_V2_ENDPOINT: &str = "/access/api/v2/projects";

/// Longest accepted project key.
pub const PROJECT_KEY_MAX_LEN: usize = 32;

/// The `admin_privileges` flags a project starts with (all granted).
pub const DEFAULT_ADMIN_PRIVILEGES: [&str; 3] =
    ["manage_members", "manage_resources", "index_resources"];

fn bad_request(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

/// The original's wording for an unknown project (REQ-ACCESS-060, 066).
pub fn project_not_found(key: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Could not find project `{key}`"),
    )
}

fn conflict(key: &str) -> AccessError {
    AccessError::new(
        StatusCode::CONFLICT,
        format!("Project with key '{key}' already exists"),
    )
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

/// A project key: starts with a lowercase letter, then lowercase letters,
/// digits and `-`, 2 to [`PROJECT_KEY_MAX_LEN`] characters (REQ-ACCESS-023).
pub fn validate_project_key(key: &str) -> AccessResult<()> {
    let mut chars = key.chars();
    let starts_ok = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !starts_ok || !rest_ok {
        return Err(bad_request(format!(
            "Project key '{key}' must start with a lowercase letter and contain only lowercase letters, digits and '-'"
        )));
    }
    if key.len() < 2 || key.len() > PROJECT_KEY_MAX_LEN {
        return Err(bad_request(format!(
            "Project key '{key}' must be 2 to {PROJECT_KEY_MAX_LEN} characters long"
        )));
    }
    Ok(())
}

/// A project as stored and answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub id: Uuid,
    pub key: String,
    pub display_name: String,
    pub description: String,
    /// `-1` means "no quota" (native `quota_bytes` NULL).
    pub storage_quota_bytes: i64,
    pub soft_limit: bool,
    pub storage_quota_email_notification: bool,
    pub admin_privileges: Map<String, Value>,
}

impl Project {
    /// The wire document.
    pub fn document(&self) -> Value {
        json!({
            "project_key": self.key,
            "display_name": self.display_name,
            "description": self.description,
            "admin_privileges": Value::Object(self.admin_privileges.clone()),
            "storage_quota_bytes": self.storage_quota_bytes,
            "soft_limit": self.soft_limit,
            "storage_quota_email_notification": self.storage_quota_email_notification,
        })
    }

    fn native_quota(&self) -> Option<i64> {
        (self.storage_quota_bytes >= 0).then_some(self.storage_quota_bytes)
    }
}

/// The default `admin_privileges`: every flag granted.
pub fn default_admin_privileges() -> Map<String, Value> {
    DEFAULT_ADMIN_PRIVILEGES
        .iter()
        .map(|k| (k.to_string(), Value::Bool(true)))
        .collect()
}

/// `admin_privileges` of a body: an object of booleans, laid over `base`
/// (REQ-ACCESS-030 stores what is given, per-type flags included).
pub fn merge_admin_privileges(
    base: &Map<String, Value>,
    body: &Map<String, Value>,
) -> AccessResult<Map<String, Value>> {
    let mut merged = base.clone();
    match body.get("admin_privileges") {
        None | Some(Value::Null) => {}
        Some(Value::Object(given)) => {
            for (k, v) in given {
                if !v.is_boolean() {
                    return Err(bad_request(format!(
                        "'admin_privileges.{k}' must be a boolean"
                    )));
                }
                merged.insert(k.clone(), v.clone());
            }
        }
        Some(_) => return Err(bad_request("'admin_privileges' must be an object")),
    }
    Ok(merged)
}

/// `storage_quota_bytes`: an integer, `-1` (no quota) or more.
fn opt_quota(body: &Map<String, Value>) -> AccessResult<Option<i64>> {
    match body.get("storage_quota_bytes") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_i64() {
            Some(n) if n >= -1 => match crate::compat::later::access_rules::quota_below_floor(n) {
                Some(m) => Err(bad_request(m)),
                None => Ok(Some(n)),
            },
            _ => Err(bad_request(
                "'storage_quota_bytes' must be -1 or a non-negative integer",
            )),
        },
    }
}

/// Lay the fields of a create or update body over `project`. The key is
/// never changed here (a body `project_key` that differs is refused).
pub fn apply_body(project: &mut Project, body: &Map<String, Value>) -> AccessResult<()> {
    if let Some(key) = opt_str(body, "project_key")? {
        if key != project.key {
            return Err(bad_request(
                crate::compat::later::access_rules::PROJECT_KEY_MISMATCH,
            ));
        }
    }
    if let Some(name) = opt_str(body, "display_name")? {
        let name = name.trim();
        if name.is_empty() {
            return Err(bad_request("'display_name' must not be empty"));
        }
        project.display_name = name.to_string();
    }
    if let Some(d) = opt_str(body, "description")? {
        project.description = d.to_string();
    }
    if let Some(q) = opt_quota(body)? {
        project.storage_quota_bytes = q;
    }
    if let Some(b) = opt_bool(body, "soft_limit")? {
        project.soft_limit = b;
    }
    if let Some(b) = opt_bool(body, "storage_quota_email_notification")? {
        project.storage_quota_email_notification = b;
    }
    project.admin_privileges = merge_admin_privileges(&project.admin_privileges, body)?;
    Ok(())
}

/// A new project from a create body: key validated, defaults filled in.
pub fn parse_create(body: &Map<String, Value>) -> AccessResult<Project> {
    let key = opt_str(body, "project_key")?
        .ok_or_else(|| bad_request("'project_key' is required"))?
        .to_string();
    validate_project_key(&key)?;
    if opt_str(body, "display_name")?.is_none() {
        return Err(bad_request("'display_name' is required"));
    }
    let mut project = Project {
        id: Uuid::nil(),
        key,
        display_name: String::new(),
        description: String::new(),
        storage_quota_bytes: -1,
        soft_limit: false,
        storage_quota_email_notification: true,
        admin_privileges: default_admin_privileges(),
    };
    apply_body(&mut project, body)?;
    Ok(project)
}

type ProjectRow = (
    Uuid,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<bool>,
    Option<bool>,
    Option<Value>,
);

/// The project select, as a macro so every query stays a `&'static str`.
macro_rules! select_project {
    ($($tail:literal),*) => {
        concat!(
            "SELECT p.id, p.key, p.name, p.description, p.quota_bytes, \
               c.soft_limit, c.storage_quota_email_notification, c.admin_privileges \
             FROM projects p LEFT JOIN compat_ax_project_config c ON c.project_id = p.id ",
            $($tail),*
        )
    };
}

fn from_row(row: ProjectRow) -> Project {
    let (id, key, name, description, quota, soft, mail, privileges) = row;
    // A native project without a config row reads with the defaults.
    let admin_privileges = match privileges {
        Some(Value::Object(m)) if !m.is_empty() => m,
        _ => default_admin_privileges(),
    };
    Project {
        id,
        key,
        display_name: name,
        description: description.unwrap_or_default(),
        storage_quota_bytes: quota.unwrap_or(-1),
        soft_limit: soft.unwrap_or(false),
        storage_quota_email_notification: mail.unwrap_or(true),
        admin_privileges,
    }
}

/// Every Access project. Native keys an Access key cannot have (the
/// `_default` placeholder) are left out.
pub async fn list_projects(db: &StorePool) -> AccessResult<Vec<Project>> {
    let rows: Vec<ProjectRow> =
        arsenal_store::query_as(select_project!("WHERE p.key ~ '^[a-z]' ORDER BY p.key"))
            .fetch_all(db)
            .await
            .map_err(db_err)?;
    Ok(rows.into_iter().map(from_row).collect())
}

pub async fn find_project(db: &StorePool, key: &str) -> AccessResult<Option<Project>> {
    let row: Option<ProjectRow> = arsenal_store::query_as(select_project!("WHERE p.key = $1"))
        .bind(key)
        .fetch_optional(db)
        .await
        .map_err(db_err)?;
    Ok(row.map(from_row))
}

/// The project with key `key`, or `404` "Could not find project".
pub async fn existing_project(db: &StorePool, key: &str) -> AccessResult<Project> {
    find_project(db, key)
        .await?
        .ok_or_else(|| project_not_found(key))
}

async fn write_config(tx: &mut Transaction<'_, Graph>, p: &Project) -> AccessResult<()> {
    arsenal_store::query(
        "INSERT INTO compat_ax_project_config \
           (project_id, soft_limit, storage_quota_email_notification, admin_privileges, updated_at) \
         VALUES ($1, $2, $3, $4, now()) \
         ON CONFLICT (project_id) DO UPDATE SET soft_limit = EXCLUDED.soft_limit, \
           storage_quota_email_notification = EXCLUDED.storage_quota_email_notification, \
           admin_privileges = EXCLUDED.admin_privileges, updated_at = now()",
    )
    .bind(p.id)
    .bind(p.soft_limit)
    .bind(p.storage_quota_email_notification)
    .bind(Value::Object(p.admin_privileges.clone()))
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Insert a project (`409` when the key is taken).
pub async fn create_project(db: &StorePool, mut project: Project) -> AccessResult<Project> {
    let mut tx = db.begin().await.map_err(db_err)?;
    let id: Option<Uuid> = arsenal_store::query_scalar(
        "INSERT INTO projects (key, name, description, quota_bytes) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (key) DO NOTHING RETURNING id",
    )
    .bind(&project.key)
    .bind(&project.display_name)
    .bind(&project.description)
    .bind(project.native_quota())
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    project.id = id.ok_or_else(|| conflict(&project.key))?;
    write_config(&mut tx, &project).await?;
    tx.commit().await.map_err(db_err)?;
    Ok(project)
}

/// Store an updated project (native row and config row).
pub async fn update_project(db: &StorePool, project: &Project) -> AccessResult<()> {
    let mut tx = db.begin().await.map_err(db_err)?;
    arsenal_store::query(
        "UPDATE projects SET name = $2, description = $3, quota_bytes = $4, updated_at = now() \
         WHERE id = $1",
    )
    .bind(project.id)
    .bind(&project.display_name)
    .bind(&project.description)
    .bind(project.native_quota())
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    write_config(&mut tx, project).await?;
    tx.commit().await.map_err(db_err)
}

/// The `400` for a project that still holds repositories (REQ-ACCESS-027),
/// or `None` when it holds none.
pub fn still_holds(key: &str, repositories: &[String]) -> Option<AccessError> {
    (!repositories.is_empty()).then(|| {
        bad_request(format!(
            "Project '{key}' cannot be deleted while it holds resources: repositories [{}]",
            repositories.join(", ")
        ))
    })
}

/// Cleanup of per-project rows that live outside this module, run inside
/// the delete transaction before the project row goes. Rows with an
/// `ON DELETE CASCADE` foreign key need no entry here; other waves (stages,
/// lifecycles) add their cleanup as one call each (coordination table of
/// `compat/PLAN-access.md`).
pub async fn on_delete_hooks(
    tx: &mut Transaction<'_, Graph>,
    project_id: Uuid,
) -> AccessResult<()> {
    // Native project membership grants (`permissions`, target_type
    // 'project') have no foreign key to the project.
    arsenal_store::query(
        "DELETE FROM permissions WHERE target_type = 'project' AND target_id = $1",
    )
    .bind(project_id)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    // The project's stages, lifecycle and event subscriptions go with the
    // project row: the lifecycle wave's trigger `compat_lc_project_deleted`
    // (migration 803) removes them, whichever API deletes the project.
    Ok(())
}

/// Delete an empty project (`404` unknown, `400` while it holds
/// repositories).
pub async fn delete_project(db: &StorePool, key: &str) -> AccessResult<()> {
    let project = existing_project(db, key).await?;
    let repositories: Vec<String> = arsenal_store::query_scalar(
        // A repository whose delete job is still running (`~deleting~...`)
        // is already gone for the API.
        "SELECT key FROM repositories WHERE project_id = $1 AND key NOT LIKE '~%' ORDER BY key",
    )
    .bind(project.id)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    if let Some(refusal) = still_holds(key, &repositories) {
        return Err(refusal);
    }
    let mut tx = db.begin().await.map_err(db_err)?;
    on_delete_hooks(&mut tx, project.id).await?;
    arsenal_store::query("DELETE FROM projects WHERE id = $1")
        .bind(project.id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)
}

/// The projects in which `user_id` holds `role`, directly or through one of
/// its groups.
pub async fn projects_with_role(
    db: &StorePool,
    user_id: Uuid,
    role: &str,
) -> AccessResult<Vec<Project>> {
    let rows: Vec<ProjectRow> = arsenal_store::query_as(select_project!(
        "WHERE p.key ~ '^[a-z]' AND EXISTS ( \
           SELECT 1 FROM compat_ax_project_members m \
           WHERE m.project_id = p.id AND $2 = ANY(m.roles) AND ( \
             m.user_id = $1 OR m.group_id IN \
               (SELECT group_id FROM user_group_members WHERE user_id = $1))) \
         ORDER BY p.key"
    ))
    .bind(user_id)
    .bind(role)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(rows.into_iter().map(from_row).collect())
}

/// The project routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(PROJECTS_ENDPOINT, get(list).post(create))
        .route(
            "/access/api/v1/projects/{key}",
            get(read).put(replace).delete(remove),
        )
        .route(PROJECTS_V2_ENDPOINT, get(list_v2))
}

fn documents(projects: &[Project]) -> Json<Value> {
    Json(Value::Array(
        projects.iter().map(Project::document).collect(),
    ))
}

/// `GET /access/api/v1/projects`.
pub async fn list(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    Ok(documents(&list_projects(&state.db).await?))
}

/// `POST /access/api/v1/projects`.
pub async fn create(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let project = parse_create(&parse_object(&body)?)?;
    let project = create_project(&state.db, project).await?;
    Ok((StatusCode::CREATED, Json(project.document())).into_response())
}

/// `GET /access/api/v1/projects/<k>`.
pub async fn read(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    Ok(Json(existing_project(&state.db, &key).await?.document()))
}

/// `PUT /access/api/v1/projects/<k>`: the given fields replace the stored
/// ones; absent fields keep their value.
pub async fn replace(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let body = parse_object(&body)?;
    let mut project = existing_project(&state.db, &key).await?;
    apply_body(&mut project, &body)?;
    update_project(&state.db, &project).await?;
    Ok(Json(project.document()))
}

/// `DELETE /access/api/v1/projects/<k>`.
pub async fn remove(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<StatusCode> {
    delete_project(&state.db, &key).await?;
    // Inherited project grants just went away.
    state.permission_service.invalidate_cache();
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Default, Deserialize)]
pub struct V2Query {
    pub role_name: Option<String>,
}

/// The role of a v2 list query; it is required (REQ-ACCESS-022).
pub fn v2_role(query: &V2Query) -> AccessResult<&str> {
    query
        .role_name
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .ok_or_else(|| bad_request("Query parameter 'role_name' is required"))
}

/// `GET /access/api/v2/projects?role_name=<r>`.
pub async fn list_v2(
    State(state): State<SharedState>,
    CompatAdmin(admin): CompatAdmin,
    Query(query): Query<V2Query>,
) -> AccessResult<Json<Value>> {
    let role = v2_role(&query)?;
    Ok(documents(
        &projects_with_role(&state.db, admin.user_id, role).await?,
    ))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn project_keys_follow_the_access_rules() {
        for good in ["ab", "a1", "my-proj", "p-1-x", &"a".repeat(32)] {
            assert!(validate_project_key(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "a",
            "Upper1",
            "aB",
            "1abc",
            "-ab",
            "a_b",
            "a.b",
            "_default",
            &"a".repeat(33),
        ] {
            let err = validate_project_key(bad).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn create_echoes_the_defaults() {
        let p = parse_create(&obj(json!({"project_key":"ab","display_name":"AB"}))).unwrap();
        let doc = p.document();
        assert_eq!(doc["project_key"], "ab");
        assert_eq!(doc["display_name"], "AB");
        assert_eq!(doc["storage_quota_bytes"], -1);
        assert_eq!(doc["soft_limit"], false);
        assert_eq!(doc["storage_quota_email_notification"], true);
        for k in DEFAULT_ADMIN_PRIVILEGES {
            assert_eq!(doc["admin_privileges"][k], true, "{k}");
        }
        assert_eq!(p.native_quota(), None);
    }

    #[test]
    fn create_stores_what_is_given() {
        let p = parse_create(&obj(json!({
            "project_key":"ab","display_name":"AB","storage_quota_bytes":2147483648_i64,
            "soft_limit":true,
            "admin_privileges":{"manage_members":false,"index_resources":false,
                                "create_local_repo":true}
        })))
        .unwrap();
        assert_eq!(p.storage_quota_bytes, 2147483648);
        assert_eq!(p.native_quota(), Some(2147483648));
        assert!(p.soft_limit);
        assert_eq!(p.admin_privileges["manage_members"], false);
        assert_eq!(p.admin_privileges["manage_resources"], true);
        assert_eq!(p.admin_privileges["index_resources"], false);
        assert_eq!(p.admin_privileges["create_local_repo"], true);
    }

    #[test]
    fn create_refuses_bad_bodies() {
        for bad in [
            json!({"display_name":"x"}),
            json!({"project_key":"ab"}),
            json!({"project_key":"A1","display_name":"x"}),
            json!({"project_key":"ab","display_name":"  "}),
            json!({"project_key":"ab","display_name":"x","storage_quota_bytes":-2}),
            json!({"project_key":"ab","display_name":"x","storage_quota_bytes":"1"}),
            json!({"project_key":"ab","display_name":"x","soft_limit":"no"}),
            json!({"project_key":"ab","display_name":"x","admin_privileges":true}),
            json!({"project_key":"ab","display_name":"x","admin_privileges":{"manage_members":1}}),
        ] {
            assert!(parse_create(&obj(bad.clone())).is_err(), "{bad}");
        }
    }

    #[test]
    fn update_merges_and_keeps_the_key() {
        let mut p = parse_create(&obj(json!({"project_key":"ab","display_name":"AB"}))).unwrap();
        apply_body(
            &mut p,
            &obj(
                json!({"display_name":"new","description":"d","storage_quota_bytes":1073741824,
                        "admin_privileges":{"manage_resources":false}}),
            ),
        )
        .unwrap();
        assert_eq!(p.display_name, "new");
        assert_eq!(p.description, "d");
        assert_eq!(p.storage_quota_bytes, 1073741824);
        assert_eq!(p.admin_privileges["manage_members"], true);
        assert_eq!(p.admin_privileges["manage_resources"], false);
        apply_body(&mut p, &obj(json!({"project_key":"ab"}))).unwrap();
        let err = apply_body(&mut p, &obj(json!({"project_key":"cd"}))).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(p.key, "ab");
    }

    #[test]
    fn config_less_rows_read_with_defaults() {
        let p = from_row((
            Uuid::nil(),
            "ab".into(),
            "AB".into(),
            None,
            None,
            None,
            None,
            None,
        ));
        assert_eq!(p.storage_quota_bytes, -1);
        assert!(!p.soft_limit);
        assert!(p.storage_quota_email_notification);
        assert_eq!(p.admin_privileges, default_admin_privileges());
    }

    #[test]
    fn v2_list_needs_a_role_name() {
        for q in [
            V2Query::default(),
            V2Query {
                role_name: Some(" ".into()),
            },
        ] {
            assert_eq!(v2_role(&q).unwrap_err().status, StatusCode::BAD_REQUEST);
        }
        let q = V2Query {
            role_name: Some("Developer".into()),
        };
        assert_eq!(v2_role(&q).unwrap(), "Developer");
    }

    #[test]
    fn a_project_with_repositories_is_not_deleted() {
        assert!(still_holds("ab", &[]).is_none());
        let err = still_holds("ab", &["r1".into(), "r2".into()]).unwrap();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(err.entries[0].message.contains("r1, r2"));
    }

    #[test]
    fn unknown_projects_use_the_original_wording() {
        let err = project_not_found("zz");
        assert_eq!(err.status, StatusCode::NOT_FOUND);
        assert_eq!(err.entries[0].message, "Could not find project `zz`");
    }
}
