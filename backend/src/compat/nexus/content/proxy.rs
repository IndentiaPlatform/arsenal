//! Nexus proxy semantics on top of the native remote fetch (N3.3).
//!
//! The native proxy service already fetches, caches, serves the cached copy
//! after the upstream lost it and remembers upstream `404`s. What Nexus adds
//! is per repository: the negative cache is switched on or off and given its
//! own time to live (`negativeCache.{enabled,timeToLive}`, minutes). The
//! native service asks [`negative_cache_ttl`] (one hook where it writes a
//! negative entry); repositories created outside the Nexus API keep the
//! native default.

use arsenal_store::StorePool;
use axum::http::StatusCode;
use serde_json::{Map, Value};
use uuid::Uuid;

/// What the proxy holds for a path when a request for it arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cached {
    /// A copy within `contentMaxAge`/`metadataMaxAge`.
    Fresh,
    /// A copy past its max age.
    Stale,
    /// Nothing (never fetched, or invalidated).
    Absent,
}

/// What the upstream answers when the proxy asks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upstream {
    Ok,
    NotFound,
    /// Unreachable, offline (`503 Repository offline`) or any other 5xx.
    Down,
}

/// The Nexus answer of a proxy read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Serve the cached copy, the upstream is not asked.
    ServeCached,
    /// Serve (and cache) what the upstream just sent.
    ServeFetched,
    /// `404`, remembered by the negative cache when it is on.
    NotFound,
    /// The format's upstream-failure answer ([`upstream_failure_status`]).
    Unavailable,
}

/// The Nexus proxy cache rule (DEEP-INV-NEXUS-FORMATS-005): a fresh copy is
/// served as is; a stale one is revalidated, and kept whatever its age when
/// the upstream lost it or is down; a path never fetched answers what the
/// upstream says, and an upstream failure is not a `404`. The native proxy
/// implements it with the settings [`native_settings`] writes for a Nexus
/// proxy; the dispatcher maps the native failure answer through
/// [`upstream_failure_status`].
pub fn decide(cached: Cached, upstream: Upstream) -> Decision {
    match (cached, upstream) {
        (Cached::Fresh, _) => Decision::ServeCached,
        (_, Upstream::Ok) => Decision::ServeFetched,
        (Cached::Stale, Upstream::NotFound | Upstream::Down) => Decision::ServeCached,
        (Cached::Absent, Upstream::NotFound) => Decision::NotFound,
        (Cached::Absent, Upstream::Down) => Decision::Unavailable,
    }
}

/// The native `repository_config` rows that make the native proxy follow
/// [`decide`]: a stale copy is served for as long as the native grace allows
/// (its maximum, 30 days past freshness) when the upstream fails, and kept
/// when the upstream answers 404/410.
pub fn native_settings() -> [(&'static str, String); 2] {
    [
        (
            "stale_if_error_grace_secs",
            crate::services::cache_classifier::STALE_IF_ERROR_GRACE_MAX_SECS.to_string(),
        ),
        (
            crate::services::upstream_not_found_policy::OnUpstreamNotFound::CONFIG_KEY,
            "keep".to_string(),
        ),
    ]
}

/// The answer of a proxy read of `format` whose upstream failed and that
/// had nothing cached: `503` with the HTML page, except pub (`500`) and
/// swift (`502`), which answer as on the oracle.
pub fn upstream_failure_status(format: &str) -> StatusCode {
    match format {
        "pub" => StatusCode::INTERNAL_SERVER_ERROR,
        "swift" => StatusCode::BAD_GATEWAY,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// Native statuses that mean "the upstream failed" (not "it does not have
/// the path"): the native proxy's `502`, an upstream timeout `504`, and a
/// `503` passed through.
pub fn is_upstream_failure(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT
    )
}

/// Formats whose proxies never remember an upstream `404` (docker: a tag
/// pushed upstream is visible at once, whatever `negativeCache` says).
pub fn has_negative_cache(format: &str) -> bool {
    format != "docker"
}

/// Nexus's default `negativeCache.timeToLive`, in minutes.
pub const DEFAULT_TTL_MINUTES: i64 = 1440;

/// The negative-cache time to live, in seconds, a Nexus `document` asks
/// for: `0` when the negative cache is off. Absent fields take the Nexus
/// defaults (on, 1440 minutes).
pub fn ttl_from_document(document: &Map<String, Value>) -> i64 {
    let block = document.get("negativeCache").and_then(Value::as_object);
    let field = |k: &str| block.and_then(|b| b.get(k)).filter(|v| !v.is_null());
    let enabled = field("enabled").and_then(Value::as_bool).unwrap_or(true);
    if !enabled {
        return 0;
    }
    let minutes = field("timeToLive")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_TTL_MINUTES);
    minutes.max(0).saturating_mul(60)
}

/// The negative-cache time to live of the repository `repository_id` in
/// seconds (`0`: do not remember upstream `404`s), `None` for a repository
/// the Nexus API has no settings for (or a failed read): the native default
/// applies. The native service asks this right before it writes the
/// negative entry of `path`, so a remembered path is recorded for
/// [`invalidate`].
pub async fn negative_cache_ttl(db: &StorePool, repository_id: Uuid, path: &str) -> Option<i64> {
    let row: Option<(String, Value)> = arsenal_store::query_as(
        "SELECT nexus_format, document FROM nexus_repo_config \
         WHERE repository_id = $1 AND nexus_type = 'proxy'",
    )
    .bind(repository_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let (format, document) = row?;
    let ttl = if has_negative_cache(&format) {
        document.as_object().map(ttl_from_document)?
    } else {
        0
    };
    if ttl > 0 {
        let recorded = arsenal_store::query(
            "INSERT INTO nexus_negative_cache (repository_id, path) VALUES ($1, $2) \
             ON CONFLICT (repository_id, path) DO UPDATE SET cached_at = NOW()",
        )
        .bind(repository_id)
        .bind(path)
        .execute(db)
        .await;
        if let Err(e) = recorded {
            tracing::debug!(%repository_id, path, error = %e, "nexus negative cache: path not recorded");
        }
    }
    Some(ttl)
}

/// Drop every remembered upstream `404` of the proxy `repo` (the Nexus
/// invalidate-cache). Best effort: a failing entry is logged and kept.
pub async fn invalidate(
    db: &StorePool,
    proxy: &crate::services::proxy_service::ProxyService,
    repo: &crate::models::repository::Repository,
) {
    let paths: Vec<String> = match arsenal_store::query_scalar(
        "SELECT path FROM nexus_negative_cache WHERE repository_id = $1",
    )
    .bind(repo.id)
    .fetch_all(db)
    .await
    {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(repo = %repo.key, error = %e, "nexus invalidate-cache: negative entries not read");
            return;
        }
    };
    for path in paths {
        if let Err(e) = proxy.invalidate_cache(repo, &path).await {
            tracing::warn!(repo = %repo.key, %path, error = %e, "nexus invalidate-cache: negative entry kept");
            continue;
        }
        let _ = arsenal_store::query(
            "DELETE FROM nexus_negative_cache WHERE repository_id = $1 AND path = $2",
        )
        .bind(repo.id)
        .bind(&path)
        .execute(db)
        .await;
    }
}

/// Make what the proxy `repository_id` has cached visible as Nexus assets:
/// every proxy-cache catalog entry without an asset row gets one, pointing at
/// the cached blob (nothing is copied; the origin trigger stamps it as a
/// proxied fetch). Entries still filling (no sha256 yet) wait for the next
/// read. A no-op for hosted and group repositories, which have no catalog.
pub async fn mirror_cached(db: &StorePool, repository_id: Uuid) {
    let mirrored = arsenal_store::query(
        "INSERT INTO artifacts \
           (id, repository_id, path, name, size_bytes, checksum_sha256, content_type, \
            storage_key, created_at, updated_at) \
         SELECT c.id, c.repository_id, ltrim(c.path, '/'), \
                regexp_replace(c.path, '^.*/', ''), c.size_bytes, c.checksum_sha256, \
                COALESCE(NULLIF(c.content_type, ''), 'application/octet-stream'), \
                c.storage_key, c.cached_at, c.cached_at \
         FROM proxy_cache_artifacts c \
         WHERE c.repository_id = $1 AND length(c.checksum_sha256) = 64 \
           AND NOT EXISTS (SELECT 1 FROM artifacts a WHERE a.repository_id = c.repository_id \
                           AND a.path IN (ltrim(c.path, '/'), '/' || ltrim(c.path, '/'))) \
         ON CONFLICT DO NOTHING",
    )
    .bind(repository_id)
    .execute(db)
    .await;
    if let Err(e) = mirrored {
        tracing::warn!(%repository_id, error = %e, "nexus assets: proxy cache not mirrored");
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ttl(v: Value) -> i64 {
        ttl_from_document(v.as_object().unwrap())
    }

    #[test]
    fn the_cache_decision_table() {
        use Cached::*;
        use Decision::*;
        let table = [
            (Fresh, Upstream::Ok, ServeCached),
            (Fresh, Upstream::NotFound, ServeCached),
            (Fresh, Upstream::Down, ServeCached),
            (Stale, Upstream::Ok, ServeFetched),
            (Stale, Upstream::NotFound, ServeCached),
            (Stale, Upstream::Down, ServeCached),
            (Absent, Upstream::Ok, ServeFetched),
            (Absent, Upstream::NotFound, NotFound),
            (Absent, Upstream::Down, Unavailable),
        ];
        for (cached, upstream, want) in table {
            assert_eq!(decide(cached, upstream), want, "{cached:?} x {upstream:?}");
        }
    }

    #[test]
    fn upstream_failures_answer_per_format() {
        assert_eq!(
            upstream_failure_status("raw"),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            upstream_failure_status("maven2"),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            upstream_failure_status("docker"),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            upstream_failure_status("pub"),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(upstream_failure_status("swift"), StatusCode::BAD_GATEWAY);
        for s in [502, 503, 504] {
            assert!(is_upstream_failure(StatusCode::from_u16(s).unwrap()));
        }
        for s in [200, 404, 500, 401] {
            assert!(!is_upstream_failure(StatusCode::from_u16(s).unwrap()));
        }
        assert!(!has_negative_cache("docker"));
        assert!(has_negative_cache("raw"));
    }

    #[test]
    fn nexus_proxies_keep_their_stale_copies() {
        let settings = native_settings();
        assert_eq!(settings[0].0, "stale_if_error_grace_secs");
        assert_eq!(settings[0].1, "2592000");
        assert_eq!(settings[1], ("on_upstream_not_found", "keep".to_string()));
    }

    #[test]
    fn the_document_decides_the_negative_cache() {
        assert_eq!(ttl(json!({})), 1440 * 60);
        assert_eq!(ttl(json!({"negativeCache": null})), 1440 * 60);
        assert_eq!(
            ttl(json!({"negativeCache": {"enabled": true, "timeToLive": 5}})),
            300
        );
        assert_eq!(
            ttl(json!({"negativeCache": {"enabled": false, "timeToLive": 1440}})),
            0
        );
        assert_eq!(
            ttl(json!({"negativeCache": {"enabled": null, "timeToLive": null}})),
            1440 * 60
        );
        assert_eq!(
            ttl(json!({"negativeCache": {"enabled": true, "timeToLive": -3}})),
            0
        );
    }
}
