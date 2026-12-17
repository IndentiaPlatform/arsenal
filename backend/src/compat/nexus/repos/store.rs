//! The `nexus_repo_config` side rows (migration 602), keyed by the native
//! repository id.

use std::collections::HashMap;

use serde_json::{Map, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::models::repository::DELETING_PREFIX;

/// One side row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SideRow {
    pub repository_id: Uuid,
    pub nexus_format: String,
    pub nexus_type: String,
    pub document: Value,
    pub blob_store: String,
}

impl SideRow {
    pub fn document(&self) -> Map<String, Value> {
        self.document.as_object().cloned().unwrap_or_default()
    }
}

pub async fn load(db: &PgPool, repository_id: Uuid) -> Result<Option<SideRow>, sqlx::Error> {
    sqlx::query_as::<_, SideRow>(
        "SELECT repository_id, nexus_format, nexus_type, document, blob_store \
         FROM nexus_repo_config WHERE repository_id = $1",
    )
    .bind(repository_id)
    .fetch_optional(db)
    .await
}

pub async fn load_all(db: &PgPool) -> Result<HashMap<Uuid, SideRow>, sqlx::Error> {
    let rows = sqlx::query_as::<_, SideRow>(
        "SELECT repository_id, nexus_format, nexus_type, document, blob_store \
         FROM nexus_repo_config",
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.repository_id, r)).collect())
}

/// Insert or replace the side row of `repository_id`.
pub async fn save(
    db: &PgPool,
    repository_id: Uuid,
    name: &str,
    format: &str,
    kind: &str,
    document: &Map<String, Value>,
    blob_store: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO nexus_repo_config \
             (repository_id, nexus_format, nexus_type, name_lower, document, blob_store) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (repository_id) DO UPDATE SET \
             nexus_format = EXCLUDED.nexus_format, nexus_type = EXCLUDED.nexus_type, \
             name_lower = EXCLUDED.name_lower, document = EXCLUDED.document, \
             blob_store = EXCLUDED.blob_store, updated_at = NOW()",
    )
    .bind(repository_id)
    .bind(format)
    .bind(kind)
    .bind(name.to_lowercase())
    .bind(Value::Object(document.clone()))
    .bind(blob_store)
    .execute(db)
    .await?;
    crate::compat::nexus::docker::connectors::changed();
    Ok(())
}

/// Drop the side row now: the native delete job removes the repository
/// later, and the name must be free for a re-create at once.
pub async fn delete(db: &PgPool, repository_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM nexus_repo_config WHERE repository_id = $1")
        .bind(repository_id)
        .execute(db)
        .await?;
    crate::compat::nexus::docker::connectors::changed();
    Ok(())
}

/// The live repository whose key equals `name` ignoring case (Nexus names
/// are unique ignoring case across formats).
pub async fn existing_name_ci(db: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "SELECT key FROM repositories \
         WHERE lower(key) = lower($1) AND NOT starts_with(key, $2) LIMIT 1",
    )
    .bind(name)
    .bind(DELETING_PREFIX)
    .fetch_optional(db)
    .await
}

/// Remove a repository from every group it is a member of (the native
/// delete job does it later; a group read right after the delete must no
/// longer list it).
pub async fn remove_from_groups(db: &PgPool, repository_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM virtual_repo_members WHERE member_repo_id = $1")
        .bind(repository_id)
        .execute(db)
        .await?;
    Ok(())
}

/// `(name, nexus format, document)` of every docker/oci repository but
/// `except` (connector port clashes).
pub async fn connector_documents(
    db: &PgPool,
    except: Option<Uuid>,
) -> Result<Vec<(String, String, Value)>, sqlx::Error> {
    sqlx::query_as::<_, (String, String, Value)>(
        "SELECT r.key, c.nexus_format, c.document FROM nexus_repo_config c \
         JOIN repositories r ON r.id = c.repository_id \
         WHERE c.nexus_format IN ('docker', 'oci') \
           AND ($1::uuid IS NULL OR c.repository_id <> $1) \
           AND NOT starts_with(r.key, $2) \
         ORDER BY r.key",
    )
    .bind(except)
    .bind(DELETING_PREFIX)
    .fetch_all(db)
    .await
}
