//! Arsenal's tenant-scoped IndentiaDB store.

pub mod archive;
pub mod error;
#[cfg(feature = "test-support")]
mod fixtures;
pub mod pool;
pub mod query;
mod registry_mode;
pub use registry_mode::READ_ONLY_SETTING;
mod row;
pub mod url;
mod view;
pub use graph::Lease;
mod graph;
mod pattern;
mod plan;
pub use arsenal_store_derive::{FromRow, Type, query, query_as, query_scalar};
pub use error::{Error, Result};
pub use pattern::registry_pattern;
pub use pool::*;
pub use query::*;
pub use row::*;
mod engine;
pub use engine::overview::{PackageCatalog, PackageRecord, Publication, StorageTotals};
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub enum Cell {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}
impl Encode for Cell {
    fn encode(&self) -> Cell {
        self.clone()
    }
}
impl Decode for Cell {
    fn decode(v: &Cell) -> Result<Self> {
        Ok(v.clone())
    }
}
pub struct Graph;
pub mod driver {
    pub use crate::{Arguments, Listener, PoolOptions, Record, StorePool};
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schema_integrity_and_parameter_order() {
        let mut view = view::View::new().unwrap();
        let result = view
            .run(
                "SELECT count(*) FROM registry_catalog WHERE type='table'",
                vec![],
            )
            .unwrap();
        assert_eq!(result.rows[0].get::<i64, _>(0), 317);
        let result = view
            .run(
                "SELECT $2::TEXT, $1::integer, '$1::text', 'escaped ''text'''",
                vec![1.encode(), "abc".encode()],
            )
            .unwrap();
        assert_eq!(result.rows[0].get::<String, _>(0), "abc");
        assert_eq!(result.rows[0].get::<i64, _>(1), 1);
        assert_eq!(result.rows[0].get::<String, _>(2), "$1::text");
    }
    #[tokio::test]
    #[ignore = "requires a running IndentiaDB tenant"]
    async fn durable_registry() {
        let url = std::env::var("INDENTIADB_URL").unwrap();
        let scope = uuid::Uuid::new_v4().to_string();
        let opts = PoolOptions::new().isolated(&scope);
        let pool = opts.clone().connect(&url).await.unwrap();
        let id: uuid::Uuid =
            query_scalar("INSERT INTO users (username,email) VALUES ($1,$2) RETURNING id")
                .bind("reader")
                .bind("reader@example.invalid")
                .fetch_one(&pool)
                .await
                .unwrap();
        let mut tx = pool.begin().await.unwrap();
        query("UPDATE users SET is_admin = TRUE WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .unwrap();
        drop(tx);
        let other = opts.clone().connect(&url).await.unwrap();
        let row: (uuid::Uuid, String, bool) =
            query_as("SELECT id,username,is_admin FROM users WHERE id=$1")
                .bind(id)
                .fetch_one(&other)
                .await
                .unwrap();
        assert_eq!(row, (id, "reader".into(), false));
        let mut tx = pool.begin().await.unwrap();
        let mut stale = other.begin().await.unwrap();
        for t in [&mut tx, &mut stale] {
            query("UPDATE users SET is_active=false WHERE id=$1")
                .bind(id)
                .execute(&mut **t)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        assert!(stale.commit().await.is_err());
        let active: bool = query_scalar("SELECT is_active FROM users WHERE id=$1")
            .bind(id)
            .fetch_one(&other)
            .await
            .unwrap();
        assert!(!active);
        let lock = pool.try_lease("test").await.unwrap().unwrap();
        assert!(other.try_lease("test").await.unwrap().is_none());
        lock.release().await;
        other
            .try_lease("test")
            .await
            .unwrap()
            .unwrap()
            .release()
            .await;
        query("DELETE FROM users WHERE id=$1")
            .bind(id)
            .execute(&other)
            .await
            .unwrap();
        let count: i64 = query_scalar("SELECT count(*) FROM users WHERE id=$1")
            .bind(id)
            .fetch_one(&opts.connect(&url).await.unwrap())
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
}
#[cfg(test)]
#[test]
#[ignore = "supply a captured inventory of literal query plans"]
fn prepare_inventory() {
    // Parse every statement and exercise its paths on the synthetic full
    // snapshot. A null argument can legitimately fail a required field. Count
    // those separately from completed statements and unexpected failures.
    let mut view = view::View::new().unwrap();
    view.db.replay = true;
    for rows in view.db.state.tables.values_mut() {
        *rows = Default::default();
    }
    for line in include_str!("../tests/fixtures/registry-v1.ndjson").lines() {
        let item: serde_json::Value = serde_json::from_str(line).unwrap();
        if let Some(row) = item.get("row") {
            view.db
                .import_row(item["table"].as_str().unwrap(), row)
                .unwrap();
        }
    }
    view.db.replay = false;
    view.db.state.dirty.clear();
    let mut leases = 0;
    let mut executed = 0;
    let mut required = 0;
    let input = std::env::var("ARSENAL_QUERY_INVENTORY").unwrap();
    let statements: Vec<(String, String)> =
        serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
    let mut failed = vec![];
    for (file, sql) in &statements {
        if plan::is_lease(sql.trim_start()) {
            leases += 1;
            plan::lock_key(sql, Vec::new()).unwrap();
            continue;
        }
        let plan = plan::lower(sql);
        let result = engine::Engine::parameter_count(&plan).and_then(|n| {
            view.db.begin();
            let result = view.db.run(&plan, vec![Cell::Null; n]);
            view.db.rollback();
            view.invalidations.lock().unwrap().clear();
            result
        });
        match result {
            Ok(_) => executed += 1,
            Err(Error::Database(f)) if f.state == "23502" => required += 1,
            Err(Error::Protocol(reason)) if reason == "invalid or missing string" => required += 1,
            Err(e) => failed.push((file, e.to_string(), sql, plan)),
        }
    }
    eprintln!(
        "{} statements, {leases} leases, {executed} executed, {required} null inputs rejected, {} unexpected failures",
        statements.len(),
        failed.len()
    );

    std::fs::write(
        std::env::var("ARSENAL_QUERY_REPORT").unwrap(),
        serde_json::to_string(&failed).unwrap(),
    )
    .unwrap();
    assert!(failed.is_empty())
}

#[cfg(test)]
mod contract {
    use super::*;
    use serde_json::Value;
    fn claim_sql() -> &'static str {
        let raw = include_str!("../../src/services/scan_queue.rs");
        let start = raw
            .find("WITH waiting AS (")
            .expect("scan queue claim query");
        raw[start..].split_once("\"#").unwrap().0
    }
    pub(super) fn claim(owner: &str) -> Query<'static, Graph, Record> {
        query(claim_sql())
            .bind(2_i64)
            .bind(owner)
            .bind(300_f64)
            .bind(1_i64)
            .bind(100)
            .bind(50)
            .bind(600_f64)
            .bind(10)
            .bind(0)
    }
    #[test]
    fn archive_round_trip_preserves_types() {
        let mut view = view::View::new().unwrap();
        for table in archive::tables() {
            let query = format!(
                "SELECT {} FROM \"{table}\" t",
                archive::project(table).unwrap()
            );
            view.validate(&query)
                .unwrap_or_else(|e| panic!("export {table}: {e}"));
        }
        let id = uuid::Uuid::new_v4();
        view.run("INSERT INTO users (id,username,email,is_admin) VALUES ($1,'archie','arch@example.invalid',true)",vec![id.encode()]).unwrap();
        let sql = "SELECT row_to_json(t) FROM users t WHERE id=$1";
        let saved = view.run(sql, vec![id.encode()]).unwrap().rows[0].get::<Value, _>(0);
        assert_eq!(saved["is_admin"], true);
        assert_eq!(saved["username"], "archie");
        view.run("DELETE FROM users WHERE id=$1", vec![id.encode()])
            .unwrap();
        view.run(
            &archive::insert("users", &saved, false).unwrap(),
            vec![saved.encode()],
        )
        .unwrap();
        assert_eq!(
            view.run(sql, vec![id.encode()]).unwrap().rows[0].get::<Value, _>(0),
            saved
        );
        assert!(archive::insert("users;DELETE FROM users", &saved, false).is_err());
    }
    #[test]
    fn search_uses_package_prefixes_and_version() {
        let mut view = view::View::new().unwrap();
        for (terms, expected) in [
            ("log4j:*", true),
            ("log4j:* & 2.14:*", true),
            ("log4j:* & 2.15:*", false),
            ("og4j:*", false),
            ("", false),
        ] {
            let r = view
                .run(
                    "SELECT registry_matches('Log4J-core','org/apache/log4j','2.14.1',$1)",
                    vec![terms.encode()],
                )
                .unwrap();
            assert_eq!(r.rows[0].get::<bool, _>(0), expected);
        }
    }
    /// Separate pools behave like separate processes: each holds its own view
    /// and races the others for the one IndentiaDB head. Every autocommit
    /// insert must land, however often it loses that race on the way.
    #[tokio::test(flavor = "multi_thread", worker_threads = 16)]
    #[ignore = "requires an isolated IndentiaDB tenant"]
    async fn durable_registry_concurrent_autocommit_writers() {
        const WRITERS: usize = 16;
        const ROWS: usize = 20;
        let url = std::env::var("INDENTIADB_URL").unwrap();
        let scope = uuid::Uuid::new_v4().to_string();
        let opts = PoolOptions::new().isolated(&scope);
        async fn users(opts: &PoolOptions, url: &str) -> i64 {
            query_scalar("SELECT count(*) FROM users")
                .fetch_one(&opts.clone().connect(url).await.unwrap())
                .await
                .unwrap()
        }
        let before = users(&opts, &url).await;
        let mut writers = Vec::new();
        for w in 0..WRITERS {
            let pool = opts.clone().connect(&url).await.unwrap();
            writers.push(tokio::spawn(async move {
                for r in 0..ROWS {
                    let name = format!("writer-{w}-{r}");
                    query("INSERT INTO users (username,email) VALUES ($1,$2)")
                        .bind(&name)
                        .bind(format!("{name}@example.invalid"))
                        .execute(&pool)
                        .await
                        .map_err(|e| format!("{name}: {e}"))?;
                }
                Ok::<_, String>(())
            }));
        }
        for writer in writers {
            writer.await.unwrap().unwrap();
        }
        assert_eq!(users(&opts, &url).await - before, (WRITERS * ROWS) as i64);
    }
    /// A sibling pool waits for the other pool's open transaction. An
    /// independent pool on the same scope does not: it moves the head, and the
    /// transaction loses with 40P01.
    #[cfg(feature = "test-support")]
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires an isolated IndentiaDB tenant"]
    async fn durable_registry_sibling_pool_does_not_race_open_transactions() {
        const INSERT: &str = "INSERT INTO users (username,email) VALUES ($1,$1)";
        let url = std::env::var("INDENTIADB_URL").unwrap();
        for independent in [true, false] {
            let scope = uuid::Uuid::new_v4().to_string();
            let opts = PoolOptions::new().isolated(&scope);
            let pool = opts.clone().connect(&url).await.unwrap();
            let other = if independent {
                opts.connect(&url).await.unwrap()
            } else {
                pool.sibling(2).unwrap()
            };
            let observer = other.clone();
            let mut tx = pool.begin().await.unwrap();
            query(INSERT).bind("tx").execute(&mut *tx).await.unwrap();
            let rival =
                tokio::spawn(async move { query(INSERT).bind("rival").execute(&other).await });
            if independent {
                rival.await.unwrap().unwrap();
                let lost = tx.commit().await.unwrap_err();
                assert_eq!(
                    lost.as_database_error().unwrap().code().as_deref(),
                    Some("40P01")
                );
            } else {
                while observer.projection_waiters() == 0 && !rival.is_finished() {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                assert!(!rival.is_finished(), "the sibling must wait for the lock");
                tx.commit().await.unwrap();
                rival.await.unwrap().unwrap();
            }
        }
    }
    #[tokio::test]
    #[ignore = "requires an isolated IndentiaDB tenant"]
    async fn durable_registry_queue() {
        let url = std::env::var("INDENTIADB_URL").unwrap();
        let scope = uuid::Uuid::new_v4().to_string();
        let opts = PoolOptions::new().isolated(&scope);
        let pool = opts.clone().connect(&url).await.unwrap();
        let id:uuid::Uuid=query_scalar("INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility) VALUES ('Fixture','unit','local','generic','/test','private') RETURNING id").fetch_one(&pool).await.unwrap();
        for (name, priority) in [("low", 10), ("high", 100), ("medium", 50)] {
            query("INSERT INTO scan_queue (kind,repository_id,cache_path,digest,priority) VALUES ('proxy_file',$1,$2,$2,$3)").bind(id).bind(name).bind(priority).execute(&pool).await.unwrap();
        }
        let mut read = pool.begin().await.unwrap();
        read.read_only();
        assert!(
            query("DELETE FROM scan_queue")
                .execute(&mut *read)
                .await
                .is_err()
        );
        read.rollback().await.unwrap();
        let jobs = claim("alpha").fetch_all(&pool).await.unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].get::<String, _>("cache_path"), "high");
        assert_eq!(jobs[1].get::<String, _>("cache_path"), "medium");
        assert_ne!(
            jobs[0].get::<uuid::Uuid, _>("claim_token"),
            jobs[1].get::<uuid::Uuid, _>("claim_token")
        );
        drop(pool);
        let reopened = opts.clone().connect(&url).await.unwrap();
        let jobs = claim("beta").fetch_all(&reopened).await.unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].get::<String, _>("cache_path"), "low");
        assert!(
            claim("gamma")
                .fetch_all(&reopened)
                .await
                .unwrap()
                .is_empty()
        );
        let other = PoolOptions::new()
            .isolated(&format!("{scope}-other"))
            .connect(&url)
            .await
            .unwrap();
        let n: i64 = query_scalar("SELECT COUNT(*) FROM scan_queue")
            .fetch_one(&other)
            .await
            .unwrap();
        assert_eq!(n, 0);
        query("DELETE FROM scan_queue")
            .execute(&reopened)
            .await
            .unwrap();
        let n: i64 = query_scalar("SELECT count(*) FROM scan_queue")
            .fetch_one(&opts.connect(&url).await.unwrap())
            .await
            .unwrap();
        assert_eq!(n, 0, "unfiltered deletion must also be durable");
    }
}

#[cfg(test)]
mod invariants;
