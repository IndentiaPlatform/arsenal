//! Rebuildable in-process query evaluator. No file, network endpoint, or
//! fallback persistence. Only IndentiaDB can acknowledge a write.
use crate::{graph::Remote, plan, Cell, Error, Record, Response, Result};
use rusqlite::{
    config::DbConfig,
    hooks::{AuthAction, AuthContext, Authorization},
    params_from_iter, Connection, OptionalExtension,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use uuid::Uuid;
const SCHEMA: &str = include_str!("schema.sql");
const BOOTSTRAP: &str = include_str!("seed.sql");
#[derive(Serialize, Deserialize)]
struct Change {
    table: String,
    id: i64,
    fields: Option<Vec<Value>>,
}
#[derive(Serialize, Deserialize)]
struct Revision {
    parent: String,
    nonce: Uuid,
    changes: Vec<Change>,
    #[serde(default)]
    events: Vec<(String, String)>,
}
fn encode(v: Cell) -> Value {
    match v {
        Cell::Null => Value::Null,
        Cell::Integer(v) => json!(v),
        Cell::Real(v) => json!(v),
        Cell::Text(s) => Value::String(s),
        Cell::Blob(data) => json!({"bytes":hex::encode(data)}),
    }
}
fn decode(v: Value) -> Result<Cell> {
    Ok(match v {
        Value::String(s) => Cell::Text(s),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Cell::Integer(i)
            } else {
                Cell::Real(n.as_f64().ok_or_else(|| Error::invalid("number"))?)
            }
        }
        Value::Null => Cell::Null,
        v => Cell::Blob(
            hex::decode(v["bytes"].as_str().ok_or_else(|| Error::invalid("blob"))?)
                .map_err(|_| Error::invalid("bytes"))?,
        ),
    })
}
type Dirty = Arc<Mutex<BTreeSet<(String, i64)>>>;
pub(crate) struct View {
    pub db: Connection,
    #[cfg(feature = "test-support")]
    pause: Arc<std::sync::atomic::AtomicU64>,
    dirty: Dirty,
    head: String,
    pub invalidations: Arc<Mutex<Vec<(String, String)>>>,
}
impl View {
    pub fn new() -> Result<Self> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "PRAGMA temp_store=MEMORY; PRAGMA foreign_keys=ON; PRAGMA recursive_triggers=OFF;",
        )?;
        let invalidations = Arc::new(Mutex::new(Vec::new()));
        plan::register(&db, invalidations.clone())?;
        #[cfg(feature = "test-support")]
        let pause = crate::fixtures::install(&db)?;
        db.execute_batch(SCHEMA)?;
        db.execute_batch("BEGIN; PRAGMA defer_foreign_keys=ON;")?;
        db.execute_batch(BOOTSTRAP)?;
        db.execute_batch("COMMIT;")?;
        db.execute_batch(include_str!("rules.sql"))?;
        db.execute_batch(include_str!("rpm.sql"))?;
        let dirty = Dirty::default();
        let inserted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let marker = inserted.clone();
        db.create_scalar_function(
            "registry_inserted",
            0,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8,
            move |_| Ok(marker.load(std::sync::atomic::Ordering::Relaxed)),
        )?;
        let sink = dirty.clone();
        // SQLite's fast path for DELETE without a predicate skips update_hook.
        // SQLITE_IGNORE for SQLITE_DELETE still permits the delete, but makes
        // SQLite visit each row so the revision includes every removal.
        db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Delete { .. } if ctx.database_name == Some("main") => Authorization::Ignore,
            _ => Authorization::Allow,
        }))?;
        db.update_hook(Some(
            move |action: rusqlite::hooks::Action, db: &str, table: &str, id: i64| {
                if db != "main" {
                    return;
                }
                if table == "scan_queue" {
                    inserted.store(
                        matches!(action, rusqlite::hooks::Action::SQLITE_INSERT),
                        std::sync::atomic::Ordering::Relaxed,
                    );
                }
                if !table.starts_with("sqlite_") {
                    sink.lock().unwrap().insert((table.to_owned(), id));
                }
            },
        ))?;
        Ok(Self {
            db,
            #[cfg(feature = "test-support")]
            pause,
            dirty,
            head: String::new(),
            invalidations,
        })
    }
    fn clear(&self) {
        self.dirty.lock().unwrap().clear();
        self.invalidations.lock().unwrap().clear()
    }
    pub fn abort(&mut self) {
        if !self.db.is_autocommit() {
            let _ = self.db.execute_batch("ROLLBACK");
        }
        self.clear();
    }
    // The visibility mirror is maintained by AFTER triggers, so a column
    // CHECK would reject legacy writes before normalization. Replay and
    // import bypass triggers and must validate the final pair explicitly.
    pub(crate) fn verify_visibility(&self) -> Result<()> {
        if self.db.prepare("SELECT 1 FROM repositories WHERE visibility IS NULL OR is_public IS NOT (visibility='public') LIMIT 1")?.exists([])? {
            return Err(Error::invalid("repository visibility"));
        }
        Ok(())
    }

    fn apply(&mut self, mut items: Vec<Revision>) -> Result<()> {
        self.db
            .set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
        let applied = (|| -> Result<()> {
            self.db.execute_batch("PRAGMA foreign_keys=OFF;BEGIN;")?;
            while let Some(commit) = items.pop() {
                for c in &commit.changes {
                    if !c
                        .table
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        || c.table.starts_with("sqlite_")
                    {
                        return Err(Error::invalid("table"));
                    }
                    self.db.execute(
                        &format!("DELETE FROM \"{}\" WHERE rowid=?1", c.table),
                        [c.id],
                    )?;
                }
                for c in commit.changes {
                    if let Some(fields) = c.fields {
                        let mut params = vec![Cell::Integer(c.id)];
                        for field in fields {
                            params.push(decode(field)?)
                        }
                        let mut columns = self
                            .db
                            .prepare(&format!("SELECT * FROM \"{}\" LIMIT 0", c.table))?
                            .column_names()
                            .map(|n| format!("\"{n}\""))
                            .collect::<Vec<_>>();
                        if columns.len() + 1 != params.len() {
                            return Err(Error::invalid("incompatible revision schema"));
                        }
                        columns.insert(0, "rowid".to_string());
                        let sql = format!(
                            "INSERT INTO \"{}\" ({}) VALUES ({})",
                            c.table,
                            columns.join(","),
                            vec!["?"; params.len()].join(",")
                        );
                        self.db.execute(&sql, params_from_iter(params))?;
                    }
                }
            }
            self.verify_visibility()?;
            if self.db.prepare("PRAGMA foreign_key_check")?.exists([])? {
                return Err(Error::invalid("reference in revision"));
            }
            self.db.execute_batch("COMMIT")?;
            Ok(())
        })();
        self.abort();
        self.db.execute_batch("PRAGMA foreign_keys=ON;")?;
        self.db
            .set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, true)?;
        applied
    }
    pub async fn refresh(&mut self, remote: &Remote) -> Result<Vec<(String, String)>> {
        self.abort();
        self.load_head(remote, remote.head().await?).await
    }
    async fn load_head(&mut self, remote: &Remote, head: String) -> Result<Vec<(String, String)>> {
        if self.head == head {
            return Ok(vec![]);
        }
        let mut changes = vec![];
        let mut next = head.clone();
        while next != self.head {
            if next.is_empty() {
                return Err(Error::invalid("missing parent in IndentiaDB history"));
            }
            let data = remote.load(&next).await?;
            let revision: Revision =
                serde_json::from_str(&data).map_err(|_| Error::invalid("revision payload"))?;
            next = revision.parent.clone();
            changes.push(revision);
        }
        let events = changes
            .iter_mut()
            .rev()
            .flat_map(|revision| std::mem::take(&mut revision.events))
            .collect();
        self.apply(changes)?;
        self.head = head;
        Ok(events)
    }
    fn delta(&self) -> Result<Option<String>> {
        #[cfg(feature = "test-support")]
        if self
            .db
            .prepare_cached(
                "SELECT 1 FROM sqlite_schema WHERE name='fixture_veto' AND type='table'",
            )?
            .exists([])?
            && self
                .db
                .prepare_cached("SELECT 1 FROM fixture_veto LIMIT 1")?
                .exists([])?
        {
            return Err(Error::fault("23514", "injected deferred commit failure"));
        }
        let keys = self.dirty.lock().unwrap().clone();
        let events = self.invalidations.lock().unwrap().clone();
        if keys.is_empty() && events.is_empty() {
            return Ok(None);
        }
        if self
            .db
            .query_row("PRAGMA defer_foreign_keys", [], |row| row.get::<_, bool>(0))?
            && self.db.prepare("PRAGMA foreign_key_check")?.exists([])?
        {
            return Err(Error::fault("23503", "invalid reference"));
        }
        let mut changes = Vec::with_capacity(keys.len());
        for (table, id) in keys {
            if table == "repositories" && self.db.prepare_cached(
                "SELECT 1 FROM repositories WHERE rowid=?1 AND (visibility IS NULL OR is_public IS NOT (visibility='public'))"
            )?.exists([id])? {
                return Err(Error::invalid("repository visibility"));
            }
            let fields = self
                .db
                .query_row(
                    &format!("SELECT * FROM \"{table}\" WHERE rowid=?1"),
                    [id],
                    |row| {
                        (0..row.as_ref().column_count())
                            .map(|i| row.get::<_, Cell>(i).map(encode))
                            .collect::<rusqlite::Result<Vec<_>>>()
                    },
                )
                .optional()?;
            changes.push(Change { table, id, fields });
        }
        Ok(Some(
            serde_json::to_string(&Revision {
                parent: self.head.clone(),
                nonce: Uuid::new_v4(),
                changes,
                events,
            })
            .map_err(|_| Error::invalid("row payload"))?,
        ))
    }
    pub async fn commit(&mut self, remote: &Remote) -> Result<Vec<(String, String)>> {
        let next = if let Some(delta) = self.delta()? {
            Some(remote.commit(&self.head, &delta).await?)
        } else {
            None
        };
        self.db.execute_batch("COMMIT")?;
        if let Some(next) = next {
            self.head = next;
        }
        self.dirty.lock().unwrap().clear();
        let events = std::mem::take(&mut *self.invalidations.lock().unwrap());
        Ok(events)
    }
    pub async fn statement(&mut self, sql: &str, params: Vec<Cell>) -> Result<Response> {
        let result = self.run(sql, params);
        #[cfg(feature = "test-support")]
        {
            // Hold the transaction open without blocking the Tokio runtime.
            let ms = self.pause.swap(0, std::sync::atomic::Ordering::SeqCst);
            if ms != 0 {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            }
        }
        result
    }

    pub fn run(&mut self, sql: &str, params: Vec<Cell>) -> Result<Response> {
        let query = plan::lower(sql);
        let result = self.execute(&query, params, false);
        if let Err(e) = &result {
            if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("HY000") {
                tracing::warn!(statement=%&crate::graph::hash(sql)[..12],error=%e,"unsupported registry query");
                #[cfg(debug_assertions)]
                if std::env::var_os("ARSENAL_TEST_QUERY_TRACE").is_some() {
                    eprintln!("PLAN {query} => {e}");
                }
            }
        }
        result
    }
    fn step<T>(
        &self,
        step: plan::Step,
        params: Option<&[Cell]>,
        finish: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let stmt = self.db.prepare(&step.first)?;
        let count = stmt.parameter_count();
        let columns = stmt
            .column_names()
            .map(|name| format!("\"{}\"", name.replace('"', "\"\"")))
            .collect::<Vec<_>>();
        drop(stmt);
        let temp = format!("temp.\"{}\"", step.name);
        let output = if let Some(all) = params {
            let values = all
                .get(..count)
                .ok_or_else(|| Error::invalid("CTE parameters"))?;
            Some(self.execute(&step.first, values.to_vec(), false)?)
        } else {
            None
        };
        if columns.is_empty() {
            return finish(&step.rest);
        }
        self.db
            .execute_batch(&format!("CREATE TEMP TABLE {temp} ({})", columns.join(",")))?;
        let result = (|| -> Result<T> {
            if let Some(res) = output {
                let mut insert = self.db.prepare(&format!(
                    "INSERT INTO {temp} VALUES ({})",
                    vec!["?"; columns.len()].join(",")
                ))?;
                for row in res.rows {
                    insert.execute(params_from_iter(row.data))?;
                }
            }
            finish(&step.rest)
        })();
        self.db.execute_batch(&format!("DROP TABLE {temp}"))?;
        result
    }
    #[cfg(test)]
    pub fn validate(&self, sql: &str) -> Result<()> {
        if let Some(step) = plan::modifying_cte(sql) {
            return self.step(step, None, |q| self.validate(q));
        }
        self.db.prepare(sql)?;
        Ok(())
    }

    fn execute(&self, sql: &str, mut params: Vec<Cell>, cte_tail: bool) -> Result<Response> {
        if let Some(step) = plan::modifying_cte(sql) {
            // A journal write can be followed by a second write returning
            // rows. Lower each step before asking SQLite to prepare the tail.
            return self.step(step, Some(&params), |q| {
                self.execute(q, params.clone(), true)
            });
        }
        let mut stmt = self.db.prepare_cached(sql)?;
        if cte_tail {
            // Some numbered parameters were consumed only by earlier steps.
            params.truncate(stmt.parameter_count());
        }
        let n = stmt.column_count();
        let names = Arc::new(
            stmt.column_names()
                .map(|k| {
                    k.split(':')
                        .next()
                        .unwrap()
                        .trim_end_matches(['!', '?'])
                        .to_string()
                })
                .collect::<Vec<_>>(),
        );
        let readonly = stmt.readonly();
        let mut cursor = stmt.query(params_from_iter(params))?;
        let mut rows = vec![];
        while let Some(r) = cursor.next()? {
            let data = (0..n)
                .map(|i| r.get(i))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.push(Record {
                names: names.clone(),
                data,
            })
        }
        Ok(Response {
            rows,
            changes: if readonly { 0 } else { self.db.changes() },
        })
    }
}

// An offline export has one typed object per row, a count for *every*
// source table (including empty ones), and an explicit end marker. Reject a
// truncated stream before publishing any part of it.
pub(crate) async fn restore<R: std::io::BufRead>(remote: &Remote, reader: R) -> Result<usize> {
    use crate::archive;
    use std::collections::BTreeMap;
    if !remote.head().await?.is_empty() {
        return Err(Error::invalid("destination tenant is not empty"));
    }
    let view = View::new()?;
    view.db
        .set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
    view.db.execute_batch("PRAGMA foreign_keys=OFF;BEGIN")?;
    for table in archive::tables() {
        view.db.execute(
            &format!("DELETE FROM \"{table}\" WHERE rowid IS NOT NULL"),
            [],
        )?;
    }
    let mut counts: BTreeMap<&str, usize> = archive::tables()
        .filter(|t| *t != "migration_sync_history")
        .map(|t| (t, 0))
        .collect();
    let mut total = 0usize;
    let mut complete = false;
    let mut readback = BTreeMap::new();
    for (line_no, line) in reader.lines().enumerate() {
        let line = line?;
        let problem = || Error::invalid(&format!("snapshot data on line {}", line_no + 1));
        let record: Value = serde_json::from_str(&line).map_err(|_| problem())?;
        if line_no == 0 {
            if record != json!({"arsenal":1}) {
                return Err(problem());
            }
            continue;
        }
        if complete {
            return Err(problem());
        }
        if record == json!({"end":true}) {
            if !counts.is_empty() {
                return Err(Error::invalid("missing table counts"));
            }
            complete = true;
            continue;
        }
        let table = record["table"].as_str().ok_or_else(problem)?;
        let count = counts.get_mut(table).ok_or_else(problem)?;
        if let Some(expected) = record["count"].as_u64() {
            if expected != *count as u64 || record.get("row").is_some() {
                return Err(problem());
            }
            counts.remove(table);
            continue;
        }
        let mut row = record["row"].clone();
        let fields = &archive::SCHEMA[table];
        let data = row.as_object_mut().ok_or_else(problem)?;
        if data.keys().any(|k| !fields.contains_key(k)) {
            return Err(problem());
        }
        for (name, ty) in fields {
            if name == "migration_metadata"
                && matches!(table, "users" | "groups")
                && !data.contains_key(name)
            {
                continue;
            }
            let value = data.get_mut(name).ok_or_else(problem)?;
            if value.is_null() {
                continue;
            }
            if ty == "timestamptz" {
                let time = value
                    .as_str()
                    .ok_or_else(problem)?
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .map_err(|_| problem())?;
                *value = Value::String(time.to_rfc3339_opts(chrono::SecondsFormat::Micros, true));
            }
            if !archive::accepts(ty, value) {
                return Err(problem());
            }
        }
        let sql = archive::insert(table, &row, false)?;
        view.db
            .prepare_cached(&sql)?
            .execute([row.to_string()])
            .map_err(|_| problem())?;
        // Check the source against the typed view before staging anything.
        // The later fingerprint compares that view to the remote replay.
        if !readback.contains_key(table) {
            let projection = archive::project(table)?;
            readback.insert(
                table.to_owned(),
                format!("SELECT {projection} FROM \"{table}\" t WHERE t.rowid=last_insert_rowid()"),
            );
        }
        let text: String = view
            .db
            .prepare_cached(&readback[table])?
            .query_row([], |r| r.get(0))
            .map_err(|_| problem())?;
        let projected: Value = serde_json::from_str(&text).map_err(|_| problem())?;
        if row
            .as_object()
            .unwrap()
            .iter()
            .any(|(key, value)| projected.get(key) != Some(value))
        {
            return Err(problem());
        }
        *count += 1;
        total += 1;
    }
    if !complete || total == 0 {
        return Err(Error::invalid("truncated or empty snapshot"));
    }
    view.verify_visibility()?;
    if view.db.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(Error::invalid("dangling snapshot reference"));
    }
    // Persist the seed deletions as a separate first revision. A source may
    // assign its built-in roles different IDs, or insert them in a different order.
    let expected = fingerprint(&view.db)?;
    let mut chunks = vec![];
    let mut chunk = vec![];
    let mut bytes = 0;
    for table in archive::tables() {
        let mut stmt = view
            .db
            .prepare(&format!("SELECT rowid,* FROM \"{table}\" ORDER BY rowid"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let fields = (1..row.as_ref().column_count())
                .map(|i| row.get::<_, Cell>(i).map(encode))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let change = Change {
                table: table.to_string(),
                id,
                fields: Some(fields),
            };
            let size = serde_json::to_vec(&change)
                .map_err(|_| Error::invalid("snapshot row"))?
                .len();
            if size > 16 * 1024 * 1024 {
                return Err(Error::invalid("snapshot row exceeds 16 MiB"));
            }
            if bytes + size > 512 * 1024 && !chunk.is_empty() {
                chunks.push(std::mem::take(&mut chunk));
                bytes = 0
            }
            bytes += size;
            chunk.push(change)
        }
    }
    if !chunk.is_empty() {
        chunks.push(chunk)
    }
    view.db.execute_batch("ROLLBACK")?;
    let mut initial = vec![];
    for table in archive::tables() {
        let mut stmt = view.db.prepare(&format!("SELECT rowid FROM \"{table}\""))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            initial.push(Change {
                table: table.into(),
                id: row.get(0)?,
                fields: None,
            });
        }
    }
    chunks.insert(0, initial);
    let mut parent = String::new();
    for changes in chunks {
        let rev = Revision {
            changes,
            parent,
            nonce: Uuid::new_v4(),
            events: vec![],
        };
        let data = serde_json::to_string(&rev).map_err(|_| Error::invalid("snapshot chunk"))?;
        parent = remote.stage(&data).await?;
    }
    // Verify every value from staged revisions before any reader can see the import.
    let mut reopened = View::new()?;
    reopened.load_head(remote, parent.clone()).await?;
    if fingerprint(&reopened.db)? != expected {
        return Err(Error::invalid(
            "restored registry differs from source projection",
        ));
    }
    remote.publish_import(&parent).await?;
    Ok(total)
}

fn fingerprint(db: &Connection) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for table in crate::archive::tables() {
        let mut stmt = db.prepare(&format!("SELECT rowid,* FROM \"{table}\" ORDER BY rowid"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let data = (0..row.as_ref().column_count())
                .map(|i| row.get::<_, Cell>(i).map(encode))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let encoded = serde_json::to_vec(&(table, data))
                .map_err(|_| Error::invalid("registry fingerprint"))?;
            digest.update((encoded.len() as u64).to_le_bytes());
            digest.update(encoded);
        }
    }
    Ok(digest.finalize().into())
}
