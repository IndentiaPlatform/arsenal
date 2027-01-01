//! Per-repository debounced index worker.
//!
//! A change marks `(repository, scope)` dirty, both in memory and in
//! `compat_fmt_index_state` (migration 701). One tokio task per dirty key
//! waits until [`DEBOUNCE`] has passed since the last change, then rebuilds
//! the scope. Changes during a build schedule one more build after it, never
//! a second one in parallel. Across replicas, a PostgreSQL advisory lock per
//! key lets one replica build while the others reschedule. [`resume`]
//! re-queues the scopes a restart left dirty.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tokio::time::Instant;
use uuid::Uuid;

use crate::api::SharedState;
use crate::services::cluster_lock::{lease_object_id, ClusterLock, RegistryLock};

/// Quiet time after the last change before a scope is rebuilt.
pub const DEBOUNCE: Duration = Duration::from_millis(1500);

/// Advisory-lock class for index builds (`classid`, separate from the
/// proxy-hydration class `0x1609`).
pub const LOCK_CLASS: i32 = 0x0701;

/// A dirty index: repository and scope.
pub type Key = (Uuid, String);

#[derive(Debug)]
struct Slot {
    due: Instant,
    running: bool,
    dirty_again: bool,
}

/// What a worker does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Sleep until the deadline (a later change moved it).
    Wait(Instant),
    /// Rebuild now.
    Build,
    /// Nothing is pending; the worker ends.
    Done,
}

/// The debounce bookkeeping, free of I/O.
#[derive(Debug, Default)]
pub struct Debouncer {
    slots: HashMap<Key, Slot>,
}

impl Debouncer {
    /// A change at `now`. `true` when no worker owns the key yet and the
    /// caller must start one.
    pub fn touch(&mut self, key: &Key, now: Instant) -> bool {
        match self.slots.get_mut(key) {
            Some(slot) => {
                slot.due = now + DEBOUNCE;
                if slot.running {
                    slot.dirty_again = true;
                }
                false
            }
            None => {
                self.slots.insert(
                    key.clone(),
                    Slot {
                        due: now + DEBOUNCE,
                        running: false,
                        dirty_again: false,
                    },
                );
                true
            }
        }
    }

    /// The worker's next step at `now`.
    pub fn poll(&mut self, key: &Key, now: Instant) -> Step {
        match self.slots.get_mut(key) {
            None => Step::Done,
            Some(slot) if slot.running => Step::Done,
            Some(slot) if now < slot.due => Step::Wait(slot.due),
            Some(slot) => {
                slot.running = true;
                Step::Build
            }
        }
    }

    /// A build ended. `true` when a change arrived meanwhile and the worker
    /// must go on (its next [`poll`](Self::poll) waits for the new deadline).
    pub fn finished(&mut self, key: &Key) -> bool {
        match self.slots.get_mut(key) {
            Some(slot) if slot.dirty_again => {
                slot.running = false;
                slot.dirty_again = false;
                true
            }
            _ => {
                self.slots.remove(key);
                false
            }
        }
    }

    /// Another replica holds the build: try again one debounce later.
    pub fn retry(&mut self, key: &Key, now: Instant) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.running = false;
            slot.dirty_again = false;
            slot.due = now + DEBOUNCE;
        }
    }

    pub fn is_pending(&self, key: &Key) -> bool {
        self.slots.contains_key(key)
    }
}

fn debouncer() -> &'static Mutex<Debouncer> {
    static D: OnceLock<Mutex<Debouncer>> = OnceLock::new();
    D.get_or_init(Default::default)
}

fn with<T>(f: impl FnOnce(&mut Debouncer) -> T) -> T {
    let mut guard = debouncer().lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

/// Mark `(repo_id, scope)` dirty and make sure a worker will rebuild it.
pub async fn enqueue(state: &SharedState, repo_id: Uuid, scope: &str) {
    if let Err(e) = arsenal_store::query(
        "INSERT INTO compat_fmt_index_state (repository_id, scope, dirty_at) \
         VALUES ($1, $2, now()) \
         ON CONFLICT (repository_id, scope) DO UPDATE SET dirty_at = now()",
    )
    .bind(repo_id)
    .bind(scope)
    .execute(&state.db)
    .await
    {
        tracing::warn!(error = %e, %repo_id, scope, "Index state could not be marked dirty");
    }
    schedule(state, (repo_id, scope.to_string()));
}

fn schedule(state: &SharedState, key: Key) {
    if with(|d| d.touch(&key, Instant::now())) {
        tokio::spawn(work(state.clone(), key));
    }
}

async fn work(state: SharedState, key: Key) {
    let lock = RegistryLock::new(state.db.clone());
    let obj = lease_object_id(&format!("{}:{}", key.0, key.1));
    loop {
        match with(|d| d.poll(&key, Instant::now())) {
            Step::Done => return,
            Step::Wait(due) => tokio::time::sleep_until(due).await,
            Step::Build => {
                let lease = match lock.try_acquire(LOCK_CLASS, obj).await {
                    Ok(Some(lease)) => Some(lease),
                    Ok(None) => {
                        with(|d| d.retry(&key, Instant::now()));
                        continue;
                    }
                    // Lock infrastructure failure: build without it.
                    Err(_) => None,
                };
                build(&state, &key).await;
                if let Some(lease) = lease {
                    lease.release().await;
                }
                if !with(|d| d.finished(&key)) {
                    return;
                }
            }
        }
    }
}

async fn build(state: &SharedState, (repo_id, scope): &Key) {
    let started = chrono::Utc::now();
    match crate::compat::formats::hooks::build(state, *repo_id, scope).await {
        Ok(()) => {
            let done = arsenal_store::query(
                "UPDATE compat_fmt_index_state SET built_at = $3 \
                 WHERE repository_id = $1 AND scope = $2 AND dirty_at <= $3",
            )
            .bind(repo_id)
            .bind(scope)
            .bind(started)
            .execute(&state.db)
            .await;
            if let Err(e) = done {
                tracing::warn!(error = %e, %repo_id, scope, "Index state could not be marked built");
            }
        }
        Err(e) => tracing::warn!(error = %e, %repo_id, scope, "Index build failed"),
    }
}

/// Re-queue the scopes a restart left dirty. Runs once per process.
pub fn resume(state: &SharedState) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) || tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let dirty: Vec<(Uuid, String)> = match arsenal_store::query_as(
            "SELECT repository_id, scope FROM compat_fmt_index_state \
             WHERE built_at IS NULL OR dirty_at > built_at",
        )
        .fetch_all(&state.db)
        .await
        {
            Ok(rows) => rows,
            Err(e) => {
                tracing::debug!(error = %e, "Dirty index scopes could not be listed");
                return;
            }
        };
        for key in dirty {
            schedule(&state, key);
        }
    });
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn key(scope: &str) -> Key {
        (Uuid::nil(), scope.to_string())
    }

    #[test]
    fn first_change_starts_a_worker_later_ones_do_not() {
        let mut d = Debouncer::default();
        let t0 = Instant::now();
        assert!(d.touch(&key(""), t0));
        assert!(!d.touch(&key(""), t0));
        assert!(d.touch(&key("other"), t0));
        assert!(d.is_pending(&key("")));
    }

    #[test]
    fn a_build_waits_for_quiet_time() {
        let mut d = Debouncer::default();
        let t0 = Instant::now();
        d.touch(&key(""), t0);
        assert_eq!(d.poll(&key(""), t0), Step::Wait(t0 + DEBOUNCE));
        // Another change moves the deadline.
        let t1 = t0 + Duration::from_millis(1000);
        d.touch(&key(""), t1);
        assert_eq!(d.poll(&key(""), t0 + DEBOUNCE), Step::Wait(t1 + DEBOUNCE));
        assert_eq!(d.poll(&key(""), t1 + DEBOUNCE), Step::Build);
        // One build in flight per key.
        assert_eq!(d.poll(&key(""), t1 + DEBOUNCE), Step::Done);
        assert!(!d.finished(&key("")));
        assert!(!d.is_pending(&key("")));
        assert_eq!(d.poll(&key(""), t1 + DEBOUNCE), Step::Done);
    }

    #[test]
    fn a_change_during_a_build_runs_one_more_build() {
        let mut d = Debouncer::default();
        let t0 = Instant::now();
        d.touch(&key(""), t0);
        assert_eq!(d.poll(&key(""), t0 + DEBOUNCE), Step::Build);
        let t1 = t0 + DEBOUNCE + Duration::from_millis(10);
        assert!(!d.touch(&key(""), t1), "the running worker owns it");
        assert!(d.finished(&key("")));
        assert_eq!(d.poll(&key(""), t1), Step::Wait(t1 + DEBOUNCE));
        assert_eq!(d.poll(&key(""), t1 + DEBOUNCE), Step::Build);
        assert!(!d.finished(&key("")));
    }

    #[test]
    fn a_build_held_elsewhere_is_retried() {
        let mut d = Debouncer::default();
        let t0 = Instant::now();
        d.touch(&key(""), t0);
        assert_eq!(d.poll(&key(""), t0 + DEBOUNCE), Step::Build);
        let t1 = t0 + DEBOUNCE;
        d.retry(&key(""), t1);
        assert_eq!(d.poll(&key(""), t1), Step::Wait(t1 + DEBOUNCE));
        // Retrying an unknown key is harmless.
        d.retry(&key("nope"), t1);
        assert!(!d.is_pending(&key("nope")));
    }

    #[test]
    fn index_builds_have_their_own_lock_class() {
        assert_ne!(
            LOCK_CLASS,
            crate::services::cluster_lock::PROXY_HYDRATION_LOCK_CLASS
        );
    }
}
