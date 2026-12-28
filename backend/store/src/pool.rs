use crate::{
    Cell, Error, Executor, Graph, Record, Response, Result,
    engine::{Engine, Snapshot},
    graph::{Lease, Remote},
    view::View,
};
use std::{
    collections::HashMap,
    marker::PhantomData,
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore, broadcast};
/// Read engines that may run at once beside the projection.
const READERS: usize = 4;
/// A statement that can only read: a query, not a lease. A query that writes
/// after all (a data-modifying `WITH`) is caught by
/// [`StorePool::snapshot_read`] and run under the lock.
fn is_query(sql: &str) -> bool {
    let sql = sql.trim_start();
    let word = sql
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("");
    (word.eq_ignore_ascii_case("select") || word.eq_ignore_ascii_case("with"))
        && !crate::plan::is_lease(sql)
        // Avoid speculative execution of writable CTEs and locking reads.
        // The dirty/event check in snapshot_read is still authoritative.
        && !sql.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|token| {
            ["insert", "update", "delete", "merge", "registry_event"]
                .iter().any(|op| token.eq_ignore_ascii_case(op))
        })
}
type Events = Arc<std::sync::Mutex<Vec<(String, String)>>>;
#[derive(Clone, Debug)]
pub struct PoolOptions {
    max: u32,
    timeout: Duration,
    scope: Option<String>,
    snapshot_reads: bool,
    multi_node: bool,
    #[cfg(feature = "test-support")]
    probe: Option<(Arc<std::sync::atomic::AtomicUsize>, usize)>,
}
impl Default for PoolOptions {
    fn default() -> Self {
        Self {
            max: 16,
            timeout: Duration::from_secs(10),
            scope: None,
            multi_node: std::env::var("ARSENAL_MULTI_NODE")
                .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes" | "on")),
            snapshot_reads: std::env::var("ARSENAL_STORE_SNAPSHOT_READS")
                .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes" | "on")),
            #[cfg(feature = "test-support")]
            probe: None,
        }
    }
}
impl PoolOptions {
    /// Coordinate explicit transactions with writers in independent server processes.
    pub fn multi_node(mut self, enabled: bool) -> Self {
        self.multi_node = enabled;
        self
    }

    pub fn is_multi_node(&self) -> bool {
        self.multi_node
    }

    /// Let a query outside a transaction run on the last committed state
    /// while the projection is busy, instead of queueing for it (see
    /// [`StorePool::snapshot_read`]). Default: `ARSENAL_STORE_SNAPSHOT_READS`.
    pub fn snapshot_reads(mut self, on: bool) -> Self {
        self.snapshot_reads = on;
        self
    }
    #[cfg(feature = "test-support")]
    pub fn count_acquisitions(
        mut self,
        counter: Arc<std::sync::atomic::AtomicUsize>,
        limit: usize,
    ) -> Self {
        self.probe = Some((counter, limit));
        self
    }
    pub fn new() -> Self {
        Self::default()
    }
    pub fn max_connections(mut self, n: u32) -> Self {
        self.max = n.max(1);
        self
    }
    pub fn get_max_connections(&self) -> u32 {
        self.max
    }
    pub fn acquire_timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }
    pub fn get_acquire_timeout(&self) -> Duration {
        self.timeout
    }
    pub fn isolated(mut self, name: &str) -> Self {
        self.scope = Some(name.to_owned());
        self
    }
    pub fn connect_lazy(self, url: &str) -> Result<StorePool> {
        let tenant = std::env::var("ARSENAL_TENANT").unwrap_or_default();
        let per_test = test_scope(|key| std::env::var(key).ok());
        let remote = Remote::new(url, &tenant, self.scope.as_deref().or(per_test.as_deref()));
        let inner = Pool {
            permits: Arc::new(Semaphore::new(self.max as usize)),
            remote,
            options: self,
            view: Arc::new(Mutex::new(View::new()?)),
            pressure: Arc::default(),
            closed: AtomicBool::new(false),
            #[cfg(feature = "test-support")]
            waiters: std::sync::atomic::AtomicUsize::new(0),
            events: broadcast::channel(2048).0,
            published: std::sync::Mutex::new(None),
            readers: std::sync::Mutex::new(vec![]),
            reader_permits: Arc::new(Semaphore::new(READERS)),
        };
        Ok(StorePool(
            Arc::new(inner),
            #[cfg(feature = "test-support")]
            None,
        ))
    }
    pub async fn connect(self, url: &str) -> Result<StorePool> {
        let pool = self.connect_lazy(url)?;
        drop(pool.snapshot().await?);
        Ok(pool)
    }
}
/// Opt-in: [`TEST_SCOPE_ENV`] gives every nextest test attempt a registry
/// scope of its own. A scope is one IndentiaDB revision history with one
/// head, and the test suites shared the tenant's:
///
/// - The unit suites run eight test processes at once. They kept
///   invalidating each other's commits on the shared head (40P01) and timed
///   out on the pool, which failed hundreds of tests that pass alone.
/// - The integration suites run one test at a time. Each new process loads
///   the whole history every earlier test wrote, so the fastest test took
///   0.4 s at the start of the run and 11 s three hundred tests later.
///
/// With a scope per attempt (`NEXTEST_ATTEMPT_ID`, which names the run, the
/// test binary and the test, plus `NEXTEST_ATTEMPT` for retries), no scope
/// has two writers and every test starts on an empty head. A child process
/// (the `arsenal` binary an integration test starts) inherits the variables
/// and lands in the same scope. A pool given an explicit
/// [`PoolOptions::isolated`] scope keeps it. Production never sets the
/// variable, and outside nextest the attempt variables are absent.
pub const TEST_SCOPE_ENV: &str = "ARSENAL_STORE_SCOPE_PER_TEST";

fn test_scope(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    var(TEST_SCOPE_ENV).filter(|v| !v.is_empty() && v != "0")?;
    let attempt = var("NEXTEST_ATTEMPT_ID").filter(|v| !v.is_empty())?;
    let try_no = var("NEXTEST_ATTEMPT")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "1".into());
    Some(format!("nextest/{attempt}/{try_no}"))
}

/// Time ownership separately from the time spent waiting. Report only
/// statement fingerprints, including when a transaction is cancelled.
pub(crate) struct Projection {
    view: OwnedMutexGuard<View>,
    since: Instant,
    last_statement: Option<String>,
}

impl Deref for Projection {
    type Target = View;
    fn deref(&self) -> &View {
        &self.view
    }
}
impl DerefMut for Projection {
    fn deref_mut(&mut self) -> &mut View {
        &mut self.view
    }
}
impl Drop for Projection {
    fn drop(&mut self) {
        let held = self.since.elapsed();
        tracing::debug!(
            held_us = held.as_micros() as u64,
            statement = self.last_statement.as_deref().unwrap_or("refresh/index"),
            "registry projection released"
        );
        if held >= Duration::from_secs(1) {
            tracing::warn!(
                held_ms = held.as_millis() as u64,
                statement = self.last_statement.as_deref().unwrap_or("refresh/index"),
                "slow registry projection holder"
            );
        }
    }
}

struct Pool {
    options: PoolOptions,
    remote: Result<Remote>,
    permits: Arc<Semaphore>,
    view: Arc<Mutex<View>>,
    pressure: Arc<std::sync::Mutex<Option<Instant>>>,
    closed: AtomicBool,
    #[cfg(feature = "test-support")]
    waiters: std::sync::atomic::AtomicUsize,
    events: broadcast::Sender<Option<(String, String)>>,
    /// The projection's committed state and the head it is at, as of the
    /// last refresh or commit. Tables are shared, so this costs one map of
    /// pointers; a write afterwards copies only the tables it changes.
    published: std::sync::Mutex<Option<(String, Snapshot)>>,
    /// Idle read engines. Each keeps its own indexes between statements.
    readers: std::sync::Mutex<Vec<(Engine, Events)>>,
    reader_permits: Arc<Semaphore>,
}
/// Sets its flag when dropped: the interrupt of a snapshot read whose caller
/// went away ([`crate::engine::interruptible`]).
struct InterruptOnDrop(Arc<AtomicBool>);

impl Drop for InterruptOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub struct StorePool(
    Arc<Pool>,
    #[cfg(feature = "test-support")] Option<(Arc<Vec<String>>, bool)>,
);
impl std::fmt::Debug for StorePool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StorePool")
            .field("max", &self.0.options.max)
            .finish_non_exhaustive()
    }
}
impl StorePool {
    #[cfg(feature = "test-support")]
    pub fn with_unavailable_tables(&self, tables: &[&str], reads: bool) -> Self {
        Self(
            self.0.clone(),
            Some((
                Arc::new(tables.iter().map(|n| n.to_ascii_lowercase()).collect()),
                reads,
            )),
        )
    }

    /// A second pool on the same registry view: the two take turns on one
    /// lock, like clones of one pool, so neither can move the head under the
    /// other's open transaction. It has its own HTTP client, connection
    /// permits and `close()`, so it can live on another Tokio runtime than
    /// `self` and outlast it.
    pub fn sibling(&self, max_connections: u32) -> Result<Self> {
        let max = max_connections.max(1);
        let remote = self.remote()?.with_own_client()?;
        Ok(Self(
            Arc::new(Pool {
                permits: Arc::new(Semaphore::new(max as usize)),
                remote: Ok(remote),
                options: self.0.options.clone().max_connections(max),
                view: self.0.view.clone(),
                pressure: self.0.pressure.clone(),
                closed: AtomicBool::new(false),
                #[cfg(feature = "test-support")]
                waiters: std::sync::atomic::AtomicUsize::new(0),
                events: self.0.events.clone(),
                // Its own read engines and published state: a snapshot read
                // checks the state against the IndentiaDB head, so a write
                // through `self` is never missed.
                published: std::sync::Mutex::new(None),
                readers: std::sync::Mutex::new(vec![]),
                reader_permits: Arc::new(Semaphore::new(READERS)),
            }),
            #[cfg(feature = "test-support")]
            None,
        ))
    }

    pub async fn connect(url: &str) -> Result<Self> {
        PoolOptions::new().connect(url).await
    }
    pub fn connect_lazy(url: &str) -> Result<Self> {
        PoolOptions::new().connect_lazy(url)
    }
    pub fn options(&self) -> &PoolOptions {
        &self.0.options
    }
    pub fn size(&self) -> u32 {
        self.0.options.max
    }
    pub fn num_idle(&self) -> usize {
        self.0.permits.available_permits()
    }
    pub fn is_closed(&self) -> bool {
        self.0.closed.load(Ordering::Acquire)
    }
    pub async fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
        self.0.permits.close();
    }
    fn remote(&self) -> Result<&Remote> {
        if self.is_closed() {
            return Err(Error::PoolClosed);
        }
        self.0
            .remote
            .as_ref()
            .map_err(|e| Error::Configuration(e.to_string().into()))
    }
    /// Defer new background transfers while uploads or foreground reads wait.
    /// Siblings share the projection and therefore the same cooldown.
    pub fn under_pressure(&self) -> bool {
        self.num_idle() == 0
            || self
                .0
                .pressure
                .lock()
                .unwrap()
                .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
    }

    async fn wait_for<T>(
        &self,
        resource: &'static str,
        future: impl std::future::Future<Output = T>,
    ) -> Result<T> {
        let start = Instant::now();
        let result = tokio::time::timeout(self.0.options.timeout, future).await;
        let elapsed = start.elapsed();
        if result.is_err() || elapsed >= Duration::from_secs(1) {
            *self.0.pressure.lock().unwrap() = Some(Instant::now());
            tracing::warn!(
                resource,
                wait_ms = elapsed.as_millis() as u64,
                timed_out = result.is_err(),
                idle = self.num_idle(),
                "registry store contention"
            );
        }
        result.map_err(|_| Error::PoolTimedOut)
    }

    pub(crate) async fn snapshot(&self) -> Result<Projection> {
        let remote = self.remote()?;
        #[cfg(feature = "test-support")]
        let waiting = crate::fixtures::Waiting::new(&self.0.waiters);
        let guard = self
            .wait_for("projection", self.0.view.clone().lock_owned())
            .await?;
        let mut view = Projection {
            view: guard,
            since: Instant::now(),
            last_statement: None,
        };
        #[cfg(feature = "test-support")]
        drop(waiting);
        for event in view.refresh(remote).await? {
            let _ = self.0.events.send(Some(event));
        }
        self.publish(&view);
        Ok(view)
    }
    /// Offer `view`'s state, which must be committed (no transaction open),
    /// to [`Self::snapshot_read`].
    fn publish(&self, view: &View) {
        if self.0.options.snapshot_reads {
            *self.0.published.lock().unwrap() =
                Some((view.head().to_owned(), view.db.state.clone()));
        }
    }
    /// Whether a query outside a transaction should run on the published
    /// state. Even the first expensive read must leave the writer free.
    fn reads_beside(&self, sql: &str) -> bool {
        self.0.options.snapshot_reads && is_query(sql)
    }
    /// Run a query outside a transaction on the committed state at the
    /// current IndentiaDB head, on a read engine, without the projection
    /// lock: a slow read no longer holds up every other request.
    ///
    /// It sees every write committed before it started, as a read under the
    /// lock does, but not the open transaction that holds the projection
    /// (read committed). `None` when the statement changed state or emitted
    /// an event, or failed: the caller then runs it under the lock, so
    /// writes and errors behave exactly as before.
    async fn snapshot_read(&self, sql: &str, args: &[Cell]) -> Result<Option<Response>> {
        // A head read beside a commit can fall between the removal of the old
        // head and the arrival of the new one. Under the lock no commit of
        // this process is in flight, so let the caller read there.
        let Ok(head) = self.remote()?.head().await else {
            return Ok(None);
        };
        let published = self
            .0
            .published
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(at, _)| *at == head)
            .map(|(_, state)| state.clone());
        // Another process moved the head: catch up under the lock first.
        let state = match published {
            Some(state) => state,
            None => self.snapshot().await?.db.state.clone(),
        };
        let permit = self
            .wait_for(
                "reader_permits",
                self.0.reader_permits.clone().acquire_owned(),
            )
            .await?
            .map_err(|_| Error::PoolClosed)?;
        let idle = self.0.readers.lock().unwrap().pop();
        let pool = Arc::clone(&self.0);
        let (sql, args) = (crate::plan::lower(sql), args.to_vec());
        // Dropping this future (a request timeout, a closed connection)
        // interrupts the statement, so its engine and core come back.
        let abandoned = Arc::new(AtomicBool::new(false));
        let _interrupt_on_drop = InterruptOnDrop(Arc::clone(&abandoned));
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let (mut engine, events) = match idle {
                Some(reader) => reader,
                None => {
                    let events = Events::default();
                    (Engine::new(events.clone())?, events)
                }
            };
            engine.read_snapshot(state);
            let result = crate::engine::interruptible(abandoned, || engine.run(&sql, args));
            let pure = engine.state.dirty.is_empty() && events.lock().unwrap().is_empty();
            engine.abort();
            // Drop the shared tables, so a later write need not copy them.
            engine.state = Snapshot::default();
            pool.readers.lock().unwrap().push((engine, events));
            Ok(result.ok().filter(|_| pure))
        })
        .await
        .map_err(|e| Error::invalid(&format!("read engine: {e}")))?
    }
    #[cfg(feature = "test-support")]
    pub fn projection_waiters(&self) -> usize {
        self.0.waiters.load(Ordering::SeqCst)
    }

    #[cfg(feature = "test-support")]
    pub fn projection_in_use(&self) -> bool {
        self.0.view.try_lock().is_err()
    }

    #[cfg(feature = "test-support")]
    pub async fn fixture_has_equality_index(&self, table: &str, columns: &[&str]) -> Result<bool> {
        Ok(self.snapshot().await?.db.has_equality_index(table, columns))
    }

    #[cfg(feature = "test-support")]
    pub async fn fixture_sql(&self, sql: &str) -> Result<()> {
        self.snapshot().await?.db.fixture(sql)
    }

    #[cfg(feature = "test-support")]
    pub async fn fixture_counter(&self, name: &str) -> Result<Arc<std::sync::atomic::AtomicUsize>> {
        Ok(self
            .snapshot()
            .await?
            .db
            .counters
            .entry(name.into())
            .or_default()
            .clone())
    }
    pub async fn acquire(&self) -> Result<PoolConnection<Graph>> {
        #[cfg(feature = "test-support")]
        if let Some((counter, limit)) = &self.0.options.probe
            && counter.fetch_add(1, Ordering::SeqCst) >= *limit
        {
            return Err(Error::PoolTimedOut);
        }
        let permit = self
            .wait_for("permits", self.0.permits.clone().acquire_owned())
            .await?
            .map_err(|_| Error::PoolClosed)?;
        Ok(PoolConnection {
            conn: StoreConnection::new(self.clone()),
            permit: Some(permit),
            marker: PhantomData,
        })
    }
    pub async fn begin(&self) -> Result<Transaction<'static, Graph>> {
        let mut c = self.acquire().await?;
        c.start(true).await?;
        Ok(Transaction {
            holder: Holder::Owned(Box::new(c)),
            done: false,
        })
    }
    pub async fn lease_held(&self, class: i32, obj: i32) -> Result<bool> {
        self.remote()?.held(&format!("hydrate/{class}/{obj}")).await
    }
    /// Counts include tombstoned rows still occupying space in the projection.
    pub async fn table_counts(&self) -> Result<HashMap<String, usize>> {
        let view = self.snapshot().await?;
        Ok(view
            .db
            .state
            .tables
            .iter()
            .map(|(name, rows)| (name.clone(), rows.len()))
            .collect())
    }

    /// Read the committed tenant flag, including changes by other processes.
    pub async fn registry_read_only(&self) -> Result<bool> {
        self.snapshot().await?.db.state.registry_read_only()
    }
    pub async fn try_lease(&self, key: &str) -> Result<Option<Lease>> {
        self.remote()?.acquire(key).await
    }
}
pub struct PoolConnection<D> {
    conn: StoreConnection,
    permit: Option<OwnedSemaphorePermit>,
    marker: PhantomData<D>,
}
impl<D> Deref for PoolConnection<D> {
    type Target = StoreConnection;
    fn deref(&self) -> &Self::Target {
        &self.conn
    }
}
impl<D> DerefMut for PoolConnection<D> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.conn
    }
}
impl<D> PoolConnection<D> {
    pub fn detach(mut self) -> StoreConnection {
        self.permit.take();
        self.conn
    }
    pub fn close_on_drop(&mut self) {
        self.permit.take();
    }
    pub async fn close(self) -> Result<()> {
        drop(self);
        Ok(())
    }
}
pub struct StoreConnection {
    pool: StorePool,
    writer: Option<Lease>,
    view: Option<Projection>,
    depth: usize,
    pristine: bool,
    #[cfg(feature = "test-support")]
    savepoints_opened: usize,
    locks: HashMap<String, Lease>,
    txlocks: HashMap<String, Lease>,
    saves: Vec<usize>,
    read_only: bool,
    lock_timeout: Option<Duration>,
}
impl StoreConnection {
    fn new(pool: StorePool) -> Self {
        Self {
            pool,
            writer: None,
            view: None,
            depth: 0,
            pristine: false,
            #[cfg(feature = "test-support")]
            savepoints_opened: 0,
            locks: HashMap::new(),
            txlocks: HashMap::new(),
            saves: vec![],
            read_only: false,
            lock_timeout: None,
        }
    }
    pub async fn connect(url: &str) -> Result<Self> {
        Ok(Self::new(StorePool::connect(url).await?))
    }
    pub async fn close(self) -> Result<()> {
        drop(self);
        Ok(())
    }
    pub fn set_lock_timeout(&mut self, t: Duration) {
        self.lock_timeout = Some(t);
    }
    pub fn read_only(&mut self) {
        self.read_only = true;
    }
    #[cfg(feature = "test-support")]
    pub fn savepoints_opened(&self) -> usize {
        self.savepoints_opened
    }
    /// Explicit transactions cannot be transparently replayed. Take the
    /// tenant-wide renewable lease before reading their initial snapshot.
    /// The compare-and-swap on the revision head remains authoritative even
    /// if a node stalls through lease expiry. Readers do not need this lease.
    async fn writer_lease(&self) -> Result<Lease> {
        let deadline = tokio::time::Instant::now() + self.pool.options().timeout;
        loop {
            if let Some(lease) = self.pool.try_lease("registry/graph-writer/v1").await? {
                return Ok(lease);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::PoolTimedOut);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn start(&mut self, may_write: bool) -> Result<()> {
        if let Some(view) = &mut self.view {
            self.pristine = false;
            view.db.begin();
            #[cfg(feature = "test-support")]
            {
                self.savepoints_opened += 1;
            }
            self.saves.push(view.invalidations.lock().unwrap().len());
        } else {
            self.read_only = false;
            self.lock_timeout = None;
            let writer = if may_write && self.pool.options().multi_node {
                Some(self.writer_lease().await?)
            } else {
                None
            };
            let mut view = self.pool.snapshot().await?;
            view.db.begin();
            self.writer = writer;
            self.view = Some(view);
            self.pristine = true;
        }
        self.depth += 1;
        Ok(())
    }
    fn abort(&mut self) {
        if self.depth > 1 {
            if let Some(view) = &mut self.view {
                view.db.rollback();
                view.invalidations
                    .lock()
                    .unwrap()
                    .truncate(self.saves.pop().unwrap_or(0));
            }
            self.depth -= 1;
        } else {
            if let Some(mut view) = self.view.take() {
                view.abort()
            }
            self.depth = 0;
            self.txlocks.clear();
            self.writer = None;
        }
    }
    // Do not return an error while the previous attempt's transaction
    // leases can still make an immediate retry look like a competing writer.
    async fn abort_and_release(&mut self) {
        let locks = (self.depth == 1).then(|| std::mem::take(&mut self.txlocks));
        self.abort();
        if let Some(locks) = locks {
            for (_, lease) in locks {
                lease.release().await;
            }
        }
    }
    async fn finish(&mut self) -> Result<()> {
        if self.depth > 1 {
            self.view.as_mut().unwrap().db.release()?;
            self.depth -= 1;
            self.saves.pop();
            return Ok(());
        }
        let events = self
            .view
            .as_mut()
            .ok_or(Error::BeginFailed)?
            .commit(self.pool.remote()?)
            .await?;
        for event in events {
            let _ = self.pool.0.events.send(Some(event));
        }
        if let Some(view) = &self.view {
            self.pool.publish(view);
        }
        self.view = None;
        self.depth = 0;
        for (_, lease) in self.txlocks.drain() {
            lease.release().await;
        }
        if let Some(lease) = self.writer.take() {
            lease.release().await;
        }
        Ok(())
    }
    async fn lock(&mut self, query: &str, args: Vec<Cell>) -> Result<Response> {
        let tx = query.contains("_tx_lease");
        let unlock = query.contains("_release(");
        let key = crate::plan::lock_key(query, args)?;
        let locks = if tx {
            &mut self.txlocks
        } else {
            &mut self.locks
        };
        let ok = if query.starts_with("SELECT registry_lease_held(") {
            self.pool.remote()?.held(&key).await?
        } else if unlock {
            if let Some(lock) = locks.remove(&key) {
                lock.release().await;
                true
            } else {
                false
            }
        } else if locks.contains_key(&key) {
            true
        } else {
            let deadline = tokio::time::Instant::now()
                + self.lock_timeout.unwrap_or(self.pool.options().timeout);
            loop {
                if let Some(lock) = self.pool.try_lease(&key).await? {
                    locks.insert(key.clone(), lock);
                    break true;
                }
                if query.contains("_try_") {
                    break false;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(Error::fault("55P03", "lease acquisition timed out"));
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        Ok(Response {
            rows: vec![Record {
                names: Arc::new(vec!["locked".to_owned()]),
                data: vec![Cell::Integer(ok.into())],
            }],
            changes: 0,
        })
    }
    async fn statement(&mut self, query: String, args: Vec<Cell>) -> Result<Response> {
        // Emit only the operation. Dynamic statements can embed user data.
        let operation = match query
            .split_ascii_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_uppercase()
            .as_str()
        {
            "SELECT" => "SELECT",
            "INSERT" => "INSERT",
            "UPDATE" => "UPDATE",
            "DELETE" => "DELETE",
            "WITH" => "WITH",
            _ => "QUERY",
        };
        let start = std::time::Instant::now();
        let result = self.execute_statement(query, args).await;
        let elapsed_secs = start.elapsed().as_secs_f64();
        let rows_returned = result.as_ref().map_or(0, |r| r.rows.len() as u64);
        if elapsed_secs >= 1.0 {
            tracing::warn!(target:"arsenal_store::query",summary=operation,rows_returned,elapsed_secs,slow_threshold=?Duration::from_secs(1),"slow registry operation");
        } else {
            tracing::trace!(target:"arsenal_store::query",summary=operation,rows_returned,elapsed_secs,"registry operation");
        }
        result
    }
    async fn execute_statement(&mut self, query: String, args: Vec<Cell>) -> Result<Response> {
        let trimmed = query.trim_start();
        #[cfg(feature = "test-support")]
        if let Some((tables, reads)) = &self.pool.1 {
            let words = trimmed.to_ascii_lowercase();
            let tokens = words
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .collect::<Vec<_>>();
            let writes = tokens
                .iter()
                .any(|w| matches!(*w, "insert" | "update" | "delete"));
            if (*reads || writes) && tokens.iter().any(|w| tables.iter().any(|s| s == w)) {
                // A read runs into the timeout of a database that cannot
                // answer; a write is refused by one that can.
                return Err(if writes {
                    Error::fault("55000", "fixture table is read-only")
                } else {
                    Error::fault("57014", "canceling statement due to statement timeout")
                });
            }
        }

        if crate::plan::is_lease(trimmed) {
            let result = self.lock(trimmed, args).await?;
            // A writer in another process may have advanced the head while
            // we waited for its lease. Refresh under the lease only before
            // the first data statement. Never discard prior reads or edits.
            if self.pristine && self.depth == 1 && !self.txlocks.is_empty() {
                let view = self.view.as_mut().ok_or(Error::BeginFailed)?;
                for event in view.refresh(self.pool.remote()?).await? {
                    let _ = self.pool.0.events.send(Some(event));
                }
                view.db.begin();
            }
            return Ok(result);
        }
        if let Some(v) = &mut self.view {
            self.pristine = false;
            if v.db.stack.is_empty() {
                return Err(Error::BeginFailed);
            }
            v.db.readonly = self.read_only;
            v.last_statement = Some(crate::graph::hash(trimmed)[..12].to_owned());
            return v.statement(&query, args).await;
        }
        if self.pool.reads_beside(trimmed)
            && let Some(response) = self.pool.snapshot_read(trimmed, &args).await?
        {
            return Ok(response);
        }
        let started = std::time::Instant::now();
        let mut attempt = 0;
        loop {
            // WITH can contain a data-modifying CTE. Only autocommit
            // SELECTs bypass the writer lease. Nested starts reuse it.
            self.start(
                !trimmed
                    .split_whitespace()
                    .next()
                    .is_some_and(|op| op.eq_ignore_ascii_case("SELECT")),
            )
            .await?;
            let view = self.view.as_mut().unwrap();
            view.last_statement = Some(crate::graph::hash(trimmed)[..12].to_owned());
            let result = view.statement(&query, args.clone()).await;
            if result.is_err() {
                self.abort_and_release().await;
                return result;
            }
            match self.finish().await {
                Ok(()) => return result,
                Err(e) => {
                    self.abort_and_release().await;
                    let wait = conflict_backoff(attempt, uuid::Uuid::new_v4().as_u128());
                    if e.as_database_error().and_then(|d| d.code()).as_deref() != Some("40P01")
                        || started.elapsed() + wait > CONFLICT_RETRY_BUDGET
                    {
                        return Err(e);
                    }
                    // abort() released the view lock, so the writer that won
                    // the swap is not blocked while this one waits.
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
            }
        }
    }
}
/// How long an autocommit statement keeps replaying after it lost the race
/// for the single IndentiaDB head. Every writer swaps the same head, so under
/// concurrent load a statement can lose many times in a row; replaying it at
/// once, at most four times, as the store used to, mostly collided with the
/// same rivals again and gave up within milliseconds.
const CONFLICT_RETRY_BUDGET: Duration = Duration::from_secs(10);
const CONFLICT_BACKOFF_BASE: Duration = Duration::from_millis(5);
const CONFLICT_BACKOFF_CAP: Duration = Duration::from_millis(250);

/// Wait before replaying attempt `attempt + 1`: a uniformly random share of an
/// exponentially growing, capped window ("full jitter"), so writers that
/// collided once spread out instead of retrying in lockstep. `random` is any
/// uniformly distributed value; it is a parameter so the bounds are testable.
fn conflict_backoff(attempt: u32, random: u128) -> Duration {
    let window = CONFLICT_BACKOFF_BASE
        .saturating_mul(1 << attempt.min(16))
        .min(CONFLICT_BACKOFF_CAP);
    let micros = window.as_micros().max(1);
    Duration::from_micros((random % (micros + 1)) as u64)
}
pub trait Connection {
    fn begin(&mut self)
    -> impl std::future::Future<Output = Result<Transaction<'_, Graph>>> + Send;
}
pub use Connection as Acquire;
impl Connection for StoreConnection {
    async fn begin(&mut self) -> Result<Transaction<'_, Graph>> {
        self.start(true).await?;
        Ok(Transaction {
            holder: Holder::Borrowed(self),
            done: false,
        })
    }
}
enum Holder<'a, D> {
    Owned(Box<PoolConnection<D>>),
    Borrowed(&'a mut StoreConnection),
}
pub struct Transaction<'a, D> {
    holder: Holder<'a, D>,
    done: bool,
}
impl<D> std::fmt::Debug for Transaction<'_, D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transaction")
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}
impl<D> Deref for Transaction<'_, D> {
    type Target = StoreConnection;
    fn deref(&self) -> &Self::Target {
        match &self.holder {
            Holder::Owned(c) => c,
            Holder::Borrowed(c) => c,
        }
    }
}
impl<D> DerefMut for Transaction<'_, D> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match &mut self.holder {
            Holder::Owned(c) => c,
            Holder::Borrowed(c) => c,
        }
    }
}
impl<D> Transaction<'_, D> {
    pub async fn commit(mut self) -> Result<()> {
        self.finish().await?;
        self.done = true;
        Ok(())
    }
    pub async fn rollback(mut self) -> Result<()> {
        self.done = true;
        self.abort_and_release().await;
        Ok(())
    }
}
impl<D> Drop for Transaction<'_, D> {
    fn drop(&mut self) {
        if !self.done {
            self.abort()
        }
    }
}
impl<'a> Executor<'a> for &'a StorePool {
    type Database = Graph;
    fn run<'q>(
        self,
        query: String,
        args: Vec<Cell>,
    ) -> futures::future::BoxFuture<'q, Result<Response>>
    where
        'a: 'q,
    {
        Box::pin(async move { self.acquire().await?.statement(query, args).await })
    }
}
impl<'a> Executor<'a> for &'a mut StoreConnection {
    type Database = Graph;
    fn run<'q>(
        self,
        query: String,
        args: Vec<Cell>,
    ) -> futures::future::BoxFuture<'q, Result<Response>>
    where
        'a: 'q,
    {
        Box::pin(async move { self.statement(query, args).await })
    }
}
pub struct Listener {
    pool: StorePool,
    rx: broadcast::Receiver<Option<(String, String)>>,
    topics: Vec<String>,
}
pub struct Event(String);
impl Event {
    pub fn payload(&self) -> &str {
        &self.0
    }
}
impl Listener {
    pub async fn connect_with(pool: &StorePool) -> Result<Self> {
        pool.remote()?;
        Ok(Self {
            pool: pool.clone(),
            rx: pool.0.events.subscribe(),
            topics: vec![],
        })
    }
    pub async fn listen(&mut self, topic: &str) -> Result<()> {
        self.topics.push(topic.to_string());
        Ok(())
    }
    pub async fn recv(&mut self) -> Result<Event> {
        self.try_recv()
            .await?
            .ok_or_else(|| Error::Protocol("invalidation history gap".into()))
    }
    pub async fn listen_all<'a>(
        &mut self,
        channels: impl IntoIterator<Item = &'a str>,
    ) -> Result<()> {
        self.topics = channels.into_iter().map(str::to_string).collect();
        Ok(())
    }
    pub async fn try_recv(&mut self) -> Result<Option<Event>> {
        loop {
            tokio::select! {
            event=self.rx.recv()=>match event{
            Ok(Some((topic,arg)))=>if self.topics.contains(&topic){return Ok(Some(Event(arg)))},
            Ok(None)|Err(broadcast::error::RecvError::Lagged(_))=>return Ok(None),
            Err(_)=>return Err(Error::PoolClosed)
            },
            _=tokio::time::sleep(Duration::from_millis(500))=>{drop(self.pool.snapshot().await?);}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_query;

    #[tokio::test]
    async fn pressure_survives_a_slow_checkout_and_is_shared() {
        let pool = super::PoolOptions::new()
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_millis(5))
            .connect_lazy("http://127.0.0.1:1")
            .unwrap();
        // A sibling opens its own HTTP client and needs a tenant. The
        // standalone store suite also runs without an IndentiaDB tenant.
        let other = if std::env::var("ARSENAL_TENANT")
            .unwrap_or_default()
            .is_empty()
        {
            pool.clone()
        } else {
            pool.sibling(2).unwrap()
        };
        assert!(!pool.under_pressure());
        let c = pool.acquire().await.unwrap();
        assert!(pool.under_pressure());
        assert!(matches!(
            pool.acquire().await,
            Err(super::Error::PoolTimedOut)
        ));
        drop(c);
        assert!(other.under_pressure());
        *pool.0.pressure.lock().unwrap() =
            Some(super::Instant::now() - super::Duration::from_secs(11));
        assert!(!pool.under_pressure());
    }

    #[test]
    fn first_read_also_leaves_the_projection_free() {
        let pool = super::PoolOptions::new()
            .snapshot_reads(true)
            .connect_lazy("http://127.0.0.1:1")
            .unwrap();
        assert!(pool.reads_beside("WITH a AS (SELECT 1) SELECT * FROM a"));
        assert!(!pool.reads_beside("SELECT * FROM groups FOR UPDATE"));
    }

    #[test]
    fn only_a_query_that_is_not_a_lease_may_run_beside_the_projection() {
        for sql in [
            "SELECT 1",
            "  select count(*) FROM groups",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "SELECT\n1",
        ] {
            assert!(is_query(sql), "{sql}");
        }
        for sql in [
            "INSERT INTO groups(name) VALUES ('a')",
            "UPDATE groups SET name='b'",
            "DELETE FROM groups",
            "SELECT registry_lease($1)",
            "SELECT registry_try_tx_lease($1)",
            "WITH x AS (DELETE FROM groups RETURNING *) SELECT * FROM x",
            "WITH x AS (SELECT 1) UPDATE groups SET name='b'",
            "SELECT name FROM groups FOR UPDATE",
            "SELECT registry_event('subject','event')",
            "SAVEPOINT a",
            "SELECTED",
            "",
        ] {
            assert!(!is_query(sql), "{sql}");
        }
    }
}

#[cfg(test)]
mod conflict_backoff_tests {
    use super::*;

    fn window(attempt: u32) -> Duration {
        CONFLICT_BACKOFF_BASE
            .saturating_mul(1 << attempt.min(16))
            .min(CONFLICT_BACKOFF_CAP)
    }

    #[test]
    fn backoff_stays_inside_a_window_that_doubles_up_to_the_cap() {
        for attempt in [0, 1, 2, 5, 6, 16, 17, 100, u32::MAX] {
            let window = window(attempt);
            assert!(window <= CONFLICT_BACKOFF_CAP);
            assert_eq!(conflict_backoff(attempt, 0), Duration::ZERO);
            assert_eq!(conflict_backoff(attempt, window.as_micros()), window);
            for random in [1, 7_919, u64::MAX as u128, u128::MAX] {
                assert!(conflict_backoff(attempt, random) <= window);
            }
        }
        assert_eq!(window(0), CONFLICT_BACKOFF_BASE);
        assert_eq!(window(1), CONFLICT_BACKOFF_BASE * 2);
        assert_eq!(window(u32::MAX), CONFLICT_BACKOFF_CAP);
    }

    #[test]
    fn the_budget_allows_dozens_of_replays_at_the_capped_wait() {
        assert!(CONFLICT_RETRY_BUDGET >= CONFLICT_BACKOFF_CAP * 20);
    }
}

#[cfg(test)]
mod test_scope_tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_string())
        }
    }

    #[test]
    fn each_test_attempt_gets_its_own_scope_only_when_asked() {
        let all = [
            (TEST_SCOPE_ENV, "1"),
            ("NEXTEST_ATTEMPT_ID", "run-a:arsenal-backend$api::t"),
            ("NEXTEST_ATTEMPT", "2"),
        ];
        assert_eq!(
            test_scope(env(&all)).as_deref(),
            Some("nextest/run-a:arsenal-backend$api::t/2")
        );
        // A first attempt need not carry the counter.
        assert_eq!(
            test_scope(env(&all[..2])).as_deref(),
            Some("nextest/run-a:arsenal-backend$api::t/1")
        );
        // Not asked for: production and plain `cargo test` keep the tenant.
        assert_eq!(test_scope(env(&all[1..])), None);
        for off in ["", "0"] {
            let asked_off = [(TEST_SCOPE_ENV, off), all[1], all[2]];
            assert_eq!(test_scope(env(&asked_off)), None);
        }
        // Asked for, but not under nextest: nothing to key a scope on.
        assert_eq!(test_scope(env(&[all[0], all[2]])), None);
    }
}
