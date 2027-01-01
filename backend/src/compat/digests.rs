//! Persisted SHA-1/MD5 (compat plan 1.3).
//!
//! Many native writers store only SHA-256, leaving `artifacts.checksum_sha1`
//! and `checksum_md5` NULL. The Artifactory surface needs both for ETags,
//! `X-Checksum-*` headers, checksum searches and build-info lookups, so they
//! are computed once from the stored body and written to the native columns:
//! lazily by the item readers (bounded by [`LAZY_MAX_BYTES`]), in the
//! background after a deploy of a larger file, and by a one-shot backfill
//! for rows that predate this.

use std::sync::Arc;

use arsenal_store::StorePool;
use futures::StreamExt as _;
use uuid::Uuid;

use crate::services::artifact_service::MultiHasher;
use crate::storage::{StorageLocation, StorageRegistry};

/// Largest body hashed on the request path; larger ones are hashed in the
/// background ([`spawn_ensure`]) or by the backfill.
pub const LAZY_MAX_BYTES: i64 = 64 << 20;

/// Rows the backfill reads per query.
const BACKFILL_BATCH: i64 = 200;

/// Delay before the backfill starts, so it does not compete with startup.
const BACKFILL_DELAY: std::time::Duration = std::time::Duration::from_secs(60);

/// Bodies hashed at once; a request-path hash that finds none free gives up
/// instead of queueing (M10 of the wave-core review).
const HASH_PERMITS: usize = 4;

/// How long a body that could not be hashed is not tried again.
const FAILURE_TTL: std::time::Duration = std::time::Duration::from_secs(600);

/// Advisory lock key of the one-shot backfill, so one replica runs it.
const BACKFILL_LOCK: i64 = 0x4146_4447_5354_0001;

/// Process-wide bounds on hashing: a concurrency cap, the artifacts being
/// hashed now (a second request for one waits for nothing and gets `None`)
/// and the recent failures.
struct Limits {
    permits: Arc<tokio::sync::Semaphore>,
    in_flight: std::sync::Mutex<std::collections::HashSet<Uuid>>,
    failed: std::sync::Mutex<std::collections::HashMap<Uuid, std::time::Instant>>,
}

fn limits() -> &'static Limits {
    static LIMITS: std::sync::OnceLock<Limits> = std::sync::OnceLock::new();
    LIMITS.get_or_init(|| Limits {
        permits: Arc::new(tokio::sync::Semaphore::new(HASH_PERMITS)),
        in_flight: Default::default(),
        failed: Default::default(),
    })
}

/// The claim on hashing artifact `id`; released on drop.
struct Claim(Uuid);

impl Drop for Claim {
    fn drop(&mut self) {
        let mut set = limits().in_flight.lock().unwrap_or_else(|p| p.into_inner());
        set.remove(&self.0);
    }
}

impl Limits {
    /// Claim `id` unless it is being hashed or failed recently.
    fn claim(&self, id: Uuid) -> Option<Claim> {
        {
            let mut failed = self.failed.lock().unwrap_or_else(|p| p.into_inner());
            failed.retain(|_, at| at.elapsed() < FAILURE_TTL);
            if failed.contains_key(&id) {
                return None;
            }
        }
        let mut set = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        // Lazily: an eager `Claim(id)` for an id already in flight would be dropped
        // while `set` is still locked, and `Claim::drop` locks `in_flight` again
        // (std Mutex, not reentrant) - a deadlock that also released the other
        // request's claim.
        set.insert(id).then(|| Claim(id))
    }

    /// Whether `id` is being hashed or failed recently.
    fn busy(&self, id: Uuid) -> bool {
        let failed = self.failed.lock().unwrap_or_else(|p| p.into_inner());
        if failed.get(&id).is_some_and(|at| at.elapsed() < FAILURE_TTL) {
            return true;
        }
        drop(failed);
        let set = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        set.contains(&id)
    }

    fn fail(&self, id: Uuid) {
        let mut failed = self.failed.lock().unwrap_or_else(|p| p.into_inner());
        failed.insert(id, std::time::Instant::now());
    }
}

/// What [`ensure`] needs to know about one artifact.
#[derive(Debug, arsenal_store::FromRow)]
struct Stored {
    storage_key: String,
    sha256: String,
    size_bytes: i64,
    sha1: Option<String>,
    md5: Option<String>,
    backend: String,
    storage_path: String,
}

/// The pair to report: a stored value wins over a computed one.
fn merged(
    stored: (Option<String>, Option<String>),
    computed: (String, String),
) -> (String, String) {
    (
        stored.0.unwrap_or(computed.0),
        stored.1.unwrap_or(computed.1),
    )
}

/// Whether a body of `size` bytes may be hashed under `max_bytes`.
fn within(size: i64, max_bytes: Option<i64>) -> bool {
    max_bytes.is_none_or(|m| size <= m)
}

/// `(sha1, md5)` of artifact `id`, computing and storing whichever is
/// missing. `None` when the row is gone, larger than `max_bytes`, its body
/// cannot be read, or the body's SHA-256 is not the recorded one (nothing
/// is stored then).
pub async fn ensure(
    db: &StorePool,
    registry: &StorageRegistry,
    id: Uuid,
    max_bytes: Option<i64>,
) -> Option<(String, String)> {
    let row: Stored = arsenal_store::query_as(
        "SELECT a.storage_key, a.checksum_sha256::text AS sha256, a.size_bytes, \
                a.checksum_sha1::text AS sha1, a.checksum_md5::text AS md5, \
                r.storage_backend AS backend, r.storage_path \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()?;
    if let (Some(sha1), Some(md5)) = (&row.sha1, &row.md5) {
        return Some((sha1.trim().to_string(), md5.trim().to_string()));
    }
    if !within(row.size_bytes, max_bytes) {
        return None;
    }
    let limits = limits();
    let _claim = limits.claim(id)?;
    // On the request path (`max_bytes` set) a busy hasher means no digest
    // now; background work waits for its turn.
    let _permit = match max_bytes {
        Some(_) => limits.permits.clone().try_acquire_owned().ok()?,
        None => limits.permits.clone().acquire_owned().await.ok()?,
    };
    let computed = hash(registry, &row).await;
    let Some(d) = computed else {
        limits.fail(id);
        return None;
    };
    if !d.sha256.eq_ignore_ascii_case(row.sha256.trim()) {
        tracing::warn!(artifact = %id, "stored body does not match its SHA-256; digests not recorded");
        limits.fail(id);
        return None;
    }
    if let Err(e) = arsenal_store::query(
        "UPDATE artifacts SET checksum_sha1 = COALESCE(checksum_sha1, $2), \
                checksum_md5 = COALESCE(checksum_md5, $3) \
         WHERE id = $1 AND (checksum_sha1 IS NULL OR checksum_md5 IS NULL)",
    )
    .bind(id)
    .bind(&d.sha1)
    .bind(&d.md5)
    .execute(db)
    .await
    {
        tracing::warn!(artifact = %id, error = %e, "digests not recorded");
    }
    Some(merged((row.sha1, row.md5), (d.sha1, d.md5)))
}

/// The digests of `row`'s stored body; `None` when it cannot be read.
async fn hash(
    registry: &StorageRegistry,
    row: &Stored,
) -> Option<crate::services::artifact_service::ContentDigests> {
    let storage = registry
        .backend_for(&StorageLocation {
            backend: row.backend.clone(),
            path: row.storage_path.clone(),
        })
        .ok()?;
    let mut body = storage.get_stream(&row.storage_key).await.ok()?;
    let mut hasher = MultiHasher::new();
    while let Some(chunk) = body.next().await {
        hasher.update(&chunk.ok()?);
    }
    Some(hasher.finalize())
}

/// [`ensure`] without a size bound, off the request path.
pub fn spawn_ensure(db: StorePool, registry: Arc<StorageRegistry>, id: Uuid) {
    // Every read of a large file without digests lands here: one task per
    // artifact at a time, none for a recent failure.
    if limits().busy(id) {
        return;
    }
    tokio::spawn(async move {
        ensure(&db, &registry, id, None).await;
    });
}

/// Fill the digests of every live artifact missing one; returns how many
/// were filled. Rows that cannot be hashed are skipped, not retried.
pub async fn backfill(db: &StorePool, registry: &StorageRegistry) -> usize {
    let mut last = Uuid::nil();
    let mut filled = 0;
    loop {
        let ids: Vec<Uuid> = match arsenal_store::query_scalar(
            "SELECT id FROM artifacts \
             WHERE (checksum_sha1 IS NULL OR checksum_md5 IS NULL) \
               AND is_deleted = false AND id > $1 \
             ORDER BY id LIMIT $2",
        )
        .bind(last)
        .bind(BACKFILL_BATCH)
        .fetch_all(db)
        .await
        {
            Ok(ids) => ids,
            Err(e) => {
                tracing::warn!(error = %e, "digest backfill stopped");
                return filled;
            }
        };
        let Some(&end) = ids.last() else {
            return filled;
        };
        for id in ids {
            if ensure(db, registry, id, None).await.is_some() {
                filled += 1;
            }
        }
        last = end;
    }
}

/// Run [`backfill`] once, shortly after startup, on the one replica that
/// takes its advisory lock (M10 of the wave-core review).
pub fn spawn_backfill(db: StorePool, registry: Arc<StorageRegistry>) {
    tokio::spawn(async move {
        tokio::time::sleep(BACKFILL_DELAY).await;
        // The session lock lives as long as this connection is held.
        let Ok(mut conn) = db.acquire().await else {
            return;
        };
        let locked: bool = arsenal_store::query_scalar("SELECT registry_try_lease($1)")
            .bind(BACKFILL_LOCK)
            .fetch_one(&mut *conn)
            .await
            .unwrap_or(false);
        if !locked {
            return;
        }
        let filled = backfill(&db, &registry).await;
        if filled > 0 {
            tracing::info!(filled, "SHA-1/MD5 recorded for stored artifacts");
        }
        let _ = arsenal_store::query("SELECT registry_release($1)")
            .bind(BACKFILL_LOCK)
            .execute(&mut *conn)
            .await;
    });
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_stored_digest_wins_over_a_computed_one() {
        let computed = ("s1".to_string(), "m1".to_string());
        assert_eq!(
            merged((None, None), computed.clone()),
            ("s1".into(), "m1".into())
        );
        assert_eq!(
            merged((Some("s0".into()), None), computed.clone()),
            ("s0".into(), "m1".into())
        );
        assert_eq!(
            merged((None, Some("m0".into())), computed),
            ("s1".into(), "m0".into())
        );
    }

    #[test]
    fn a_claim_is_exclusive_and_a_failure_blocks_retries() {
        let l = limits();
        let id = Uuid::new_v4();
        let first = l.claim(id).expect("free");
        assert!(l.busy(id));
        assert!(l.claim(id).is_none());
        drop(first);
        assert!(!l.busy(id));
        l.fail(id);
        assert!(l.busy(id));
        assert!(l.claim(id).is_none());
    }

    #[test]
    fn the_size_bound_is_inclusive_and_optional() {
        assert!(within(10, None));
        assert!(within(10, Some(10)));
        assert!(!within(11, Some(10)));
        assert!(within(LAZY_MAX_BYTES, Some(LAZY_MAX_BYTES)));
    }

    /// An artifact stored with SHA-256 only gets SHA-1/MD5 recorded; one
    /// whose body does not match its SHA-256 gets nothing.
    #[tokio::test]
    async fn missing_digests_are_computed_once_and_stored() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().to_string();
        let registry = StorageRegistry::new(HashMap::new(), "filesystem".into());
        let storage = registry
            .backend_for(&StorageLocation {
                backend: "filesystem".into(),
                path: root.clone(),
            })
            .unwrap();
        let body = bytes::Bytes::from_static(b"hello\n");
        storage.put("k/good", body.clone()).await.unwrap();
        storage.put("k/bad", body.clone()).await.unwrap();
        let mut h = MultiHasher::new();
        h.update(&body);
        let want = h.finalize();

        let key = format!("digests-{}", Uuid::new_v4());
        let repo: Uuid = arsenal_store::query_scalar(
            "INSERT INTO repositories (key, name, format, repo_type, storage_backend, storage_path) \
             VALUES ($1, $1, 'generic', 'local', 'filesystem', $2) RETURNING id",
        )
        .bind(&key)
        .bind(&root)
        .fetch_one(&db)
        .await
        .unwrap();
        let insert = |path: &'static str, sha256: String| {
            let db = db.clone();
            async move {
                arsenal_store::query_scalar::<_, Uuid>(
                    "INSERT INTO artifacts (repository_id, path, name, size_bytes, \
                     checksum_sha256, content_type, storage_key) \
                     VALUES ($1, $2, $2, 6, $3, 'text/plain', 'k/' || $2) RETURNING id",
                )
                .bind(repo)
                .bind(path)
                .bind(sha256)
                .fetch_one(&db)
                .await
                .unwrap()
            }
        };
        let good = insert("good", want.sha256.clone()).await;
        let bad = insert("bad", "0".repeat(64)).await;

        assert_eq!(ensure(&db, &registry, good, Some(5)).await, None);
        assert_eq!(
            ensure(&db, &registry, good, None).await,
            Some((want.sha1.clone(), want.md5.clone()))
        );
        let stored: (Option<String>, Option<String>) = arsenal_store::query_as(
            "SELECT checksum_sha1::text, checksum_md5::text FROM artifacts WHERE id = $1",
        )
        .bind(good)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(stored, (Some(want.sha1.clone()), Some(want.md5.clone())));
        // Stored now: answered without reading the body, whatever the bound.
        assert_eq!(
            ensure(&db, &registry, good, Some(0)).await,
            Some((want.sha1.clone(), want.md5.clone()))
        );

        assert_eq!(ensure(&db, &registry, bad, None).await, None);
        let bad_row: Option<String> =
            arsenal_store::query_scalar("SELECT checksum_sha1::text FROM artifacts WHERE id = $1")
                .bind(bad)
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(bad_row, None);

        // The backfill skips the unreadable row and ends.
        backfill(&db, &registry).await;
        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(repo)
            .execute(&db)
            .await
            .unwrap();
    }
}
