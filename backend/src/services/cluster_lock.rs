//! Cross-replica hydration leases backed by IndentiaDB conditional updates.
use std::sync::Arc;
use std::time::Duration;

use arsenal_store::StorePool;
use async_trait::async_trait;

use crate::error::Result;

/// Namespace for tenant-scoped proxy hydration leases.
pub const PROXY_HYDRATION_LOCK_CLASS: i32 = 0x1609;

/// Stable FNV-1a hash shared by all replicas.
pub fn lease_object_id(lease_key: &str) -> i32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in lease_key.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash as i32
}

/// A held cross-replica lock.
///
/// Dropping the guard releases the lock (crash-safe path); [`ClusterLease::release`]
/// releases it eagerly on the happy path.
pub enum ClusterLease {
    /// A renewable, tenant-scoped IndentiaDB lease.
    Graph(RegistryLease),
    /// An in-memory lock used by unit tests (no database).
    #[cfg(test)]
    InMemory(InMemoryLease),
}

impl ClusterLease {
    /// Release immediately. A dropped guard also stops renewal.
    pub async fn release(self) {
        match self {
            ClusterLease::Graph(lease) => lease.release().await,
            #[cfg(test)]
            ClusterLease::InMemory(lease) => drop(lease),
        }
    }
}

/// Cross-replica advisory-lock seam.
///
/// Behind a trait so the hydration decorator is unit-testable with an in-memory
/// lock (no live Graph, matching the Tier-1 `--lib` CI profile). The real
/// implementation is [`RegistryLock`].
#[async_trait]
pub trait ClusterLock: Send + Sync {
    /// Try to acquire `(class, obj)` WITHOUT blocking.
    ///
    /// * `Ok(Some(_))` — acquired; the caller is the cluster leader.
    /// * `Ok(None)` — already held by another replica; the caller is a follower.
    /// * `Err(_)` — lock infrastructure failure; the caller degrades to
    ///   per-process coordination (no worse than the pre-#1609 behavior).
    async fn try_acquire(&self, class: i32, obj: i32) -> Result<Option<ClusterLease>>;

    /// Acquire `(class, obj)`, BLOCKING for at most `timeout` while another
    /// replica holds it (#4013).
    ///
    /// * `Ok(Some(_))` — acquired. For a waiter this is the wake-up signal: the
    ///   previous holder released, which the streaming leader does only after
    ///   its cache publish, so the object is now readable from the cache.
    /// * `Ok(None)` — `timeout` elapsed with the lock still held elsewhere.
    /// * `Err(_)` — lock infrastructure failure.
    ///
    /// The provided body polls [`Self::try_acquire`] every
    /// [`BLOCKING_ACQUIRE_POLL`].
    async fn acquire_blocking(
        &self,
        class: i32,
        obj: i32,
        timeout: Duration,
    ) -> Result<Option<ClusterLease>> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(lease) = self.try_acquire(class, obj).await? {
                return Ok(Some(lease));
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            tokio::time::sleep(BLOCKING_ACQUIRE_POLL.min(deadline - now)).await;
        }
    }
}

/// Poll cadence of the provided [`ClusterLock::acquire_blocking`] body.
pub const BLOCKING_ACQUIRE_POLL: Duration = Duration::from_millis(5);

#[derive(Clone)]
pub struct RegistryLock {
    pool: StorePool,
    detached: Arc<tokio::sync::Semaphore>,
}
pub const DEFAULT_LOCK_MAX_CONNECTIONS: usize = 16;
impl RegistryLock {
    pub fn new(pool: StorePool) -> Self {
        Self::with_max_connections(pool, DEFAULT_LOCK_MAX_CONNECTIONS)
    }
    pub fn with_max_connections(pool: StorePool, max: usize) -> Self {
        Self {
            pool,
            detached: Arc::new(tokio::sync::Semaphore::new(max.max(1))),
        }
    }
}
#[async_trait]
impl ClusterLock for RegistryLock {
    async fn try_acquire(&self, class: i32, obj: i32) -> Result<Option<ClusterLease>> {
        let permit = self.detached.clone().try_acquire_owned().map_err(|_| {
            crate::error::AppError::ServiceUnavailable("lease limit reached".into())
        })?;
        Ok(self
            .pool
            .try_lease(&format!("hydrate/{class}/{obj}"))
            .await?
            .map(|lease| {
                ClusterLease::Graph(RegistryLease {
                    lease,
                    _permit: permit,
                })
            }))
    }
}
pub struct RegistryLease {
    lease: arsenal_store::Lease,
    _permit: tokio::sync::OwnedSemaphorePermit,
}
impl RegistryLease {
    async fn release(self) {
        self.lease.release().await
    }
}
/// In-memory [`ClusterLock`] for unit tests: a shared set of held `(class, obj)`
/// keys so several simulated "replicas" (each wrapping this one lock) can contend
/// on ONE lock with no database.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct InMemoryClusterLock {
    held: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<(i32, i32)>>>,
}

#[cfg(test)]
#[async_trait]
impl ClusterLock for InMemoryClusterLock {
    async fn try_acquire(&self, class: i32, obj: i32) -> Result<Option<ClusterLease>> {
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        if held.contains(&(class, obj)) {
            return Ok(None);
        }
        held.insert((class, obj));
        Ok(Some(ClusterLease::InMemory(InMemoryLease {
            held: std::sync::Arc::clone(&self.held),
            key: (class, obj),
        })))
    }
}

/// A [`ClusterLock`] that always fails to acquire, for exercising the
/// coordinator's "lock infrastructure unavailable → degrade to per-process
/// single-flight" path in unit tests.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct ErroringClusterLock;

#[cfg(test)]
#[async_trait]
impl ClusterLock for ErroringClusterLock {
    async fn try_acquire(&self, _class: i32, _obj: i32) -> Result<Option<ClusterLease>> {
        Err(simulated_lock_failure())
    }
}

#[cfg(test)]
fn simulated_lock_failure() -> crate::error::AppError {
    crate::error::AppError::Database("simulated cluster-lock backend failure".to_string())
}

/// A [`ClusterLock`] whose `try_acquire` always LOSES (another replica holds the
/// key) but whose blocking wait fails, for exercising the coordinator's
/// "lock lost, then the wait itself errors" path in unit tests.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct LosingThenErroringClusterLock;

#[cfg(test)]
#[async_trait]
impl ClusterLock for LosingThenErroringClusterLock {
    async fn try_acquire(&self, _class: i32, _obj: i32) -> Result<Option<ClusterLease>> {
        Ok(None)
    }

    async fn acquire_blocking(
        &self,
        _class: i32,
        _obj: i32,
        _timeout: Duration,
    ) -> Result<Option<ClusterLease>> {
        Err(simulated_lock_failure())
    }
}

/// Guard for [`InMemoryClusterLock`]; frees its key on drop (release OR cancel),
/// mirroring the Postgres lease's crash-safe auto-release.
#[cfg(test)]
pub struct InMemoryLease {
    held: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<(i32, i32)>>>,
    key: (i32, i32),
}

#[cfg(test)]
impl Drop for InMemoryLease {
    fn drop(&mut self) {
        self.held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.key);
    }
}

#[cfg(ak_test_shard = "services-1")]
#[cfg(test)]
mod tests {
    use super::*;

    /// The connection cap itself, without a database: a detached connection no
    /// longer counts against the pool, so if this were unbounded every
    /// in-flight lock would open one more server connection. At the cap the
    /// lock must refuse (degrading the caller to per-process single-flight)
    /// rather than queue or detach another, and permits must return on drop.
    #[tokio::test]
    async fn detached_lock_connections_are_capped_and_return_on_drop() {
        let pool = arsenal_store::driver::PoolOptions::new()
            .connect_lazy("http://127.0.0.1:1")
            .expect("lazy pool");
        let lock = RegistryLock::with_max_connections(pool, 2);
        let held: Vec<_> = (0..2)
            .map(|i| {
                lock.detached
                    .clone()
                    .try_acquire_owned()
                    .unwrap_or_else(|e| panic!("permit {i}: {e}"))
            })
            .collect();
        assert!(
            matches!(
                lock.detached.clone().try_acquire_owned(),
                Err(tokio::sync::TryAcquireError::NoPermits)
            ),
            "at the cap the lock must refuse, not detach another connection"
        );
        drop(held);
        assert!(
            lock.detached.clone().try_acquire_owned().is_ok(),
            "permits return when a lease drops"
        );
    }

    /// A cap of zero would make the lock permanently unusable, so it floors at
    /// one: a misconfigured env var degrades to serial locking, never to a
    /// coordinator that can never acquire.
    #[tokio::test]
    async fn a_zero_cap_floors_at_one_connection() {
        let pool = arsenal_store::driver::PoolOptions::new()
            .connect_lazy("http://127.0.0.1:1")
            .expect("lazy pool");
        let lock = RegistryLock::with_max_connections(pool, 0);
        let held = lock
            .detached
            .clone()
            .try_acquire_owned()
            .expect("one permit is always available");
        assert!(lock.detached.clone().try_acquire_owned().is_err());
        drop(held);
    }

    #[test]
    fn lease_object_id_is_deterministic_and_key_sensitive() {
        // Same key -> same objid on every replica (the cross-replica invariant).
        assert_eq!(
            lease_object_id("proxy-cache:repo/a/b.jar"),
            lease_object_id("proxy-cache:repo/a/b.jar")
        );
        // Distinct keys almost never collide.
        assert_ne!(
            lease_object_id("proxy-cache:repo/a/b.jar"),
            lease_object_id("proxy-cache:repo/a/c.jar")
        );
    }

    #[tokio::test]
    async fn in_memory_lock_serializes_and_releases() {
        let lock = InMemoryClusterLock::default();
        let obj = lease_object_id("k");

        // First acquire wins.
        let lease = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("no error")
            .expect("acquired");
        // A second contender for the same key loses while the lease is held.
        assert!(lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("no error")
            .is_none());

        // Releasing frees the key so a later contender can win.
        lease.release().await;
        let reborn = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("no error");
        assert!(reborn.is_some(), "key must be re-acquirable after release");
    }

    #[tokio::test]
    async fn in_memory_lock_releases_on_guard_drop() {
        let lock = InMemoryClusterLock::default();
        let obj = lease_object_id("drop-key");
        {
            let _lease = lock
                .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
                .await
                .expect("no error")
                .expect("acquired");
            // guard dropped at end of scope WITHOUT calling release()
        }
        assert!(
            lock.try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
                .await
                .expect("no error")
                .is_some(),
            "dropping the guard must auto-release the lock"
        );
    }

    #[tokio::test]
    async fn in_memory_lock_independent_keys_do_not_contend() {
        let lock = InMemoryClusterLock::default();
        let a = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, lease_object_id("a"))
            .await
            .expect("no error");
        let b = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, lease_object_id("b"))
            .await
            .expect("no error");
        assert!(a.is_some() && b.is_some(), "distinct keys never contend");
    }

    /// Tier-2: the REAL Postgres advisory lock serializes two contenders on one
    /// key, releases eagerly via `release`, and — the crash-safety guarantee —
    /// releases when the detached-connection guard is simply dropped. No-ops when
    /// `INDENTIADB_URL` is unset (matches the rest of the DB-backed suite).
    #[tokio::test]
    async fn indentiadb_advisory_lock_serializes_and_releases_on_drop() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(pool) = tdh::try_pool().await else {
            return;
        };
        let lock = RegistryLock::new(pool);
        let key = format!("proxy-cache:pgtest-{}", uuid::Uuid::new_v4());
        let obj = lease_object_id(&key);

        // Leader acquires; a concurrent contender for the same key loses.
        let lease = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("query ok")
            .expect("acquired");
        assert!(
            lock.try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
                .await
                .expect("query ok")
                .is_none(),
            "a peer must not acquire the same key while it is held"
        );

        // Explicit release frees it for the next winner.
        lease.release().await;
        let reborn = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("query ok")
            .expect("re-acquired after release");

        // Crash path: drop the guard WITHOUT release; the detached connection
        // closes and Postgres releases the session lock. Poll for re-acquire.
        drop(reborn);
        let mut freed = false;
        for _ in 0..40 {
            if let Some(guard) = lock
                .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
                .await
                .expect("query ok")
            {
                guard.release().await;
                freed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            freed,
            "dropping the guard must release the advisory lock (connection close)"
        );
    }

    #[tokio::test]
    async fn provided_blocking_acquire_waits_for_release_then_wins() {
        let lock = InMemoryClusterLock::default();
        let obj = lease_object_id("blocking");
        let held = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("no error")
            .expect("acquired");
        let waiter = {
            let lock = lock.clone();
            tokio::spawn(async move {
                lock.acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, obj, Duration::from_secs(5))
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiter.is_finished(), "waiter blocks while the key is held");
        held.release().await;
        let won = waiter.await.expect("join").expect("no error");
        assert!(won.is_some(), "waiter acquires once the holder releases");
    }

    #[tokio::test]
    async fn provided_blocking_acquire_times_out_while_held() {
        let lock = InMemoryClusterLock::default();
        let obj = lease_object_id("blocking-timeout");
        let _held = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("no error")
            .expect("acquired");
        let got = lock
            .acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, obj, Duration::from_millis(20))
            .await
            .expect("no error");
        assert!(
            got.is_none(),
            "timeout while held is Ok(None), not an error"
        );
    }

    #[tokio::test]
    async fn blocking_acquire_surfaces_backend_errors() {
        let err = ErroringClusterLock
            .acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, 1, Duration::from_millis(5))
            .await;
        assert!(err.is_err());
        let err = LosingThenErroringClusterLock
            .acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, 1, Duration::from_millis(5))
            .await;
        assert!(err.is_err());
    }

    /// Tier-2 (#4013): the REAL blocking advisory wait wakes when the holder
    /// releases, times out with `Ok(None)` (SQLSTATE 55P03 under
    /// `lock_timeout`) while it is held, and a cancelled wait never leaves a
    /// lock behind. Two separate pools stand in for two replicas.
    #[tokio::test]
    async fn indentiadb_blocking_acquire_wakes_on_release_and_times_out() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(pool_a) = tdh::try_pool().await else {
            return;
        };
        let Some(pool_b) = tdh::try_pool().await else {
            return;
        };
        let replica_a = RegistryLock::new(pool_a);
        let replica_b = RegistryLock::new(pool_b);
        let key = format!("proxy-cache:pgblock-{}", uuid::Uuid::new_v4());
        let obj = lease_object_id(&key);

        let held = replica_a
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("query ok")
            .expect("acquired");

        // Timeout while held: Ok(None), not an error.
        let started = std::time::Instant::now();
        let timed_out = replica_b
            .acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, obj, Duration::from_millis(150))
            .await
            .expect("lock_timeout maps to Ok(None)");
        assert!(timed_out.is_none());
        assert!(started.elapsed() >= Duration::from_millis(140));

        // A cancelled wait must not leave a lock behind once the holder goes.
        let cancelled = tokio::time::timeout(
            Duration::from_millis(50),
            replica_b.acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, obj, Duration::from_secs(30)),
        )
        .await;
        assert!(cancelled.is_err(), "wait was still blocked when cancelled");

        // Wake on release.
        let waiter = tokio::spawn(async move {
            replica_b
                .acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, obj, Duration::from_secs(30))
                .await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiter.is_finished(), "waiter blocks while held");
        held.release().await;
        let woke = tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("waiter woke promptly after release")
            .expect("join")
            .expect("query ok")
            .expect("acquired after release");
        woke.release().await;

        // Nothing leaked: the key is free again.
        let free = replica_a
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, obj)
            .await
            .expect("query ok")
            .expect("free after the waiter released");
        free.release().await;
    }
    // Cancelling a waiting worker must release its permit. Dropping
    // a leader also schedules release of the remote lease.
    #[tokio::test]
    async fn cancelled_wait_returns_permit_and_leader_drop_allows_reelection() {
        let Some(pool) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let leader = RegistryLock::new(pool.clone());
        let follower = RegistryLock::with_max_connections(pool, 1);
        let id = lease_object_id(&uuid::Uuid::new_v4().to_string());
        let held = leader
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, id)
            .await
            .unwrap()
            .unwrap();
        let wait =
            follower.acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, id, Duration::from_secs(5));
        assert!(tokio::time::timeout(Duration::from_millis(100), wait)
            .await
            .is_err());
        assert_eq!(follower.detached.available_permits(), 1);
        drop(held);
        let next = follower
            .acquire_blocking(PROXY_HYDRATION_LOCK_CLASS, id, Duration::from_secs(5))
            .await
            .unwrap()
            .unwrap();
        next.release().await;
    }

    /// At the cap, the lock must refuse rather than detach another connection,
    /// and the refused key must not be left locked on the server.
    #[tokio::test]
    async fn indentiadb_advisory_lock_detached_connections_are_capped() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(pool) = tdh::try_pool().await else {
            return;
        };
        let lock = RegistryLock::with_max_connections(pool, 1);
        let key = |k: &str| lease_object_id(&format!("cap-{k}-{}", uuid::Uuid::new_v4()));
        let held = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, key("a"))
            .await
            .expect("query ok")
            .expect("acquired");
        let b = key("b");
        assert!(
            lock.try_acquire(PROXY_HYDRATION_LOCK_CLASS, b)
                .await
                .is_err(),
            "a full cap must error, not detach another connection"
        );
        assert!(lock
            .acquire_blocking(
                PROXY_HYDRATION_LOCK_CLASS,
                key("c"),
                Duration::from_millis(50)
            )
            .await
            .is_err());
        held.release().await;
        let again = lock
            .try_acquire(PROXY_HYDRATION_LOCK_CLASS, b)
            .await
            .expect("query ok")
            .expect("the refused key was not left locked");
        again.release().await;
    }
}
