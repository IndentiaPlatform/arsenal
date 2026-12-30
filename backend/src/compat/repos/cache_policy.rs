//! Remote caching settings of the Artifactory config, mapped onto the fork's
//! existing proxy knobs (PLAN 2.5; REQ-PROXY-018..021, 026; REQ-REPOS-032).
//!
//! No caching code of its own: the values become `repository_config` rows
//! the native proxy already reads, or flags the content layer checks.
//!
//! - `retrievalCachePeriodSecs` → `cache_ttl_secs`, the TTL of mutable
//!   (metadata) paths; immutable files are never re-fetched (REQ-PROXY-019).
//! - `missedRetrievalCachePeriodSecs` → `negative_cache_ttl_secs`, how long an
//!   upstream 404 is remembered (`0`: not at all).
//! - `offline` → the native `upstream_mode` (`cache_only` / `online`,
//!   [`crate::services::upstream_mode`]): cached paths are served, fresh or
//!   stale, and a miss is a `404` without contacting the upstream.
//! - `hardFail` is read per request from `compat_repo_config` by
//!   [`crate::compat::content`] (see [`super::super::content::policy`]).

use arsenal_store::StorePool;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::model::RClass;
use crate::api::SharedState;
use crate::error::{AppError, Result};
use crate::services::upstream_mode::{save_upstream_mode, UpstreamMode};

/// `repository_config` key of the metadata TTL (shared with the native
/// `PUT /api/v1/repositories/<key>/cache-ttl`).
pub const CACHE_TTL_KEY: &str = "cache_ttl_secs";
/// `repository_config` key of the negative-cache TTL read by `proxy_service`.
pub const NEGATIVE_TTL_KEY: &str = "negative_cache_ttl_secs";

/// Compat fields that map onto native settings ([`native_rows`] and
/// [`upstream_mode`]). The native value is the source of truth for these, so
/// changing only them never needs a `compat_repo_config` row.
pub const NATIVE_FIELDS: [&str; 3] = [
    "retrievalCachePeriodSecs",
    "missedRetrievalCachePeriodSecs",
    "offline",
];

/// Which compat fields a write sets: a create sets every one (the defaults
/// fill the gaps), an update only the fields its body contains (R19). An
/// untouched field keeps its native value, so a description-only update of a
/// native remote leaves its TTLs and `cache_only` mode alone.
#[derive(Debug, Clone, Copy)]
pub enum Touched<'a> {
    All,
    Body(&'a Map<String, Value>),
}

impl Touched<'_> {
    fn has(&self, field: &str) -> bool {
        match self {
            Touched::All => true,
            Touched::Body(body) => body.contains_key(field),
        }
    }
}

/// The native rows a remote's compat config implies for the `touched`
/// fields. `config` holds only the stored (non-default) fields; `defaults`
/// supplies the rest.
pub fn native_rows(
    config: &Map<String, Value>,
    defaults: &Map<String, Value>,
    touched: Touched<'_>,
) -> Vec<(&'static str, String)> {
    let int = |field: &str| {
        if !touched.has(field) {
            return None;
        }
        config
            .get(field)
            .or_else(|| defaults.get(field))
            .and_then(Value::as_i64)
    };
    let mut rows = Vec::new();
    // The native TTL must be at least one second; Artifactory documents 30 s
    // as its practical minimum anyway.
    if let Some(ttl) = int("retrievalCachePeriodSecs") {
        rows.push((CACHE_TTL_KEY, ttl.max(1).to_string()));
    }
    if let Some(ttl) = int("missedRetrievalCachePeriodSecs") {
        rows.push((NEGATIVE_TTL_KEY, ttl.max(0).to_string()));
    }
    rows
}

async fn upsert(db: &StorePool, repo_id: Uuid, key: &str, value: &str) -> Result<()> {
    arsenal_store::query(
        "INSERT INTO repository_config (repository_id, key, value) VALUES ($1, $2, $3) \
         ON CONFLICT (repository_id, key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(repo_id)
    .bind(key)
    .bind(value)
    .execute(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

/// The native upstream mode a remote's `offline` flag implies, when the
/// write touches `offline` (`None`: keep the native mode).
pub fn upstream_mode(
    config: &Map<String, Value>,
    defaults: &Map<String, Value>,
    touched: Touched<'_>,
) -> Option<UpstreamMode> {
    if !touched.has("offline") {
        return None;
    }
    let offline = config
        .get("offline")
        .or_else(|| defaults.get("offline"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(if offline {
        UpstreamMode::CacheOnly
    } else {
        UpstreamMode::Online
    })
}

/// Write the native rows of the `touched` fields for a remote after a compat
/// create or update, and drop this process's memoized TTL so the next read
/// applies it.
pub async fn apply(
    state: &SharedState,
    repo_id: Uuid,
    rclass: RClass,
    config: &Map<String, Value>,
    defaults: &Map<String, Value>,
    touched: Touched<'_>,
) -> Result<()> {
    if rclass != RClass::Remote {
        return Ok(());
    }
    for (key, value) in native_rows(config, defaults, touched) {
        upsert(&state.db, repo_id, key, &value).await?;
    }
    if let Some(mode) = upstream_mode(config, defaults, touched) {
        save_upstream_mode(&state.db, repo_id, mode).await?;
    }
    if let Some(proxy) = state.proxy_service.as_ref() {
        proxy.invalidate_cache_ttl_override(repo_id).await;
    }
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn stored_values_win_over_defaults() {
        let defaults =
            obj(json!({"retrievalCachePeriodSecs": 7200, "missedRetrievalCachePeriodSecs": 1800}));
        let rows = native_rows(
            &obj(json!({"retrievalCachePeriodSecs": 30, "missedRetrievalCachePeriodSecs": 0})),
            &defaults,
            Touched::All,
        );
        assert_eq!(
            rows,
            vec![(CACHE_TTL_KEY, "30".into()), (NEGATIVE_TTL_KEY, "0".into())]
        );
        let rows = native_rows(&Map::new(), &defaults, Touched::All);
        assert_eq!(
            rows,
            vec![
                (CACHE_TTL_KEY, "7200".into()),
                (NEGATIVE_TTL_KEY, "1800".into())
            ]
        );
    }

    #[test]
    fn offline_is_the_cache_only_upstream_mode() {
        let defaults = obj(json!({"offline": false}));
        let on = obj(json!({"offline": true}));
        let all = Touched::All;
        assert_eq!(
            upstream_mode(&on, &defaults, all),
            Some(UpstreamMode::CacheOnly)
        );
        assert_eq!(
            upstream_mode(&Map::new(), &defaults, all),
            Some(UpstreamMode::Online)
        );
        assert_eq!(
            upstream_mode(&Map::new(), &Map::new(), all),
            Some(UpstreamMode::Online)
        );
    }

    #[test]
    fn out_of_range_values_are_clamped_and_absent_ones_skipped() {
        let rows = native_rows(
            &obj(json!({"retrievalCachePeriodSecs": 0, "missedRetrievalCachePeriodSecs": -5})),
            &Map::new(),
            Touched::All,
        );
        assert_eq!(
            rows,
            vec![(CACHE_TTL_KEY, "1".into()), (NEGATIVE_TTL_KEY, "0".into())]
        );
        assert!(native_rows(&Map::new(), &Map::new(), Touched::All).is_empty());
    }

    #[test]
    fn an_update_writes_only_the_native_settings_its_body_names() {
        let defaults = obj(json!({
            "retrievalCachePeriodSecs": 7200,
            "missedRetrievalCachePeriodSecs": 1800,
            "offline": false,
        }));
        // A description-only update of a `cache_only` remote with an
        // operator-set TTL: nothing native is written.
        let body = obj(json!({"description": "x"}));
        let touched = Touched::Body(&body);
        assert!(native_rows(&Map::new(), &defaults, touched).is_empty());
        assert_eq!(upstream_mode(&Map::new(), &defaults, touched), None);

        let body = obj(json!({"missedRetrievalCachePeriodSecs": 60}));
        let rows = native_rows(&body, &defaults, Touched::Body(&body));
        assert_eq!(rows, vec![(NEGATIVE_TTL_KEY, "60".into())]);
        assert_eq!(upstream_mode(&body, &defaults, Touched::Body(&body)), None);

        // `null` resets a named field to the default; `offline: false`
        // explicitly brings the remote back online.
        let body = obj(json!({"retrievalCachePeriodSecs": null, "offline": false}));
        let rows = native_rows(&Map::new(), &defaults, Touched::Body(&body));
        assert_eq!(rows, vec![(CACHE_TTL_KEY, "7200".into())]);
        assert_eq!(
            upstream_mode(&body, &defaults, Touched::Body(&body)),
            Some(UpstreamMode::Online)
        );
    }
}
