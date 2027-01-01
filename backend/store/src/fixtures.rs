//! Faults, timing and observations scoped to a single test pool. These never
//! enter a graph revision and do not require administrative privileges.

use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Waiting<'a>(&'a AtomicUsize);
impl<'a> Waiting<'a> {
    pub fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use crate::{PoolOptions, query, query_scalar};
    use std::{sync::atomic::Ordering, time::Duration};

    #[tokio::test]
    #[ignore = "requires a running IndentiaDB tenant"]
    async fn durable_registry_fixture_isolation_and_rollback() {
        let url = std::env::var("INDENTIADB_URL").unwrap();
        // This fixture tests a queued reader. The next one tests concurrent snapshots.
        let options = PoolOptions::new()
            .snapshot_reads(false)
            .isolated(&uuid::Uuid::new_v4().to_string());
        let a = options.clone().connect(&url).await.unwrap();
        let b = options.connect(&url).await.unwrap();
        let calls = a.fixture_counter("observe_insert").await.unwrap();
        a.fixture_sql(
            "CREATE TRIGGER reject_bad BEFORE INSERT ON groups WHEN NEW.name='bad'
              BEGIN SELECT RAISE(ABORT,'injected error'); END;
             CREATE TRIGGER reject_late AFTER INSERT ON groups WHEN NEW.name='late'
              BEGIN INSERT INTO fixture_veto VALUES ('late'); END;
             CREATE TRIGGER pause_writer AFTER INSERT ON groups WHEN NEW.name='slow'
              BEGIN SELECT observe_insert(); SELECT fixture_pause(200); END;",
        )
        .await
        .unwrap();
        let insert = "INSERT INTO groups(name) VALUES ($1)";
        // A failed autocommit must release its transaction lease before the
        // next attempt, even if the caller immediately retries on another node.
        let lease = "SELECT registry_try_tx_lease($1)";
        let mut conn = a.acquire().await.unwrap();
        assert!(
            query_scalar::<_, bool>(lease)
                .bind(17)
                .fetch_one(&mut *conn)
                .await
                .unwrap()
        );
        assert!(query(insert).bind("bad").execute(&mut *conn).await.is_err());
        let mut retry = b.begin().await.unwrap();
        assert!(
            query_scalar::<_, bool>(lease)
                .bind(17)
                .fetch_one(&mut *retry)
                .await
                .unwrap()
        );
        retry.rollback().await.unwrap();
        drop(conn);
        let mut tx = a.begin().await.unwrap();
        query(insert).bind("late").execute(&mut *tx).await.unwrap();
        assert!(tx.commit().await.is_err());
        let count = "SELECT COUNT(*) FROM groups WHERE name IN ('late','bad','slow')";
        let n: i64 = query_scalar(count).fetch_one(&b).await.unwrap();
        assert_eq!(n, 0);
        let writer = tokio::spawn({
            let a = a.clone();
            async move {
                query(insert).bind("slow").execute(&a).await.unwrap();
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while calls.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(a.projection_in_use());
        let reader = tokio::spawn({
            let a = a.clone();
            async move { query_scalar::<_, i64>(count).fetch_one(&a).await.unwrap() }
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while a.projection_waiters() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        writer.await.unwrap();
        assert_eq!(reader.await.unwrap(), 1);
        assert_eq!(a.projection_waiters(), 0);
        assert!(!a.projection_in_use());
        query(insert).bind("bad").execute(&b).await.unwrap();
        assert_eq!(
            query_scalar::<_, i64>(count).fetch_one(&a).await.unwrap(),
            2
        );
    }

    /// `snapshot_reads`: a query outside a transaction runs beside the
    /// transaction that holds the projection, on the committed state, and a
    /// query with a side effect still waits for the projection.
    #[tokio::test]
    #[ignore = "requires a running IndentiaDB tenant"]
    async fn a_query_runs_beside_an_open_transaction_on_committed_state() {
        let url = std::env::var("INDENTIADB_URL").unwrap();
        let pool = PoolOptions::new()
            .isolated(&uuid::Uuid::new_v4().to_string())
            .snapshot_reads(true)
            .connect(&url)
            .await
            .unwrap();
        let insert = "INSERT INTO groups(name) VALUES ($1)";
        let count = "SELECT COUNT(*) FROM groups WHERE name IN ('one','two')";
        let beside = || async {
            tokio::time::timeout(
                Duration::from_secs(5),
                query_scalar::<_, i64>(count).fetch_one(&pool),
            )
            .await
            .expect("the query waited for the open transaction")
            .unwrap()
        };
        query(insert).bind("one").execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        query(insert).bind("two").execute(&mut *tx).await.unwrap();
        assert!(pool.projection_in_use());
        // Uncommitted rows are not seen.
        assert_eq!(beside().await, 1);
        tx.commit().await.unwrap();
        assert_eq!(beside().await, 2);

        // Committed rows are seen beside the next transaction, too.
        let tx = pool.begin().await.unwrap();
        assert!(pool.projection_in_use());
        assert_eq!(beside().await, 2);
        // A query that emits an event is run under the lock, after the
        // transaction, exactly as before.
        let event = tokio::spawn({
            let pool = pool.clone();
            async move {
                query_scalar::<_, i64>("SELECT registry_event('fixture', 'beside')")
                    .fetch_one(&pool)
                    .await
                    .unwrap()
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while pool.projection_waiters() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the event query did not queue for the projection");
        assert!(!event.is_finished());
        tx.rollback().await.unwrap();
        assert_eq!(event.await.unwrap(), 1);
        assert!(!pool.projection_in_use());
    }

    #[test]
    fn conda_mark_observer_ignores_non_package_writes() {
        use crate::{Encode, Row, view::View};
        let mut view = View::new().unwrap();
        let calls = view
            .db
            .counters
            .entry("observe_conda_mark".into())
            .or_default()
            .clone();
        view.db
            .fixture(
                "CREATE TRIGGER observe_conda INSTEAD OF INSERT ON registry_conda_mark
                BEGIN SELECT observe_conda_mark(); END;",
            )
            .unwrap();
        let repo: String = view
            .run(
                "INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility)
            VALUES ('A','a','local','generic','a','private') RETURNING id",
                vec![],
            )
            .unwrap()
            .rows[0]
            .get(0);
        for (path, expected) in [("tool/1.0/file.bin", 0), ("tool/1.0/lib-1-0.conda", 1)] {
            view.run("INSERT INTO artifacts (repository_id,path,name,size_bytes,checksum_sha256,storage_key,content_type)
                VALUES ($1,$2,'test',1,repeat('a',64),$2,'application/octet-stream')",
                vec![repo.encode(),path.encode()]).unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), expected);
        }
    }
}
