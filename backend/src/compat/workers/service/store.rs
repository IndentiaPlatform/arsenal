//! Persistence of the worker service (migration 1230). Secrets are stored as
//! AES-GCM ciphertext (the SSO credential key) and only their keys are ever
//! read back by the API.

use arsenal_store::{Row, StorePool};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::model::Definition;

/// One stored worker.
#[derive(Debug, Clone)]
pub struct Worker {
    pub key: String,
    pub action: String,
    pub enabled: bool,
    pub project_key: Option<String>,
    pub stored: Value,
    pub secret_keys: Vec<String>,
    pub state: Value,
    pub version: i64,
    secrets_enc: Option<Vec<u8>>,
}

impl Worker {
    /// A worker that was never stored (unit tests).
    #[cfg(test)]
    pub fn for_tests(key: &str, action: &str) -> Self {
        Self {
            key: key.into(),
            action: action.into(),
            enabled: true,
            project_key: None,
            stored: json!({"key": key, "action": action}),
            secret_keys: vec![],
            state: json!({}),
            version: 1,
            secrets_enc: None,
        }
    }

    /// The decrypted secrets (empty when none or undecryptable).
    pub fn secrets(&self) -> Map<String, Value> {
        self.secrets_enc
            .as_deref()
            .and_then(|enc| {
                crate::services::encryption::decrypt_credentials(
                    enc,
                    &crate::services::auth_config_service::encryption_key(),
                )
                .ok()
            })
            .and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok())
            .unwrap_or_default()
    }
}

fn encrypt(secrets: &Map<String, Value>) -> Option<Vec<u8>> {
    if secrets.is_empty() {
        return None;
    }
    Some(crate::services::encryption::encrypt_credentials(
        &Value::Object(secrets.clone()).to_string(),
        &crate::services::auth_config_service::encryption_key(),
    ))
}

fn keys_of(secrets: &Map<String, Value>) -> Value {
    Value::Array(secrets.keys().map(|k| json!(k)).collect())
}

macro_rules! columns {
    () => {
        "key, action, enabled, project_key, definition, secrets, secret_keys, state, version"
    };
}

fn row_to_worker(row: &arsenal_store::driver::Record) -> Worker {
    let keys: Value = row.get("secret_keys");
    Worker {
        key: row.get("key"),
        action: row.get("action"),
        enabled: row.get("enabled"),
        project_key: row.get("project_key"),
        stored: row.get("definition"),
        secret_keys: keys
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|k| k.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        state: row.get("state"),
        version: row.get("version"),
        secrets_enc: row.get("secrets"),
    }
}

/// The worker `key`.
pub async fn get(db: &StorePool, key: &str) -> arsenal_store::Result<Option<Worker>> {
    let row = arsenal_store::query(concat!(
        "SELECT ",
        columns!(),
        " FROM compat_wk_workers WHERE key = $1"
    ))
    .bind(key)
    .fetch_optional(db)
    .await?;
    Ok(row.as_ref().map(row_to_worker))
}

/// Every worker, by key.
pub async fn list(db: &StorePool) -> arsenal_store::Result<Vec<Worker>> {
    let rows = arsenal_store::query(concat!(
        "SELECT ",
        columns!(),
        " FROM compat_wk_workers ORDER BY key"
    ))
    .fetch_all(db)
    .await?;
    Ok(rows.iter().map(row_to_worker).collect())
}

/// Enabled workers of `action`.
pub async fn enabled_of(db: &StorePool, action: &str) -> arsenal_store::Result<Vec<Worker>> {
    let rows = arsenal_store::query(concat!(
        "SELECT ",
        columns!(),
        " FROM compat_wk_workers WHERE action = $1 AND enabled ORDER BY key"
    ))
    .bind(action)
    .fetch_all(db)
    .await?;
    Ok(rows.iter().map(row_to_worker).collect())
}

/// Insert a new worker; `false` when the key exists.
pub async fn insert(db: &StorePool, def: &Definition) -> arsenal_store::Result<bool> {
    let secrets = def.secrets.clone().unwrap_or_default();
    let secrets: Map<String, Value> = secrets.into_iter().filter(|(_, v)| v.is_string()).collect();
    let res = arsenal_store::query(
        "INSERT INTO compat_wk_workers (key, action, enabled, project_key, definition, secrets, secret_keys) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (key) DO NOTHING",
    )
    .bind(&def.key)
    .bind(&def.action)
    .bind(def.enabled)
    .bind(&def.project_key)
    .bind(&def.stored)
    .bind(encrypt(&secrets))
    .bind(keys_of(&secrets))
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Replace a worker's definition (and secrets when given); bumps the version.
pub async fn update(
    db: &StorePool,
    def: &Definition,
    secrets: &Map<String, Value>,
) -> arsenal_store::Result<bool> {
    let res = arsenal_store::query(
        "UPDATE compat_wk_workers SET action = $2, enabled = $3, project_key = COALESCE($4, project_key), \
         definition = $5, secrets = $6, secret_keys = $7, version = version + 1, updated_at = now() \
         WHERE key = $1",
    )
    .bind(&def.key)
    .bind(&def.action)
    .bind(def.enabled)
    .bind(&def.project_key)
    .bind(&def.stored)
    .bind(encrypt(secrets))
    .bind(keys_of(secrets))
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Delete a worker with its history and alerts.
pub async fn delete(db: &StorePool, key: &str) -> arsenal_store::Result<bool> {
    let res = arsenal_store::query("DELETE FROM compat_wk_workers WHERE key = $1")
        .bind(key)
        .execute(db)
        .await?;
    arsenal_store::query("DELETE FROM compat_wk_executions WHERE worker_key = $1")
        .bind(key)
        .execute(db)
        .await?;
    arsenal_store::query("DELETE FROM compat_wk_alerts WHERE worker_key = $1")
        .bind(key)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Persist `context.state` after a successful run.
pub async fn save_state(db: &StorePool, key: &str, state: &Value) -> arsenal_store::Result<()> {
    arsenal_store::query("UPDATE compat_wk_workers SET state = $2 WHERE key = $1")
        .bind(key)
        .bind(state)
        .execute(db)
        .await
        .map(|_| ())
}

/// Record one execution.
pub async fn record(
    db: &StorePool,
    key: &str,
    start_ms: i64,
    record: &Value,
) -> arsenal_store::Result<Uuid> {
    let id = record["historyEntryId"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .unwrap_or_else(Uuid::new_v4);
    arsenal_store::query("INSERT INTO compat_wk_executions (id, worker_key, start_ms, record) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(key)
        .bind(start_ms)
        .bind(record)
        .execute(db)
        .await?;
    Ok(id)
}

/// History query.
#[derive(Debug, Default, Clone)]
pub struct HistoryQuery {
    pub worker_key: Option<String>,
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub max_items: i64,
}

/// Execution records, newest first.
pub async fn history(db: &StorePool, q: &HistoryQuery) -> arsenal_store::Result<Vec<Value>> {
    arsenal_store::query_scalar(
        "SELECT record FROM compat_wk_executions \
         WHERE ($1::text IS NULL OR worker_key = $1) AND ($2::bigint IS NULL OR start_ms >= $2) \
           AND ($3::bigint IS NULL OR start_ms <= $3) \
         ORDER BY start_ms DESC LIMIT $4",
    )
    .bind(&q.worker_key)
    .bind(q.start)
    .bind(q.end)
    .bind(q.max_items)
    .fetch_all(db)
    .await
}

/// One execution record of `key`.
pub async fn history_entry(
    db: &StorePool,
    key: &str,
    id: &str,
) -> arsenal_store::Result<Option<Value>> {
    let Ok(id) = Uuid::parse_str(id) else {
        return Ok(None);
    };
    arsenal_store::query_scalar(
        "SELECT record FROM compat_wk_executions WHERE worker_key = $1 AND id = $2",
    )
    .bind(key)
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Alerts grouped by worker key, newest first.
pub async fn alerts(db: &StorePool) -> arsenal_store::Result<Map<String, Value>> {
    let rows = arsenal_store::query(
        "SELECT worker_key, record FROM compat_wk_alerts ORDER BY created_at DESC, id DESC",
    )
    .fetch_all(db)
    .await?;
    let mut out = Map::new();
    for row in rows {
        let key: String = row.get("worker_key");
        let rec: Value = row.get("record");
        if let Value::Array(list) = out.entry(key).or_insert_with(|| json!([])) {
            list.push(rec);
        }
    }
    Ok(out)
}

/// Insert or replace an alert.
pub async fn put_alert(
    db: &StorePool,
    key: &str,
    id: &str,
    record: &Value,
) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "INSERT INTO compat_wk_alerts (worker_key, id, record) VALUES ($1, $2, $3) \
         ON CONFLICT (worker_key, id) DO UPDATE SET record = EXCLUDED.record, created_at = now()",
    )
    .bind(key)
    .bind(id)
    .bind(record)
    .execute(db)
    .await
    .map(|_| ())
}

/// Whether worker `key` has alert `id`.
pub async fn has_alert(db: &StorePool, key: &str, id: &str) -> arsenal_store::Result<bool> {
    arsenal_store::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM compat_wk_alerts WHERE worker_key = $1 AND id = $2)",
    )
    .bind(key)
    .bind(id)
    .fetch_one(db)
    .await
}

/// Remove an alert; whether it existed.
pub async fn delete_alert(db: &StorePool, key: &str, id: &str) -> arsenal_store::Result<bool> {
    arsenal_store::query("DELETE FROM compat_wk_alerts WHERE worker_key = $1 AND id = $2")
        .bind(key)
        .bind(id)
        .execute(db)
        .await
        .map(|r| r.rows_affected() > 0)
}

/// `repo_type` of each existing repository among `keys`.
pub async fn repo_types(
    db: &StorePool,
    keys: &[String],
) -> arsenal_store::Result<Vec<(String, String)>> {
    let rows = arsenal_store::query(
        "SELECT key, repo_type::text AS t FROM repositories WHERE key = ANY($1)",
    )
    .bind(keys)
    .fetch_all(db)
    .await?;
    Ok(rows.iter().map(|r| (r.get("key"), r.get("t"))).collect())
}
