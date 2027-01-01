//! Row-per-key switches of the leftover compat features, kept in the shared
//! compat key -> JSONB store `compat_settings` (migration 1109; the rest
//! wave's own `compat_lt_settings` was folded into it by migration 1233).
//! The keys here are dotted (`workers.enabled`), so they never meet the
//! tools wave's keys (`logshipping`).
//!
//! An absent row means the default of the original's trial, so a fresh
//! database behaves like the trial: no worker service, MCP integration not
//! enabled, no AI Catalog, no Xet / PEP 691 package settings, password expiry
//! off. Typed accessors fall back to [`default_of`] when the row is missing or
//! the stored value has the wrong JSON type.

use arsenal_store::StorePool;
use serde_json::Value;

/// Worker service enabled (LATER; the trial runs none).
pub const WORKERS_ENABLED: &str = "workers.enabled";
/// MCP integration record (`id`, `client_id`, `status`, ...); `null` = not enabled.
pub const MCP_INTEGRATION: &str = "mcp.integration";
/// JFrog AI Catalog entitled.
pub const AI_CATALOG_ENABLED: &str = "ai_catalog.enabled";
/// Hugging Face Xet storage for packages.
pub const PACKAGES_HF_XET: &str = "packages.hf_xet";
/// PyPI simple JSON (PEP 691) answers.
pub const PACKAGES_PYPI_SIMPLE_JSON: &str = "packages.pypi_simple_json";
/// Password expiry policy enabled.
pub const PASSWORD_EXPIRY_ENABLED: &str = "password.expiry.enabled";

/// The trial's value of `key` when no row exists.
pub fn default_of(key: &str) -> Value {
    match key {
        WORKERS_ENABLED
        | AI_CATALOG_ENABLED
        | PACKAGES_HF_XET
        | PACKAGES_PYPI_SIMPLE_JSON
        | PASSWORD_EXPIRY_ENABLED => Value::Bool(false),
        _ => Value::Null,
    }
}

/// `value` as a bool, else the default of `key` (false for unknown keys).
pub fn as_flag(key: &str, value: Option<Value>) -> bool {
    value
        .as_ref()
        .and_then(Value::as_bool)
        .or_else(|| default_of(key).as_bool())
        .unwrap_or(false)
}

/// The stored value of `key`, `None` when no row exists.
pub async fn get(db: &StorePool, key: &str) -> arsenal_store::Result<Option<Value>> {
    arsenal_store::query_scalar("SELECT document FROM compat_settings WHERE key = $1")
        .bind(key)
        .fetch_optional(db)
        .await
}

/// The stored value of `key`, or its trial default.
pub async fn get_or_default(db: &StorePool, key: &str) -> arsenal_store::Result<Value> {
    Ok(get(db, key).await?.unwrap_or_else(|| default_of(key)))
}

/// Insert or replace `key`.
pub async fn set(db: &StorePool, key: &str, value: &Value) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "INSERT INTO compat_settings (key, document) VALUES ($1, $2) \
         ON CONFLICT (key) DO UPDATE SET document = EXCLUDED.document, updated_at = now()",
    )
    .bind(key)
    .bind(value)
    .execute(db)
    .await
    .map(|_| ())?;
    forget_cached(key);
    Ok(())
}

/// Remove `key` (back to its trial default). Returns whether a row existed.
pub async fn unset(db: &StorePool, key: &str) -> arsenal_store::Result<bool> {
    let existed = arsenal_store::query("DELETE FROM compat_settings WHERE key = $1")
        .bind(key)
        .execute(db)
        .await
        .map(|r| r.rows_affected() > 0)?;
    forget_cached(key);
    Ok(existed)
}

/// A boolean switch; a database error reads as the default (fail closed:
/// every default is "off").
pub async fn flag(db: &StorePool, key: &str) -> bool {
    as_flag(key, get(db, key).await.ok().flatten())
}

/// How long a read of `workers.enabled` is reused. Every content `GET`/`PUT`
/// asks, so without a cache each one paid a query even with the service off.
/// [`set`] / [`unset`] of the key drop the cached value at once; a change made
/// straight in the table shows within this time.
pub const WORKERS_ENABLED_TTL: std::time::Duration = std::time::Duration::from_secs(5);

fn workers_enabled_cache() -> &'static std::sync::Mutex<Option<(std::time::Instant, bool)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, bool)>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

fn forget_cached(key: &str) {
    if key == WORKERS_ENABLED {
        if let Ok(mut c) = workers_enabled_cache().lock() {
            *c = None;
        }
    }
}

/// Whether the worker service is enabled (cached for [`WORKERS_ENABLED_TTL`];
/// a database error is not cached and reads as off).
pub async fn workers_enabled(db: &StorePool) -> bool {
    let now = std::time::Instant::now();
    if let Ok(c) = workers_enabled_cache().lock() {
        if let Some((at, on)) = *c {
            if now.duration_since(at) < WORKERS_ENABLED_TTL {
                return on;
            }
        }
    }
    match get(db, WORKERS_ENABLED).await {
        Ok(v) => {
            let on = as_flag(WORKERS_ENABLED, v);
            if let Ok(mut c) = workers_enabled_cache().lock() {
                *c = Some((now, on));
            }
            on
        }
        Err(_) => false,
    }
}

/// Whether the AI Catalog is entitled.
pub async fn ai_catalog_enabled(db: &StorePool) -> bool {
    flag(db, AI_CATALOG_ENABLED).await
}

/// Whether password expiry is enabled.
pub async fn password_expiry_enabled(db: &StorePool) -> bool {
    flag(db, PASSWORD_EXPIRY_ENABLED).await
}

/// The MCP integration record, `None` while MCP is not enabled.
pub async fn mcp_integration(db: &StorePool) -> Option<Value> {
    get(db, MCP_INTEGRATION)
        .await
        .ok()
        .flatten()
        .filter(|v| !v.is_null())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_match_the_trial() {
        for key in [
            WORKERS_ENABLED,
            AI_CATALOG_ENABLED,
            PACKAGES_HF_XET,
            PACKAGES_PYPI_SIMPLE_JSON,
            PASSWORD_EXPIRY_ENABLED,
        ] {
            assert_eq!(default_of(key), json!(false), "{key}");
        }
        assert_eq!(default_of(MCP_INTEGRATION), Value::Null);
        assert_eq!(default_of("no.such.key"), Value::Null);
    }

    #[test]
    fn as_flag_uses_the_stored_bool_else_the_default() {
        assert!(!as_flag(WORKERS_ENABLED, None));
        assert!(as_flag(WORKERS_ENABLED, Some(json!(true))));
        assert!(!as_flag(WORKERS_ENABLED, Some(json!(false))));
        // Wrong JSON type falls back to the default.
        assert!(!as_flag(WORKERS_ENABLED, Some(json!("true"))));
        assert!(!as_flag("no.such.key", None));
    }

    #[tokio::test]
    async fn get_set_unset_round_trip() {
        let Some(iso) = crate::testing::try_isolated_pool().await else {
            return;
        };
        let db = iso.pool.clone();
        assert_eq!(get(&db, WORKERS_ENABLED).await.unwrap(), None);
        assert!(!workers_enabled(&db).await);
        assert_eq!(
            get_or_default(&db, WORKERS_ENABLED).await.unwrap(),
            json!(false)
        );

        set(&db, WORKERS_ENABLED, &json!(true)).await.unwrap();
        assert!(workers_enabled(&db).await);
        set(&db, WORKERS_ENABLED, &json!(false)).await.unwrap();
        assert!(!workers_enabled(&db).await);

        assert!(mcp_integration(&db).await.is_none());
        set(&db, MCP_INTEGRATION, &Value::Null).await.unwrap();
        assert!(mcp_integration(&db).await.is_none());
        let rec = json!({"id": "i1", "status": "enabled"});
        set(&db, MCP_INTEGRATION, &rec).await.unwrap();
        assert_eq!(mcp_integration(&db).await, Some(rec));

        assert!(!ai_catalog_enabled(&db).await);
        assert!(!password_expiry_enabled(&db).await);

        assert!(unset(&db, WORKERS_ENABLED).await.unwrap());
        assert!(!unset(&db, WORKERS_ENABLED).await.unwrap());
        assert_eq!(get(&db, WORKERS_ENABLED).await.unwrap(), None);
    }
}
