//! Isolated IndentiaDB graph fixtures. No shared tables or test database creation.
#![allow(dead_code)]

use arsenal_store::StorePool;

#[cfg(test)]
pub(crate) mod otel;
#[cfg(test)]
pub(crate) mod props;

/// Environment variable that marks the database as **required**. When set to a
/// truthy value, a missing `INDENTIADB_URL` or a connect failure becomes a hard
/// test failure instead of a silent skip. The CI DB-backed jobs set it so the
/// suite can no longer "fiction-green" against an unreachable database.
pub const REQUIRE_DB_ENV: &str = "AK_TESTS_REQUIRE_DB";

/// True when the harness must have a working database, i.e. [`REQUIRE_DB_ENV`]
/// is set to a truthy value (`1`/`true`/`yes`).
pub fn tests_require_db() -> bool {
    matches!(
        std::env::var(REQUIRE_DB_ENV)
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Pure skip-vs-fail decision, factored out so it can be unit-tested without
/// touching process-global env or panicking.
///
/// Returns `true` when the harness must FAIL LOUDLY (the database is required
/// but unavailable); `false` when it is fine to proceed or to skip cleanly.
pub fn must_fail_loud(db_available: bool, db_required: bool) -> bool {
    db_required && !db_available
}

/// Panic with a fiction-green diagnostic when the database is required but
/// unavailable; otherwise do nothing. `why` describes what was unavailable.
fn enforce_db_available(db_available: bool, why: &str) {
    if must_fail_loud(db_available, tests_require_db()) {
        panic!(
            "{REQUIRE_DB_ENV} is set (database REQUIRED) but {why}. Refusing to \
             silently skip DB-backed tests, which would report a false PASS \
             ('fiction-green'). Provide a reachable INDENTIADB_URL or unset \
             {REQUIRE_DB_ENV} for a DB-free local run. See issue #2924."
        );
    }
}

/// Resolve the test `INDENTIADB_URL`, honoring the require-DB signal.
///
/// * `Some(url)` when `INDENTIADB_URL` is set.
/// * `None` when it is unset **and** the DB is not required (legitimate local
///   skip).
/// * PANICS when it is unset **and** the DB *is* required ([`REQUIRE_DB_ENV`]).
pub fn require_db_url() -> Option<String> {
    let url = std::env::var("INDENTIADB_URL").ok();
    enforce_db_available(url.is_some(), "INDENTIADB_URL is unset");
    url
}

/// Turn a connect `Result` into the harness's skip-or-fail decision.
///
/// * `Some(value)` on success.
/// * `None` on failure when the DB is not required (legitimate local skip).
/// * PANICS on failure when the DB *is* required ([`REQUIRE_DB_ENV`]), surfacing
///   the underlying connect error instead of a false PASS.
pub fn on_connect_result<T>(result: Result<T, arsenal_store::Error>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(err) => {
            enforce_db_available(false, &format!("the database is unreachable: {err}"));
            None
        }
    }
}

pub async fn try_pool_with(max_connections: u32) -> Option<StorePool> {
    let url = require_db_url()?;
    let pool = on_connect_result(
        arsenal_store::PoolOptions::new()
            .max_connections(max_connections)
            .connect(&url)
            .await,
    )?;
    ensure_download_event_dispatch(&pool);
    Some(pool)
}

/// The dispatcher is global, but each async test drops its runtime and may
/// close its own pool. Keep the workers and their connection alive together
/// for the lifetime of this test process.
///
/// The workers write on a sibling of the test's pool, as production runs them
/// on the server's own pool. On an independent pool they were a second writer:
/// the statistics of a download moved the registry head while the test's next
/// publish was in flight, and that publish failed with a lock conflict.
fn ensure_download_event_dispatch(test_pool: &StorePool) {
    use crate::services::download_event_dispatch::{
        dispatch_installed, start_download_event_dispatch,
    };
    use std::sync::OnceLock;
    static WORKERS: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    WORKERS.get_or_init(|| {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("test-download-events")
            .enable_all()
            .build()
            .expect("create download event runtime");
        {
            let _guard = runtime.enter();
            let pool = test_pool.sibling(2).expect("create download event pool");
            start_download_event_dispatch(pool, tokio_util::sync::CancellationToken::new());
            assert!(dispatch_installed(), "download dispatcher unavailable");
        }
        runtime
    });
}

pub async fn bounded_connect(
    url: &str,
) -> Result<arsenal_store::StoreConnection, arsenal_store::Error> {
    bounded_connect_with(url, std::time::Duration::from_secs(5)).await
}
async fn bounded_connect_with(
    url: &str,
    timeout: std::time::Duration,
) -> Result<arsenal_store::StoreConnection, arsenal_store::Error> {
    tokio::time::timeout(timeout, arsenal_store::StoreConnection::connect(url))
        .await
        .map_err(|_| arsenal_store::Error::PoolTimedOut)?
}
pub struct IsolatedDb {
    pub pool: StorePool,
    pub name: String,
}
impl std::ops::Deref for IsolatedDb {
    type Target = StorePool;
    fn deref(&self) -> &StorePool {
        &self.pool
    }
}
pub async fn try_isolated_pool() -> Option<IsolatedDb> {
    let url = require_db_url()?;
    let name = uuid::Uuid::new_v4().simple().to_string();
    let pool = on_connect_result(
        arsenal_store::PoolOptions::new()
            .isolated(&name)
            .connect(&url)
            .await,
    )?;
    Some(IsolatedDb { pool, name })
}
#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fiction_green_only_blocked_when_required_and_unavailable() {
        // Database present -> never fail loud, regardless of the flag.
        assert!(!must_fail_loud(true, true));
        assert!(!must_fail_loud(true, false));
        // Database absent but NOT required -> legitimate local skip.
        assert!(!must_fail_loud(false, false));
        // Database absent AND required -> the fiction-green case we must block.
        assert!(must_fail_loud(false, true));
    }

    /// Regression test for the #2986 hang: a listener that ACCEPTS the TCP
    /// connection but never speaks HTTP must yield a bounded
    /// connect error, not park the caller forever. Before the fix, the
    /// `*_serial_lock` guards issued a raw un-timed `StoreConnection::connect`,
    /// so this exact shape (a dead container's still-forwarded port, a
    /// wedged proxy) hung the storage-GC / scanner test modules — and every
    /// test queued behind their module serial locks — indefinitely.
    #[tokio::test]
    async fn bounded_connect_fails_instead_of_hanging_on_silent_listener() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind silent listener");
        let addr = listener.local_addr().expect("local addr");
        // Accept and HOLD sockets without ever responding, so the client is
        // neither refused nor answered — the pre-fix forever-park shape.
        let _server = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                if let Ok((socket, _)) = listener.accept().await {
                    held.push(socket);
                }
            }
        });
        let url = format!("http://{addr}");
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            bounded_connect_with(&url, std::time::Duration::from_millis(500)),
        )
        .await
        .expect("bounded_connect must return well before the outer 10s budget");
        assert!(
            result.is_err(),
            "a silent listener must surface a connect error, not a connection"
        );
    }
}
