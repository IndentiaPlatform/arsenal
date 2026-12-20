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
    time::Duration,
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
}
type Events = Arc<std::sync::Mutex<Vec<(String, String)>>>;
#[derive(Clone, Debug)]
pub struct PoolOptions {
    max: u32,
    timeout: Duration,
    scope: Option<String>,
    snapshot_reads: bool,
    #[cfg(feature = "test-support")]
    probe: Option<(Arc<std::sync::atomic::AtomicUsize>, usize)>,
}
impl Default for PoolOptions {
    fn default() -> Self {
        Self {
            max: 16,
            timeout: Duration::from_secs(10),
            scope: None,
            snapshot_reads: std::env::var("ARSENAL_STORE_SNAPSHOT_READS")
                .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes" | "on")),
            #[cfg(feature = "test-support")]
            probe: None,
        }
    }
}
impl PoolOptions {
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
        let remote = Remote::new(url, &tenant, self.scope.as_deref());
        let inner = Pool {
            permits: Arc::new(Semaphore::new(self.max as usize)),
            remote,
            options: self,
            view: Arc::new(Mutex::new(View::new()?)),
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
struct Pool {
    options: PoolOptions,
    remote: Result<Remote>,
    permits: Arc<Semaphore>,
    view: Arc<Mutex<View>>,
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
    async fn snapshot(&self) -> Result<OwnedMutexGuard<View>> {
        let remote = self.remote()?;
        #[cfg(feature = "test-support")]
        let waiting = crate::fixtures::Waiting::new(&self.0.waiters);
        let mut view =
            tokio::time::timeout(self.0.options.timeout, self.0.view.clone().lock_owned())
                .await
                .map_err(|_| Error::PoolTimedOut)?;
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
    /// state: snapshot reads are on and the projection is busy.
    fn reads_beside(&self, sql: &str) -> bool {
        self.0.options.snapshot_reads && is_query(sql) && self.0.view.try_lock().is_err()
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
        let head = self.remote()?.head().await?;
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
        let permit = tokio::time::timeout(
            self.0.options.timeout,
            self.0.reader_permits.clone().acquire_owned(),
        )
        .await
        .map_err(|_| Error::PoolTimedOut)?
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
            engine.state = state;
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
        let permit = tokio::time::timeout(
            self.0.options.timeout,
            self.0.permits.clone().acquire_owned(),
        )
        .await
        .map_err(|_| Error::PoolTimedOut)?
        .map_err(|_| Error::PoolClosed)?;
        Ok(PoolConnection {
            conn: StoreConnection::new(self.clone()),
            permit: Some(permit),
            marker: PhantomData,
        })
    }
    pub async fn begin(&self) -> Result<Transaction<'static, Graph>> {
        let mut c = self.acquire().await?;
        c.start().await?;
        Ok(Transaction {
            holder: Holder::Owned(Box::new(c)),
            done: false,
        })
    }
    pub async fn lease_held(&self, class: i32, obj: i32) -> Result<bool> {
        self.remote()?.held(&format!("hydrate/{class}/{obj}")).await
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
    view: Option<OwnedMutexGuard<View>>,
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
    async fn start(&mut self) -> Result<()> {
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
            let mut view = self.pool.snapshot().await?;
            view.db.begin();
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
        let ok = if unlock {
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
            if (*reads
                || tokens
                    .iter()
                    .any(|w| matches!(*w, "insert" | "update" | "delete")))
                && tokens.iter().any(|w| tables.iter().any(|s| s == w))
            {
                return Err(Error::fault("57014", "fixture table unavailable"));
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
            return v.statement(&query, args).await;
        }
        if self.pool.reads_beside(trimmed)
            && let Some(response) = self.pool.snapshot_read(trimmed, &args).await?
        {
            return Ok(response);
        }
        for attempt in 0..4 {
            self.start().await?;
            let result = self
                .view
                .as_mut()
                .unwrap()
                .statement(&query, args.clone())
                .await;
            if result.is_err() {
                self.abort();
                return result;
            }
            match self.finish().await {
                Ok(()) => return result,
                Err(e) => {
                    self.abort();
                    if attempt == 3
                        || e.as_database_error().and_then(|d| d.code()).as_deref() != Some("40P01")
                    {
                        return Err(e);
                    }
                }
            }
        }
        unreachable!()
    }
}
pub trait Connection {
    fn begin(&mut self)
    -> impl std::future::Future<Output = Result<Transaction<'_, Graph>>> + Send;
}
pub use Connection as Acquire;
impl Connection for StoreConnection {
    async fn begin(&mut self) -> Result<Transaction<'_, Graph>> {
        self.start().await?;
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
        let locks = (self.depth == 1).then(|| std::mem::take(&mut self.txlocks));
        self.abort();
        self.done = true;
        if let Some(locks) = locks {
            for (_, lease) in locks {
                lease.release().await;
            }
        }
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
            "SAVEPOINT a",
            "SELECTED",
            "",
        ] {
            assert!(!is_query(sql), "{sql}");
        }
    }
}
