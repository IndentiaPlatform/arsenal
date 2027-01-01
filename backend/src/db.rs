//! Tenant-scoped registry data and transaction retry policy.
use crate::config::Config;
use crate::error::{DeadlockError, Result};
use arsenal_store::{PoolOptions, StorePool};
use rand::RngExt;
use std::time::Duration;

pub(crate) fn server_pool_options() -> PoolOptions {
    // Keep the explicit switch as a rollback option. Only the server opts in
    // by default, so direct store users can still request serialized reads.
    let options = PoolOptions::new();
    if std::env::var_os("ARSENAL_STORE_SNAPSHOT_READS").is_none() {
        options.snapshot_reads(true)
    } else {
        options
    }
}

pub async fn create_pool(config: &Config) -> Result<StorePool> {
    Ok(server_pool_options()
        .max_connections(config.database_max_connections)
        .acquire_timeout(Duration::from_secs(config.database_acquire_timeout_secs))
        .connect(&config.database_url)
        .await?)
}

const DEADLOCK_RETRY_ATTEMPTS: u32 = 3;

/// Backoff bounds between deadlock retries. Jittered so two replicas (or two
/// test processes) that deadlocked against each other do not re-collide in
/// lockstep on the retry.
const DEADLOCK_RETRY_BACKOFF_MS: std::ops::RangeInclusive<u64> = 50..=200;

/// Retry a whole idempotent operation when another writer changed the
/// IndentiaDB tenant head. The conditional update rejects our revision
/// before publication. A timeout may have an unknown outcome and must
/// never be retried here. The store preserves code 40P01 for conflicts.
pub(crate) async fn retry_on_deadlock<T, E, F, Fut>(
    what: &str,
    mut op: F,
) -> std::result::Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::result::Result<T, E>>,
    E: DeadlockError + std::fmt::Display,
{
    for attempt in 1..DEADLOCK_RETRY_ATTEMPTS {
        match op().await {
            Ok(value) => return Ok(value),
            Err(e) if e.is_deadlock() => {
                let backoff =
                    Duration::from_millis(rand::rng().random_range(DEADLOCK_RETRY_BACKOFF_MS));
                tracing::warn!(
                    "{}: registry write conflict (40P01) on attempt {}/{}, retrying in {}ms: {}",
                    what,
                    attempt,
                    DEADLOCK_RETRY_ATTEMPTS,
                    backoff.as_millis(),
                    e
                );
                tokio::time::sleep(backoff).await;
            }
            Err(e) => return Err(e),
        }
    }
    // Last attempt: whatever it returns is the answer, deadlock or not.
    op().await
}
