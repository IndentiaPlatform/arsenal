//! Faults, timing and observations scoped to a single test pool. These never
//! enter a graph revision and do not require administrative privileges.
use crate::Result;
use rusqlite::{functions::FunctionFlags, Connection};
use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering},
    Arc,
};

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

pub fn counter(db: &Connection, name: &str) -> Result<Arc<AtomicUsize>> {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    db.create_scalar_function(name, 0, FunctionFlags::SQLITE_UTF8, move |_| {
        Ok((calls.fetch_add(1, Ordering::SeqCst) + 1) as i64)
    })?;
    Ok(count)
}

pub fn install(db: &Connection) -> Result<Arc<AtomicU64>> {
    let pause = Arc::new(AtomicU64::new(0));
    let requested = pause.clone();
    db.create_scalar_function("fixture_pause", 1, FunctionFlags::SQLITE_UTF8, move |ctx| {
        requested.store(u64::from(ctx.get::<u32>(0)?), Ordering::SeqCst);
        Ok(0)
    })?;
    // Test builders use a repeated character for predictable SHA-256 values.
    db.create_scalar_function("repeat", 2, FunctionFlags::SQLITE_UTF8, |ctx| {
        let text = ctx.get::<String>(0)?;
        let count = ctx.get::<u32>(1)? as usize;
        if count > 65536 || text.len().saturating_mul(count) > 65536 {
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(text.repeat(count))
    })?;
    Ok(pause)
}

#[cfg(test)]
mod tests {
    use crate::{query, query_scalar, PoolOptions};
    use std::{sync::atomic::Ordering, time::Duration};

    #[tokio::test]
    #[ignore = "requires a running IndentiaDB tenant"]
    async fn durable_registry_fixture_isolation_and_rollback() {
        let url = std::env::var("INDENTIADB_URL").unwrap();
        let options = PoolOptions::new().isolated(&uuid::Uuid::new_v4().to_string());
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
        assert!(query(insert).bind("bad").execute(&a).await.is_err());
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

    #[test]
    fn conda_mark_observer_ignores_non_package_writes() {
        use crate::{view::View, Encode, Row};
        let mut view = View::new().unwrap();
        let calls = super::counter(&view.db, "observe_conda_mark").unwrap();
        view.db
            .execute_batch(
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
