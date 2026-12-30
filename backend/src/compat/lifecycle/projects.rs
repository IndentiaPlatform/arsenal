//! Minimal Access projects adapter (task 1.1) on the native `projects` table
//! (migration 155): `POST/GET $ACC/v1/projects`, `GET/PUT/DELETE
//! $ACC/v1/projects/<key>`.
//!
//! It exists because project stages, lifecycles and bundle repositories
//! (REQ-LIFECYCLE-023/025/026/028) need a project to hang off. Members, roles,
//! repository assignment and sharing (REQ-ACCESS-024..030) stay with the
//! access area. Deleting a project also removes its stages and lifecycle; its
//! bundle repository outlives it (the native FK sets `project_id` to NULL), as
//! on the original.

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;

const PROJECTS: &str = "/access/api/v1/projects";

/// The routes of the adapter.
pub fn routes() -> Router<SharedState> {
    Router::new().route(PROJECTS, get(list).post(create)).route(
        &format!("{PROJECTS}/{{key}}"),
        get(get_one).put(update).delete(remove),
    )
}

/// A project as stored natively.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct ProjectRow {
    pub key: String,
    pub name: String,
    pub description: Option<String>,
    pub quota_bytes: Option<i64>,
}

/// The create/update document. Every field is optional so PUT can patch.
#[derive(Debug, Default, Deserialize)]
pub struct ProjectDoc {
    pub project_key: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub storage_quota_bytes: Option<i64>,
}

/// Project keys: a lowercase letter first, then lowercase letters, digits and
/// `-`, 2 to 32 characters (REQ-ACCESS-023).
pub fn validate_key(key: &str) -> Result<(), AccessError> {
    let mut chars = key.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if first_ok && rest_ok && (2..=32).contains(&key.len()) {
        Ok(())
    } else {
        Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "Invalid project key '{key}': must start with a lowercase letter, contain only \
                 lowercase letters, digits and '-', and be 2-32 characters long"
            ),
        ))
    }
}

/// Validate a create document into a row.
pub fn row_from_create(doc: ProjectDoc) -> Result<ProjectRow, AccessError> {
    let key = doc.project_key.unwrap_or_default();
    validate_key(&key)?;
    let name = doc
        .display_name
        .filter(|n| !n.trim().is_empty())
        .ok_or_else(|| AccessError::new(StatusCode::BAD_REQUEST, "display_name is required"))?;
    Ok(ProjectRow {
        key,
        name,
        description: doc.description,
        quota_bytes: normalize_quota(doc.storage_quota_bytes),
    })
}

/// Apply a PUT document to a stored row (absent fields keep their value).
pub fn apply_update(mut row: ProjectRow, doc: ProjectDoc) -> ProjectRow {
    if let Some(n) = doc.display_name.filter(|n| !n.trim().is_empty()) {
        row.name = n;
    }
    if doc.description.is_some() {
        row.description = doc.description;
    }
    if doc.storage_quota_bytes.is_some() {
        row.quota_bytes = normalize_quota(doc.storage_quota_bytes);
    }
    row
}

/// `-1` (or any non-positive value) means "no quota".
fn normalize_quota(q: Option<i64>) -> Option<i64> {
    q.filter(|q| *q > 0)
}

/// The Access JSON of a project (REQ-ACCESS-022 defaults).
pub fn project_json(row: &ProjectRow) -> Value {
    json!({
        "project_key": row.key,
        "display_name": row.name,
        "description": row.description.clone().unwrap_or_default(),
        "admin_privileges": {
            "manage_members": true,
            "manage_resources": true,
            "index_resources": true,
        },
        "storage_quota_bytes": row.quota_bytes.unwrap_or(-1),
        "soft_limit": false,
        "storage_quota_email_notification": true,
    })
}

fn not_found(key: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Project '{key}' was not found"),
    )
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    tracing::error!("compat projects: {e}");
    AccessError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

pub async fn load(db: &StorePool, key: &str) -> Result<Option<ProjectRow>, AccessError> {
    arsenal_store::query_as::<_, ProjectRow>(
        "SELECT key, name, description, quota_bytes FROM projects WHERE key = $1",
    )
    .bind(key)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// Insert a new project; `409` when the key exists.
pub async fn insert(db: &StorePool, row: &ProjectRow) -> Result<(), AccessError> {
    let inserted = arsenal_store::query(
        "INSERT INTO projects (key, name, description, quota_bytes) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (key) DO NOTHING",
    )
    .bind(&row.key)
    .bind(&row.name)
    .bind(&row.description)
    .bind(row.quota_bytes)
    .execute(db)
    .await
    .map_err(db_err)?
    .rows_affected();
    if inserted == 0 {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Project '{}' already exists", row.key),
        ));
    }
    Ok(())
}

/// Delete a project as the native project delete does: its project-scoped
/// grants and the row, in one transaction. Its stages, lifecycle and event
/// subscriptions go with the row (trigger of migration 803, which also
/// covers the native API); its repositories stay, unassigned. `false` when
/// it did not exist.
pub async fn delete(db: &StorePool, key: &str) -> Result<bool, AccessError> {
    let mut tx = db.begin().await.map_err(db_err)?;
    arsenal_store::query(
        "DELETE FROM permissions WHERE target_type = 'project' \
         AND target_id = (SELECT id FROM projects WHERE key = $1)",
    )
    .bind(key)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    let gone = arsenal_store::query("DELETE FROM projects WHERE key = $1")
        .bind(key)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?
        .rows_affected();
    tx.commit().await.map_err(db_err)?;
    Ok(gone > 0)
}

fn parse_doc(body: &[u8]) -> Result<ProjectDoc, AccessError> {
    serde_json::from_slice(body)
        .map_err(|e| AccessError::new(StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")))
}

async fn list(State(state): State<SharedState>, _: CompatAdmin) -> Response {
    let rows = arsenal_store::query_as::<_, ProjectRow>(
        "SELECT key, name, description, quota_bytes FROM projects \
         WHERE key <> '_default' ORDER BY key",
    )
    .fetch_all(&state.db)
    .await;
    match rows {
        Ok(rows) => Json(rows.iter().map(project_json).collect::<Vec<_>>()).into_response(),
        Err(e) => db_err(e).into_response(),
    }
}

async fn create(
    State(state): State<SharedState>,
    _: CompatAdmin,
    body: axum::body::Bytes,
) -> Result<Response, AccessError> {
    let row = row_from_create(parse_doc(&body)?)?;
    insert(&state.db, &row).await?;
    Ok((StatusCode::CREATED, Json(project_json(&row))).into_response())
}

async fn get_one(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
) -> Result<Response, AccessError> {
    let row = load(&state.db, &key)
        .await?
        .ok_or_else(|| not_found(&key))?;
    Ok(Json(project_json(&row)).into_response())
}

async fn update(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
    body: axum::body::Bytes,
) -> Result<Response, AccessError> {
    let doc = parse_doc(&body)?;
    let row = load(&state.db, &key)
        .await?
        .ok_or_else(|| not_found(&key))?;
    let row = apply_update(row, doc);
    arsenal_store::query(
        "UPDATE projects SET name = $2, description = $3, quota_bytes = $4, updated_at = now() \
         WHERE key = $1",
    )
    .bind(&row.key)
    .bind(&row.name)
    .bind(&row.description)
    .bind(row.quota_bytes)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(project_json(&row)).into_response())
}

async fn remove(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
) -> Result<Response, AccessError> {
    if delete(&state.db, &key).await? {
        // Inherited grants just changed for every repository of the project.
        state.permission_service.invalidate_cache();
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(not_found(&key))
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn doc(key: &str, name: Option<&str>) -> ProjectDoc {
        ProjectDoc {
            project_key: Some(key.into()),
            display_name: name.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn keys_follow_the_access_rules() {
        for ok in ["ab", "a1", "lc12-x", &"a".repeat(32)] {
            assert!(validate_key(ok).is_ok(), "{ok}");
        }
        for bad in ["", "a", "Upper1", "1abc", "a_b", "-ab", &"a".repeat(33)] {
            let e = validate_key(bad).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn create_needs_a_display_name_and_drops_non_positive_quota() {
        assert_eq!(
            row_from_create(doc("ab", None)).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        let mut d = doc("ab", Some("AB"));
        d.storage_quota_bytes = Some(-1);
        let row = row_from_create(d).unwrap();
        assert_eq!(row.quota_bytes, None);
        assert_eq!(row.name, "AB");
    }

    #[test]
    fn json_echoes_the_access_defaults() {
        let row = row_from_create(doc("ab", Some("AB"))).unwrap();
        let v = project_json(&row);
        assert_eq!(v["project_key"], "ab");
        assert_eq!(v["display_name"], "AB");
        assert_eq!(v["storage_quota_bytes"], -1);
        assert_eq!(v["soft_limit"], false);
        assert_eq!(v["admin_privileges"]["manage_members"], true);
        assert_eq!(v["admin_privileges"]["manage_resources"], true);
    }

    #[test]
    fn update_keeps_absent_fields() {
        let row = ProjectRow {
            key: "ab".into(),
            name: "AB".into(),
            description: Some("d".into()),
            quota_bytes: None,
        };
        let out = apply_update(
            row.clone(),
            ProjectDoc {
                storage_quota_bytes: Some(1024),
                ..Default::default()
            },
        );
        assert_eq!(out.name, "AB");
        assert_eq!(out.description.as_deref(), Some("d"));
        assert_eq!(out.quota_bytes, Some(1024));
        let renamed = apply_update(row, doc("ignored", Some("New")));
        assert_eq!(renamed.key, "ab");
        assert_eq!(renamed.name, "New");
    }

    #[test]
    fn bad_json_is_a_400() {
        assert_eq!(parse_doc(b"{").unwrap_err().status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn insert_conflicts_and_delete_takes_stages_and_lifecycle_along() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let key = format!("p{}", &suffix[..10]);
        let row = row_from_create(doc(&key, Some("P"))).unwrap();
        insert(&db, &row).await.unwrap();
        assert_eq!(
            insert(&db, &row).await.unwrap_err().status,
            StatusCode::CONFLICT
        );
        assert_eq!(load(&db, &key).await.unwrap(), Some(row));

        arsenal_store::query(
            "INSERT INTO compat_lc_stages (name, project_key, category) VALUES ($1, $2, 'promote')",
        )
        .bind(format!("{key}-qa"))
        .bind(&key)
        .execute(&db)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO compat_lc_lifecycles (project_key, promote_stages) VALUES ($1, $2)",
        )
        .bind(&key)
        .bind(vec![format!("{key}-qa")])
        .execute(&db)
        .await
        .unwrap();

        assert!(delete(&db, &key).await.unwrap());
        assert!(!delete(&db, &key).await.unwrap());
        assert_eq!(load(&db, &key).await.unwrap(), None);
        let left: i64 = arsenal_store::query_scalar(
            "SELECT (SELECT count(*) FROM compat_lc_stages WHERE project_key = $1) \
                  + (SELECT count(*) FROM compat_lc_lifecycles WHERE project_key = $1)",
        )
        .bind(&key)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(left, 0);
    }
}
