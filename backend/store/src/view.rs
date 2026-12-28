//! Rebuildable in-process query evaluator. No file, network endpoint, or
//! fallback persistence. Only IndentiaDB can acknowledge a write.
use crate::engine::{
    Engine, Snapshot,
    overview::{Overview, Section},
};
use crate::{Cell, Error, Response, Result, graph::Remote, plan};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use std::sync::{Arc, Mutex};
use uuid::Uuid;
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
// Revisions contain complete rows. Walking backwards only needs the first
// value (including a deletion) for each row, even across a long history.
fn replay_latest(state: &mut Snapshot, changes: Vec<Change>) -> Result<()> {
    for c in changes.into_iter().rev() {
        let fields = c
            .fields
            .map(|v| {
                v.into_iter()
                    .map(decode)
                    .collect::<Result<Vec<_>>>()
                    .map(Arc::new)
            })
            .transpose()?;
        let key = (c.table, c.id);
        if !state.dirty.contains(&key) {
            state.put(&key.0, c.id, fields)?;
        }
    }
    Ok(())
}

pub(crate) struct View {
    pub db: Engine,
    pub(crate) indexes: std::collections::HashMap<Section, Overview>,
    pub(crate) building: Arc<tokio::sync::Mutex<()>>,
    head: String,
    pub invalidations: Arc<Mutex<Vec<(String, String)>>>,
}
impl View {
    pub fn new() -> Result<Self> {
        let invalidations = Arc::default();
        let db = Engine::new(Arc::clone(&invalidations))?;
        Ok(Self {
            db,
            indexes: Default::default(),
            building: Arc::default(),
            head: String::new(),
            invalidations,
        })
    }
    #[cfg(test)]
    pub(crate) fn overview(
        &mut self,
        kind: Section,
    ) -> Result<(&Overview, &crate::engine::Snapshot)> {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.indexes.entry(kind) {
            slot.insert(Overview::rebuild(&self.db.state, kind)?);
        }
        Ok((&self.indexes[&kind], &self.db.state))
    }

    /// Apply only the final delta after successful publication or validated
    /// replay. Intermediate savepoints and aborted writes never reach the index.
    pub(crate) fn finish_revision(&mut self) -> Result<()> {
        let before = self
            .db
            .stack
            .last()
            .ok_or(Error::InvalidSavePointStatement)?;
        if !self.db.state.dirty.is_empty() {
            self.indexes.retain(|kind, index| {
                if let Err(error) = index.update(*kind, before, &self.db.state) {
                    // A derived index must never turn a committed write into an error.
                    tracing::warn!(%error, ?kind, "discarding registry overview index");
                    return false;
                }
                true
            });
        }
        self.db.release()?;
        self.db.state.dirty.clear();
        Ok(())
    }

    pub fn abort(&mut self) {
        self.db.abort()
    }
    /// The IndentiaDB revision the projection is at.
    pub fn head(&self) -> &str {
        &self.head
    }
    #[cfg(test)]
    fn apply(&mut self, items: Vec<Revision>) -> Result<()> {
        let mut state = self.db.state.clone();
        state.dirty.clear();
        for revision in items {
            replay_latest(&mut state, revision.changes)?;
        }
        self.install(state)
    }

    fn install(&mut self, state: Snapshot) -> Result<()> {
        self.db.begin();
        self.db.state = state;
        if let Err(e) = self.db.verify(true) {
            self.db.rollback();
            return Err(e);
        }
        self.finish_revision()
    }
    pub async fn refresh(&mut self, remote: &Remote) -> Result<Vec<(String, String)>> {
        self.abort();
        self.load_head(remote, remote.head().await?).await
    }
    async fn load_head(&mut self, remote: &Remote, head: String) -> Result<Vec<(String, String)>> {
        if self.head == head {
            return Ok(vec![]);
        }
        // Keep replay private until the entire chain has passed verification.
        let mut state = self.db.state.clone();
        state.dirty.clear();
        let mut events = Vec::new();
        let mut next = head.clone();
        while next != self.head {
            if next.is_empty() {
                return Err(Error::invalid("missing parent in IndentiaDB history"));
            }
            let data = remote.load(&next).await?;
            let revision: Revision =
                serde_json::from_str(&data).map_err(|_| Error::invalid("revision payload"))?;
            next = revision.parent;
            replay_latest(&mut state, revision.changes)?;
            events.extend(revision.events.into_iter().rev());
        }
        events.reverse();
        self.install(state)?;
        self.head = head;
        Ok(events)
    }
    fn delta(&mut self) -> Result<Option<String>> {
        #[cfg(feature = "test-support")]
        if self.db.state.veto {
            return Err(Error::fault("23514", "injected deferred commit failure"));
        }
        let events = self.invalidations.lock().unwrap().clone();
        if self.db.state.dirty.is_empty() && events.is_empty() {
            return Ok(None);
        }
        self.db.state.check_registry_mode()?;
        self.db.verify(false)?;
        let mut changes = Vec::new();
        for (table, id) in &self.db.state.dirty {
            let fields = self
                .db
                .state
                .rows(table)?
                .get(id)
                .map(|row| row.iter().cloned().map(encode).collect());
            changes.push(Change {
                table: table.clone(),
                id: *id,
                fields,
            });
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
        self.finish_revision()?;
        self.db.readonly = false;
        self.db.state.deferred = false;
        if let Some(next) = next {
            self.head = next;
        }
        let events = std::mem::take(&mut *self.invalidations.lock().unwrap());
        Ok(events)
    }
    pub async fn statement(&mut self, sql: &str, params: Vec<Cell>) -> Result<Response> {
        let result = self.run(sql, params);
        #[cfg(feature = "test-support")]
        {
            // Hold the transaction open without blocking the Tokio runtime.
            let ms = std::mem::take(&mut self.db.pause);
            if ms != 0 {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            }
        }
        result
    }

    pub fn run(&mut self, sql: &str, params: Vec<Cell>) -> Result<Response> {
        let query = plan::lower(sql);
        let result = self.db.run(&query, params);
        if let Err(e) = &result
            && e.as_database_error().and_then(|d| d.code()).as_deref() == Some("HY000")
        {
            tracing::warn!(statement=%&crate::graph::hash(sql)[..12],error=%e,"unsupported registry query");
            #[cfg(debug_assertions)]
            if std::env::var_os("ARSENAL_TEST_QUERY_TRACE").is_some() {
                eprintln!("PLAN {query} => {e}");
            }
        }
        result
    }
    #[cfg(test)]
    pub fn validate(&self, sql: &str) -> Result<()> {
        Engine::validate(sql)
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
    let mut view = View::new()?;
    view.db.replay = true;
    view.db.state.high_water.clear();
    view.db.begin();
    for table in view.db.state.tables.values_mut() {
        *table = Arc::default();
    }
    let mut counts: BTreeMap<&str, usize> = archive::tables()
        .filter(|t| *t != "migration_sync_history")
        .map(|t| (t, 0))
        .collect();
    let mut total = 0usize;
    let mut complete = false;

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
        let projected = view
            .db
            .import_row(table, &row)
            .map_err(|e| Error::Protocol(format!("{}: {e}", problem())))?;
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
    view.db.verify(true)?;
    // Persist the seed deletions as a separate first revision. A source may
    // assign its built-in roles different IDs, or insert them in a different order.
    let expected = fingerprint(&view.db)?;
    let mut chunks = vec![];
    let mut chunk = vec![];
    let mut bytes = 0;
    for table in archive::tables() {
        for (&id, row) in view.db.state.rows(table)?.iter() {
            let fields = row.iter().cloned().map(encode).collect();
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
    view.db.rollback();
    let mut initial = vec![];
    for table in archive::tables() {
        for &id in view.db.state.rows(table)?.keys() {
            initial.push(Change {
                table: table.into(),
                id,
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

fn fingerprint(db: &Engine) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for table in crate::archive::tables() {
        for (&id, row) in db.state.rows(table)?.iter() {
            let data = std::iter::once(Cell::Integer(id))
                .chain(row.iter().cloned())
                .map(encode)
                .collect::<Vec<_>>();
            let encoded = serde_json::to_vec(&(table, data))
                .map_err(|_| Error::invalid("registry fingerprint"))?;
            digest.update((encoded.len() as u64).to_le_bytes());
            digest.update(encoded);
        }
    }
    Ok(digest.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Encode, Row};

    fn revision(changes: Value) -> Revision {
        serde_json::from_value(json!({"parent":"","nonce":Uuid::nil(),"changes":changes})).unwrap()
    }

    #[test]
    fn overview_follows_batched_replay_and_rejects_invalid_revisions() {
        let mut writer = View::new().unwrap();
        let mut reader = View::new().unwrap();
        let publish = |v: &mut View| -> Revision {
            let change = v.delta().unwrap().unwrap();
            v.finish_revision().unwrap();
            serde_json::from_str(&change).unwrap()
        };
        writer.db.begin();
        let repo: Uuid = writer
            .run(
                "INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility)
             VALUES ('pkg','pkg','local','generic','/data','private') RETURNING id",
                vec![],
            )
            .unwrap()
            .rows[0]
            .get(0);
        writer.run(
            "INSERT INTO artifacts (repository_id,path,name,size_bytes,checksum_sha256,storage_key,content_type)
             VALUES($1,'dir/file','file',100,$2,'key','application/octet-stream')",
            vec![repo.encode(), "a".repeat(64).encode()],
        ).unwrap();
        let first = publish(&mut writer);
        writer.db.begin();
        writer
            .run(
                "UPDATE artifacts SET size_bytes=200, checksum_sha256=$1",
                vec!["b".repeat(64).encode()],
            )
            .unwrap();
        let second = publish(&mut writer);
        // IndentiaDB returns the latest revision first.
        reader.apply(vec![second, first]).unwrap();
        let totals = &reader.overview(Section::Storage).unwrap().0.totals;
        assert_eq!(totals.repositories[&repo], (1, 1, 200));
        assert_eq!((totals.binaries_count, totals.binaries_bytes), (1, 200));

        writer.db.begin();
        writer.run("DELETE FROM artifacts", vec![]).unwrap();
        let mut invalid = publish(&mut writer);
        let deletion = invalid.changes[0].id;
        invalid.changes.push(Change {
            table: "unknown".into(),
            id: 1,
            fields: None,
        });
        assert!(reader.apply(vec![invalid]).is_err());
        assert_eq!(
            reader
                .overview(Section::Storage)
                .unwrap()
                .0
                .totals
                .artifacts_count,
            1
        );
        reader
            .apply(vec![revision(
                json!([{"table":"artifacts","id":deletion,"fields":null}]),
            )])
            .unwrap();
        assert_eq!(
            reader
                .overview(Section::Storage)
                .unwrap()
                .0
                .totals
                .artifacts_count,
            0
        );
    }

    /// `n` permission targets and one principal per target, as revision changes.
    fn targets_and_principals(n: i64) -> Vec<Value> {
        let ts = "2026-03-01T10:00:00.000000Z";
        let targets = (0..n).map(|i| {
            json!({"table":"compat_permission_targets","id":i + 1,
                   "fields":[format!("target-{i}"),"{}",ts,ts]})
        });
        let principals = (0..n).map(|i| {
            json!({"table":"compat_permission_principals","id":i + 1,
                   "fields":[format!("target-{i}"),"user",format!("u{i}"),format!("p{i}")]})
        });
        targets.chain(principals).collect()
    }

    fn principal(target: &str, name: &str) -> Arc<Vec<Cell>> {
        Arc::new(vec![
            Cell::Text(target.into()),
            Cell::Text("user".into()),
            Cell::Text(name.into()),
            Cell::Text("p".into()),
        ])
    }

    fn is_fk_failure(e: &Error) -> bool {
        e.to_string().contains(
            "on table \"compat_permission_principals\" violates foreign key constraint \
             (no such row in \"compat_permission_targets\")",
        )
    }

    #[test]
    fn full_verify_checks_every_reference_against_the_parent_index() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(64)))])
            .unwrap();
        let orphan = json!({"table":"compat_permission_principals","id":999,
                            "fields":["missing","user","x","p"]});
        let err = v.apply(vec![revision(json!([orphan]))]).unwrap_err();
        assert!(is_fk_failure(&err), "{err}");
        // The refused revision left nothing behind.
        assert_eq!(
            v.db.state
                .rows("compat_permission_principals")
                .unwrap()
                .len(),
            64
        );
        // Removing a referenced parent is refused the same way.
        let gone = json!({"table":"compat_permission_targets","id":7,"fields":null});
        let err = v.apply(vec![revision(json!([gone]))]).unwrap_err();
        assert!(is_fk_failure(&err), "{err}");
    }

    #[test]
    fn commit_verify_checks_written_rows_by_scan_or_by_index() {
        use crate::engine::DIRECT_REFERENCE_CHECKS;
        for written in [1, DIRECT_REFERENCE_CHECKS + 8] {
            let mut v = View::new().unwrap();
            v.apply(vec![revision(Value::Array(targets_and_principals(64)))])
                .unwrap();
            for i in 0..written {
                let row = principal(&format!("target-{}", i % 64), &format!("w{i}"));
                v.db.state
                    .put("compat_permission_principals", 1000 + i as i64, Some(row))
                    .unwrap();
            }
            v.db.verify(false).unwrap();
            let orphan = principal("missing", "orphan");
            v.db.state
                .put("compat_permission_principals", 5000, Some(orphan))
                .unwrap();
            let err = v.db.verify(false).unwrap_err();
            assert!(is_fk_failure(&err), "{written} rows: {err}");
        }
    }

    #[test]
    fn correlated_equality_reads_match_a_full_scan() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(64)))])
            .unwrap();
        // (target, kind) is a prefix of the principals' key, so no unique key
        // is fully bound and the equality index serves the subquery.
        let count =
            |v: &mut View, sql: &str| v.run(sql, vec![]).unwrap().rows[0].get::<i64, _>("n");
        let without = |kind: &str| {
            format!(
                "SELECT COUNT(*) AS n FROM compat_permission_targets t WHERE NOT EXISTS \
                 (SELECT 1 FROM compat_permission_principals p \
                 WHERE p.target = t.name AND p.kind = '{kind}')"
            )
        };
        assert_eq!(count(&mut v, &without("user")), 0);
        assert_eq!(count(&mut v, &without("group")), 64);
        let joined = "SELECT COUNT(*) AS n FROM compat_permission_principals p \
             JOIN compat_permission_targets t ON t.name = p.target";
        assert_eq!(count(&mut v, joined), 64);
        // A bound value that matches nothing, and one that matches several rows.
        let none =
            "SELECT COUNT(*) AS n FROM compat_permission_principals p WHERE p.kind = 'group'";
        assert_eq!(count(&mut v, none), 0);
        let all = "SELECT COUNT(*) AS n FROM compat_permission_principals p WHERE p.kind = 'user'";
        assert_eq!(count(&mut v, all), 64);
    }

    #[test]
    fn prefixed_equality_reads_match_a_full_scan() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(64)))])
            .unwrap();
        // Each filter is run as written (index-served) and wrapped in a
        // function the index cannot see through (full scan); both must agree.
        let count = |v: &mut View, filter: &str| {
            let n = |v: &mut View, f: &str| {
                let sql = format!(
                    "SELECT COUNT(*) AS n FROM compat_permission_targets t WHERE EXISTS \
                     (SELECT 1 FROM compat_permission_principals p WHERE {f})"
                );
                v.run(&sql, vec![]).unwrap().rows[0].get::<i64, _>("n")
            };
            let indexed = n(v, filter);
            let scanned = n(v, &format!("coalesce({filter}, false)"));
            assert_eq!(indexed, scanned, "{filter}");
            indexed
        };
        // The column side on either hand of `=`; bound side a plain column or
        // a concatenation itself.
        assert_eq!(count(&mut v, "'x' || p.target = 'x' || t.name"), 64);
        assert_eq!(count(&mut v, "'x' || t.name = ('x' || p.target)"), 64);
        assert_eq!(count(&mut v, "'tar' || p.target = 'tar' || t.name"), 64);
        // The bound value does not start with the prefix: nothing matches.
        assert_eq!(count(&mut v, "'x' || p.target = t.name"), 0);
        // It starts with the prefix but the rest matches no row.
        assert_eq!(count(&mut v, "'target-' || p.name = t.name"), 0);
        // A fully bound primary key reached through a prefix, and one whose
        // prefix rules it out.
        let pkey = |prefix: &str| {
            format!(
                "'{prefix}' || p.target = 'ttarget-3' AND p.kind = 'user' AND p.name = 'u3' \
                 AND t.name = 'target-3'"
            )
        };
        assert_eq!(count(&mut v, &pkey("t")), 1);
        assert_eq!(count(&mut v, &pkey("q")), 0);
    }

    #[test]
    fn where_terms_narrow_the_first_relation_of_a_join() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(64)))])
            .unwrap();
        // Each query as written, and with its WHERE clause wrapped in a
        // function the pushdown cannot see through; both must agree.
        let count = |v: &mut View, from: &str, filter: &str| {
            let n = |v: &mut View, f: &str| {
                let sql = format!("SELECT COUNT(*) AS n FROM {from} WHERE {f}");
                v.run(&sql, vec![]).unwrap().rows[0].get::<i64, _>("n")
            };
            let indexed = n(v, filter);
            let scanned = n(v, &format!("coalesce({filter}, false)"));
            assert_eq!(indexed, scanned, "{from} WHERE {filter}");
            indexed
        };
        let inner = "compat_permission_principals p \
                     JOIN compat_permission_targets t ON t.name = p.target";
        assert_eq!(count(&mut v, inner, "p.name = 'u5'"), 1);
        assert_eq!(
            count(&mut v, inner, "p.name = 'u5' AND t.name = 'target-5'"),
            1
        );
        assert_eq!(
            count(&mut v, inner, "p.name = 'u5' AND t.name = 'target-6'"),
            0
        );
        // A term naming the joined relation is not pushed down.
        assert_eq!(
            count(&mut v, inner, "p.target = t.name AND p.kind = 'user'"),
            64
        );
        let left = "compat_permission_targets t LEFT JOIN compat_permission_principals p \
                    ON p.target = t.name AND p.kind = 'group'";
        assert_eq!(count(&mut v, left, "t.name = 'target-7'"), 1);
        assert_eq!(
            count(&mut v, left, "t.name = 'target-7' AND p.name IS NULL"),
            1
        );
        // The inner FROM clause reuses the outer alias `t`: its `t.name` is
        // the inner relation's, never the outer row's.
        let shadowed = "compat_permission_targets t";
        assert_eq!(
            count(
                &mut v,
                shadowed,
                "EXISTS (SELECT 1 FROM compat_permission_principals p \
                 JOIN compat_permission_targets t ON t.name = p.target \
                 WHERE p.target = t.name AND p.name = 'u1')"
            ),
            64
        );
    }

    #[test]
    fn bare_column_names_match_a_full_scan_in_reads_and_writes() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(16)))])
            .unwrap();
        // Each query as written, and with its WHERE clause wrapped in a
        // function the index cannot see through; both must agree.
        let count = |v: &mut View, from: &str, filter: &str| {
            let n = |v: &mut View, f: &str| {
                let sql = format!("SELECT COUNT(*) AS n FROM {from} WHERE {f}");
                v.run(&sql, vec![]).unwrap().rows[0].get::<i64, _>("n")
            };
            let indexed = n(v, filter);
            let scanned = n(v, &format!("coalesce({filter}, false)"));
            assert_eq!(indexed, scanned, "{from} WHERE {filter}");
            indexed
        };
        let targets = "compat_permission_targets";
        let principals = "compat_permission_principals";
        assert_eq!(count(&mut v, targets, "name = 'target-3'"), 1);
        assert_eq!(count(&mut v, targets, "name = 'nope'"), 0);
        assert_eq!(
            count(&mut v, principals, "name = 'u3' AND kind = 'user'"),
            1
        );
        assert_eq!(count(&mut v, principals, "'x' || name = 'xu3'"), 1);
        // Inside a subquery a bare name is the inner table's column when it
        // has one, and the outer row's otherwise.
        assert_eq!(
            count(
                &mut v,
                "compat_permission_targets t",
                "EXISTS (SELECT 1 FROM compat_permission_principals \
                 WHERE target = t.name AND name = 'u3')"
            ),
            1
        );
        assert_eq!(
            count(
                &mut v,
                "compat_permission_principals p",
                "EXISTS (SELECT 1 FROM compat_permission_targets WHERE name = target)"
            ),
            16
        );
        assert_eq!(
            count(
                &mut v,
                "compat_permission_principals p",
                "EXISTS (SELECT 1 FROM compat_permission_targets WHERE name = p.target \
                 AND name = 'target-9')"
            ),
            1
        );
        // In a join a bare name is the last relation's that has it, so the
        // pushdown into the first relation must not take it.
        let joined = "compat_permission_principals p \
                      JOIN compat_permission_targets t ON name = p.target";
        assert_eq!(count(&mut v, joined, "kind = 'user' AND p.name = 'u4'"), 1);
        assert_eq!(count(&mut v, joined, "name = 'target-4'"), 1);
        assert_eq!(count(&mut v, joined, "name = 'u4'"), 0);

        let changes = |v: &mut View, sql: &str| v.run(sql, vec![]).unwrap().changes;
        assert_eq!(
            changes(
                &mut v,
                "UPDATE compat_permission_principals SET principal_id = 'z' WHERE name = 'u3'"
            ),
            1
        );
        assert_eq!(count(&mut v, principals, "principal_id = 'z'"), 1);
        let returned = v
            .run(
                "UPDATE compat_permission_principals SET principal_id = 'k' \
                 WHERE kind = 'user' RETURNING name",
                vec![],
            )
            .unwrap();
        assert_eq!(returned.rows.len(), 16);
        let mut scanned = v
            .run(
                "SELECT name FROM compat_permission_principals ORDER BY rowid",
                vec![],
            )
            .unwrap()
            .rows
            .iter()
            .map(|r| r.get::<String, _>("name"))
            .collect::<Vec<_>>();
        let mut names = returned
            .rows
            .iter()
            .map(|r| r.get::<String, _>("name"))
            .collect::<Vec<_>>();
        assert_eq!(names, scanned, "RETURNING keeps row order");
        names.sort();
        scanned.sort();
        assert_eq!(names, scanned);
        // A key update through a bare name cascades to the children.
        assert_eq!(
            changes(
                &mut v,
                "UPDATE compat_permission_targets SET name = 'moved' WHERE name = 'target-1'"
            ),
            1
        );
        assert_eq!(count(&mut v, principals, "target = 'moved'"), 1);
        assert_eq!(count(&mut v, principals, "target = 'target-1'"), 0);
        assert_eq!(
            changes(
                &mut v,
                "DELETE FROM compat_permission_principals WHERE name = 'u5'"
            ),
            1
        );
        assert_eq!(
            changes(
                &mut v,
                "DELETE FROM compat_permission_principals WHERE target = 'nope'"
            ),
            0
        );
        assert_eq!(count(&mut v, principals, "name = 'u5'"), 0);
        // DELETE ... USING joins another table: the scan serves it.
        assert_eq!(
            changes(
                &mut v,
                "DELETE FROM compat_permission_principals USING compat_permission_targets t \
                 WHERE t.name = target AND t.name = 'target-6'"
            ),
            1
        );
        assert_eq!(count(&mut v, principals, "true"), 14);
    }

    #[test]
    fn written_rows_check_references_against_the_parent_key_index() {
        let ts = "2026-03-01T10:00:00.000000Z";
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(8)))])
            .unwrap();
        let add = |v: &mut View, target: &str, name: &str| {
            v.run(
                "INSERT INTO compat_permission_principals(target, kind, name, principal_id) \
                 VALUES ($1, 'user', $2, 'p')",
                vec![target.encode(), name.encode()],
            )
        };
        add(&mut v, "target-1", "x1").unwrap();
        assert!(is_fk_failure(&add(&mut v, "missing", "x2").err().unwrap()));
        // A parent added and rolled back.
        v.db.begin();
        v.run(
            "INSERT INTO compat_permission_targets(name, document) VALUES ('later', '{}')",
            vec![],
        )
        .unwrap();
        add(&mut v, "later", "x3").unwrap();
        v.db.rollback();
        assert!(is_fk_failure(&add(&mut v, "later", "x3").err().unwrap()));
        // A parent deleted (cascading to its children) or renamed.
        v.run(
            "DELETE FROM compat_permission_targets WHERE name = 'target-2'",
            vec![],
        )
        .unwrap();
        assert!(is_fk_failure(&add(&mut v, "target-2", "x4").err().unwrap()));
        v.run(
            "UPDATE compat_permission_targets SET name = 'renamed' WHERE name = 'target-3'",
            vec![],
        )
        .unwrap();
        assert!(is_fk_failure(&add(&mut v, "target-3", "x5").err().unwrap()));
        add(&mut v, "renamed", "x5").unwrap();
        // A parent written by a replayed revision, outside the engine's writes.
        v.apply(vec![revision(json!([
            {"table":"compat_permission_targets","id":50,"fields":["replayed","{}",ts,ts]}
        ]))])
        .unwrap();
        add(&mut v, "replayed", "x6").unwrap();
        // An UPDATE of the child is checked the same way.
        assert!(is_fk_failure(
            &v.run(
                "UPDATE compat_permission_principals SET target = 'gone' WHERE name = 'x6'",
                vec![],
            )
            .err()
            .unwrap()
        ));
        v.db.verify(true).unwrap();
    }

    #[test]
    fn membership_terms_match_a_full_scan() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(16)))])
            .unwrap();
        let count = |v: &mut View, from: &str, filter: &str| {
            let n = |v: &mut View, f: &str| {
                let sql = format!("SELECT COUNT(*) AS n FROM {from} WHERE {f}");
                v.run(&sql, vec![]).unwrap().rows[0].get::<i64, _>("n")
            };
            let indexed = n(v, filter);
            let scanned = n(v, &format!("coalesce({filter}, false)"));
            assert_eq!(indexed, scanned, "{from} WHERE {filter}");
            indexed
        };
        let principals = "compat_permission_principals";
        assert_eq!(count(&mut v, principals, "name IN ('u1', 'u2', 'nope')"), 2);
        assert_eq!(count(&mut v, principals, "name IN ('u1', NULL)"), 1);
        assert_eq!(
            count(
                &mut v,
                principals,
                r#"name IN (SELECT value FROM json_each('["u3","u4"]')) AND kind = 'user'"#
            ),
            2
        );
        assert_eq!(
            count(
                &mut v,
                "compat_permission_principals p",
                "p.name IN (SELECT value FROM json_each(json_array('u5'))) \
                 AND p.target = 'target-5'"
            ),
            1
        );
        assert_eq!(
            count(
                &mut v,
                principals,
                "name IN (SELECT value FROM json_each('[]'))"
            ),
            0
        );
        assert_eq!(
            count(
                &mut v,
                principals,
                "name IN (SELECT value FROM json_each('[null]'))"
            ),
            0
        );
        // Anything beyond the plain value list is evaluated, not indexed.
        assert_eq!(
            count(
                &mut v,
                principals,
                r#"name IN (SELECT value FROM json_each('["u1","u2"]') LIMIT 1)"#
            ),
            1
        );
        assert_eq!(
            count(
                &mut v,
                principals,
                "name = 'u1' AND target IN ('target-1', 'target-2')"
            ),
            1
        );
        assert_eq!(
            count(
                &mut v,
                principals,
                "name IN ('u1', 'u2') AND target IN ('target-2', 'target-9')"
            ),
            1
        );
        assert_eq!(count(&mut v, principals, "name NOT IN ('u1', 'u2')"), 14);
        // `= ANY($1)` as the backend writes it, lowered to json_each.
        let rows = v
            .run(
                "SELECT name FROM compat_permission_principals WHERE name = ANY($1) \
                 ORDER BY name",
                vec![r#"["u9","u7","u7","x"]"#.encode()],
            )
            .unwrap()
            .rows
            .iter()
            .map(|r| r.get::<String, _>("name"))
            .collect::<Vec<_>>();
        assert_eq!(rows, ["u7", "u9"]);
        let updated = v
            .run(
                "UPDATE compat_permission_principals SET principal_id = 'm' \
                 WHERE name = ANY($1)",
                vec![r#"["u10","u11"]"#.encode()],
            )
            .unwrap()
            .changes;
        assert_eq!(updated, 2);
        assert_eq!(count(&mut v, principals, "principal_id = 'm'"), 2);
    }

    /// `= ANY($n)` decodes its list once per statement and looks text up by
    /// hash: the answer must equal evaluating the same list inline, row by
    /// row, for every kind of member, and a list must not outlive its statement.
    #[test]
    fn a_bound_member_list_answers_like_an_inline_one() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(16)))])
            .unwrap();
        // `coalesce` keeps the term away from the index probe, so every row
        // evaluates it.
        let n = |v: &mut View, filter: &str, args: Vec<Cell>| {
            let sql = format!(
                "SELECT COUNT(*) AS n FROM compat_permission_principals \
                 WHERE coalesce({filter}, false)"
            );
            v.run(&sql, args).unwrap().rows[0].get::<i64, _>("n")
        };
        let lists = [
            r#"["u1","u2","nope"]"#,
            r#"["u1",null]"#,
            "[]",
            "[null]",
            "[1,2]",
            r#"["u3",3]"#,
        ];
        let mut found = vec![];
        for list in lists {
            for not in ["", "NOT "] {
                let term = format!("name {not}IN (SELECT value FROM json_each(%))");
                let inline = n(&mut v, &term.replace('%', &format!("'{list}'")), vec![]);
                let bound = n(&mut v, &term.replace('%', "$1"), vec![list.encode()]);
                assert_eq!(bound, inline, "{term} with {list}");
                found.push(bound);
            }
        }
        // (IN, NOT IN) per list over u0..u15; a NULL member makes every
        // non-member unknown.
        assert_eq!(found, [2, 14, 1, 0, 0, 16, 0, 0, 0, 16, 1, 15]);
        let two = "name = ANY($1) AND target = ANY($2)";
        let args = vec![r#"["u1","u2"]"#.encode(), r#"["target-2"]"#.encode()];
        assert_eq!(n(&mut v, two, args), 1);
        // The next statement binds a new list; the previous one is gone.
        assert_eq!(n(&mut v, "name = ANY($1)", vec![r#"["u4"]"#.encode()]), 1);
        let three = r#"["u4","u5","u6"]"#.encode();
        assert_eq!(n(&mut v, "name = ANY($1)", vec![three]), 3);
        assert_eq!(n(&mut v, "name <> ALL($1)", vec![r#"["u4"]"#.encode()]), 15);
    }

    fn signing_key(v: &mut View, id: &str, from: Option<&str>) -> Result<Response> {
        v.run(
            "INSERT INTO signing_keys(id, name, key_type, public_key_pem, private_key_enc, \
             rotated_from) VALUES ($1, $1, 'gpg', 'pem', X'00', $2)",
            vec![id.encode(), from.encode()],
        )
    }

    fn signing_keys(v: &mut View) -> Vec<String> {
        v.run("SELECT id FROM signing_keys ORDER BY id", vec![])
            .unwrap()
            .rows
            .iter()
            .map(|r| r.get::<String, _>("id"))
            .collect()
    }

    #[test]
    fn upsert_takes_the_conflict_target_before_other_keys() {
        // nexus_blob_stores: `name` is the primary key, `name_lower` is
        // unique and comes first in the table's key list.
        let mut v = View::new().unwrap();
        let store = |v: &mut View, name: &str, lower: &str, path: &str| {
            v.run(
                "INSERT INTO nexus_blob_stores(name, name_lower, path) VALUES ($1, $2, $3) \
                 ON CONFLICT (name) DO UPDATE SET name_lower = EXCLUDED.name_lower, \
                 path = EXCLUDED.path",
                vec![name.encode(), lower.encode(), path.encode()],
            )
        };
        let path = |v: &mut View, name: &str| {
            v.run(
                "SELECT path FROM nexus_blob_stores WHERE name = $1",
                vec![name.encode()],
            )
            .unwrap()
            .rows
            .into_iter()
            .map(|r| r.get::<String, _>("path"))
            .collect::<Vec<_>>()
        };
        store(&mut v, "Default", "default", "/a").unwrap();
        store(&mut v, "Other", "other", "/b").unwrap();
        // The same row collides on the target and on name_lower: updated.
        store(&mut v, "Default", "default", "/c").unwrap();
        assert_eq!(path(&mut v, "Default"), vec!["/c".to_string()]);
        // No collision on the target, one on name_lower: refused.
        let e = store(&mut v, "DEFAULT", "default", "/d")
            .err()
            .expect("refused");
        assert!(
            e.to_string().contains("nexus_blob_stores_name_lower_key"),
            "{e}"
        );
        // The target's row, updated onto another row's name_lower: refused.
        let e = store(&mut v, "Default", "other", "/e")
            .err()
            .expect("refused");
        assert!(
            e.to_string().contains("nexus_blob_stores_name_lower_key"),
            "{e}"
        );
        assert_eq!(path(&mut v, "Default"), vec!["/c".to_string()]);
        // DO NOTHING on the target leaves a row that collides on both keys.
        v.run(
            "INSERT INTO nexus_blob_stores(name, name_lower, path) \
             VALUES ('Other', 'other', '/f') ON CONFLICT (name) DO NOTHING",
            vec![],
        )
        .unwrap();
        assert_eq!(path(&mut v, "Other"), vec!["/b".to_string()]);
        v.db.verify(true).unwrap();
    }

    #[test]
    fn deferred_reference_checks_cover_what_the_statement_changed() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(8)))])
            .unwrap();
        // Counted by a scan, not through an index.
        let principals = |v: &mut View, target: &str| {
            v.run(
                "SELECT name FROM compat_permission_principals \
                 WHERE coalesce(target = $1, false)",
                vec![target.encode()],
            )
            .unwrap()
            .rows
            .len()
        };
        // ON DELETE CASCADE finds the children through the equality index,
        // which later writes, rollbacks and cascades keep current.
        v.run(
            "DELETE FROM compat_permission_targets WHERE name = 'target-2'",
            vec![],
        )
        .unwrap();
        assert_eq!(principals(&mut v, "target-2"), 0);
        v.run(
            "INSERT INTO compat_permission_principals(target, kind, name, principal_id) \
             VALUES ('target-4', 'group', 'extra', 'x')",
            vec![],
        )
        .unwrap();
        v.db.begin();
        v.run(
            "DELETE FROM compat_permission_principals WHERE name = 'u5'",
            vec![],
        )
        .unwrap();
        v.db.rollback();
        for target in ["target-4", "target-5"] {
            assert!(principals(&mut v, target) > 0);
            v.run(
                "DELETE FROM compat_permission_targets WHERE name = $1",
                vec![target.encode()],
            )
            .unwrap();
            assert_eq!(principals(&mut v, target), 0, "{target}");
        }
        // ON UPDATE CASCADE.
        v.run(
            "UPDATE compat_permission_targets SET name = 'moved' WHERE name = 'target-3'",
            vec![],
        )
        .unwrap();
        assert_eq!(principals(&mut v, "target-3"), 0);
        assert_eq!(principals(&mut v, "moved"), 1);

        let add = signing_key;
        let keys = signing_keys;
        add(&mut v, "a", None).unwrap();
        add(&mut v, "b", Some("a")).unwrap();
        add(&mut v, "c", None).unwrap();
        assert!(add(&mut v, "d", Some("missing")).is_err());
        // A key still referenced (NO ACTION) cannot go, and nothing changes.
        let e = v
            .run("DELETE FROM signing_keys WHERE id = 'a'", vec![])
            .err()
            .unwrap();
        assert!(
            e.to_string()
                .contains("update or delete on table \"signing_keys\" violates foreign key"),
            "{e}"
        );
        assert_eq!(keys(&mut v), ["a", "b", "c"]);
        // Nor when the reference is new in the same transaction.
        v.db.begin();
        add(&mut v, "e", Some("c")).unwrap();
        assert!(
            v.run("DELETE FROM signing_keys WHERE id = 'c'", vec![])
                .is_err()
        );
        v.db.rollback();
        // An unreferenced key can go, and so can a key with its referrers.
        v.run("DELETE FROM signing_keys WHERE id = 'c'", vec![])
            .unwrap();
        v.run("DELETE FROM signing_keys WHERE id IN ('a', 'b')", vec![])
            .unwrap();
        assert!(keys(&mut v).is_empty());
        // ON DELETE SET NULL keeps the child without the reference.
        add(&mut v, "p", None).unwrap();
        v.run(
            "INSERT INTO users (id, username, email) VALUES ('u-1', 'signer', 's@example.invalid')",
            vec![],
        )
        .unwrap();
        v.run(
            "UPDATE signing_keys SET created_by = 'u-1' WHERE id = 'p'",
            vec![],
        )
        .unwrap();
        v.run("DELETE FROM users WHERE id = 'u-1'", vec![]).unwrap();
        let by = v
            .run("SELECT created_by FROM signing_keys WHERE id = 'p'", vec![])
            .unwrap()
            .rows[0]
            .get::<Option<String>, _>("created_by");
        assert_eq!(by, None);
        v.db.verify(true).unwrap();
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn deferred_reference_checks_see_what_triggers_write() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(8)))])
            .unwrap();
        // A row the statement writes after its first removal skips the
        // immediate check; the end of the statement checks it.
        v.db.fixture(
            "CREATE TRIGGER orphan AFTER DELETE ON compat_permission_targets \
             WHEN OLD.name = 'target-6' BEGIN \
             INSERT INTO compat_permission_principals(target, kind, name, principal_id) \
             VALUES ('missing', 'user', 'orphan', 'p'); END;",
        )
        .unwrap();
        let e = v
            .run(
                "DELETE FROM compat_permission_targets WHERE name = 'target-6'",
                vec![],
            )
            .err()
            .unwrap();
        assert!(is_fk_failure(&e), "{e}");
        let left = v
            .run(
                "SELECT name FROM compat_permission_principals WHERE target = 'target-6'",
                vec![],
            )
            .unwrap();
        assert_eq!(left.rows.len(), 1);
        // A key removed and written back by the same statement is still held.
        signing_key(&mut v, "r", None).unwrap();
        signing_key(&mut v, "s", Some("r")).unwrap();
        v.db.fixture(
            "CREATE TRIGGER rekey AFTER DELETE ON signing_keys WHEN OLD.id = 'r' BEGIN \
             INSERT INTO signing_keys(id, name, key_type, public_key_pem, private_key_enc) \
             VALUES ('r', 'again', 'gpg', 'pem', X'00'); END;",
        )
        .unwrap();
        v.run("DELETE FROM signing_keys WHERE id = 'r'", vec![])
            .unwrap();
        assert_eq!(signing_keys(&mut v), ["r", "s"]);
        v.db.verify(true).unwrap();
    }

    #[test]
    fn rows_move_on_write_while_an_index_holds_a_weak_reference() {
        // `engine::current` relies on this: a write through `make_mut` never
        // leaves the rows at the address an index recorded.
        let mut rows: Arc<crate::engine::Rows> = Arc::default();
        let seen = Arc::downgrade(&rows);
        let before = Arc::as_ptr(&rows);
        Arc::make_mut(&mut rows).insert(1, Arc::new(vec![]));
        assert!(!std::ptr::eq(seen.as_ptr(), Arc::as_ptr(&rows)));
        assert!(std::ptr::eq(seen.as_ptr(), before));
        let shared = rows.clone();
        let seen = Arc::downgrade(&rows);
        Arc::make_mut(&mut rows).insert(2, Arc::new(vec![]));
        assert!(!std::ptr::eq(seen.as_ptr(), Arc::as_ptr(&rows)));
        assert_eq!(shared.len(), 1);
    }

    #[test]
    fn indexes_kept_across_statements_follow_every_change_of_the_rows() {
        let ts = "2026-03-01T10:00:00.000000Z";
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(8)))])
            .unwrap();
        let insert = |v: &mut View, name: &str| {
            v.run(
                "INSERT INTO compat_permission_targets(name, document) VALUES ($1, '{}')",
                vec![name.encode()],
            )
        };
        // Unique key: the primary key `name`.
        let targets = |v: &mut View, name: &str| {
            v.run(
                "SELECT name FROM compat_permission_targets WHERE name = $1",
                vec![name.encode()],
            )
            .unwrap()
            .rows
            .len()
        };
        // Equality index: `name` alone is not a key of the principals.
        let principals = |v: &mut View, name: &str| {
            v.run(
                "SELECT target FROM compat_permission_principals WHERE name = $1",
                vec![name.encode()],
            )
            .unwrap()
            .rows
            .len()
        };

        // Built once, then maintained by later statements.
        assert_eq!(targets(&mut v, "target-1"), 1);
        assert!(insert(&mut v, "target-1").is_err());
        insert(&mut v, "fresh").unwrap();
        assert_eq!(targets(&mut v, "fresh"), 1);
        assert!(insert(&mut v, "fresh").is_err());
        v.run(
            "UPDATE compat_permission_targets SET name = 'renamed' WHERE name = 'fresh'",
            vec![],
        )
        .unwrap();
        assert_eq!(targets(&mut v, "fresh"), 0);
        insert(&mut v, "fresh").unwrap();
        assert!(insert(&mut v, "renamed").is_err());

        assert_eq!(principals(&mut v, "u3"), 1);
        v.run(
            "INSERT INTO compat_permission_principals(target, kind, name, principal_id) \
             VALUES ('target-4', 'group', 'u3', 'x')",
            vec![],
        )
        .unwrap();
        assert_eq!(principals(&mut v, "u3"), 2);

        // A rolled-back transaction leaves no trace in either index.
        v.db.begin();
        insert(&mut v, "rolled").unwrap();
        v.run(
            "DELETE FROM compat_permission_principals WHERE name = 'u3'",
            vec![],
        )
        .unwrap();
        assert_eq!(targets(&mut v, "rolled"), 1);
        assert_eq!(principals(&mut v, "u3"), 0);
        v.db.rollback();
        assert_eq!(targets(&mut v, "rolled"), 0);
        assert_eq!(principals(&mut v, "u3"), 2);
        insert(&mut v, "rolled").unwrap();

        // Rolling back to a savepoint does the same.
        v.db.begin();
        v.run("SAVEPOINT s", vec![]).unwrap();
        insert(&mut v, "saved").unwrap();
        assert_eq!(targets(&mut v, "saved"), 1);
        v.run("ROLLBACK TO SAVEPOINT s", vec![]).unwrap();
        assert_eq!(targets(&mut v, "saved"), 0);
        insert(&mut v, "saved").unwrap();
        v.db.release().unwrap();
        assert!(insert(&mut v, "saved").is_err());

        // A failed statement keeps none of the rows it wrote before failing.
        assert!(
            v.run(
                "INSERT INTO compat_permission_targets(name, document) \
                 VALUES ('half', '{}'), ('target-2', '{}')",
                vec![],
            )
            .is_err()
        );
        assert_eq!(targets(&mut v, "half"), 0);
        insert(&mut v, "half").unwrap();

        // Rows written by a replayed revision, outside the engine's writes.
        v.apply(vec![revision(json!([
            {"table":"compat_permission_targets","id":100,"fields":["applied","{}",ts,ts]},
            {"table":"compat_permission_principals","id":100,
             "fields":["applied","user","u3","p"]}
        ]))])
        .unwrap();
        assert_eq!(targets(&mut v, "applied"), 1);
        assert!(insert(&mut v, "applied").is_err());
        assert_eq!(principals(&mut v, "u3"), 3);

        // And the indexes agree with a full scan at the end.
        for name in [
            "applied", "half", "saved", "rolled", "fresh", "renamed", "target-7",
        ] {
            let scanned = v
                .run(
                    "SELECT name FROM compat_permission_targets WHERE coalesce(name = $1, false)",
                    vec![name.encode()],
                )
                .unwrap()
                .rows
                .len();
            assert_eq!(targets(&mut v, name), scanned, "{name}");
            assert_eq!(scanned, 1, "{name}");
        }
    }

    #[test]
    fn substring_and_cast_bound_values_match_a_full_scan() {
        let mut v = View::new().unwrap();
        v.apply(vec![revision(Value::Array(targets_and_principals(64)))])
            .unwrap();
        let count = |v: &mut View, filter: &str| {
            let n = |v: &mut View, f: &str| {
                let sql = format!(
                    "SELECT COUNT(*) AS n FROM compat_permission_targets t WHERE EXISTS \
                     (SELECT 1 FROM compat_permission_principals p WHERE {f})"
                );
                v.run(&sql, vec![]).unwrap().rows[0].get::<i64, _>("n")
            };
            let indexed = n(v, filter);
            let scanned = n(v, &format!("coalesce({filter}, false)"));
            assert_eq!(indexed, scanned, "{filter}");
            indexed
        };
        // The bound side computed from the outer row: a substring, a cast, both.
        assert_eq!(
            count(&mut v, "p.target = SUBSTRING('x' || t.name FROM 2)"),
            64
        );
        assert_eq!(count(&mut v, "p.target = CAST(t.name AS TEXT)"), 64);
        // `SUBSTRING(col FROM n)` is lowered to `substr(col,n)`: a function.
        assert_eq!(count(&mut v, "p.target = SUBSTRING(t.name FROM 1)"), 64);
        assert_eq!(count(&mut v, "p.target = substr('..' || t.name, 3)"), 64);
        assert_eq!(count(&mut v, "p.target = lower(upper(t.name))"), 64);
        assert_eq!(
            count(&mut v, "p.name = replace(t.name, 'target-', 'u')"),
            64
        );
        assert_eq!(count(&mut v, "p.target = upper(t.name)"), 0);
        assert_eq!(
            count(&mut v, "p.target = CAST(SUBSTRING(t.name FROM 1) AS TEXT)"),
            64
        );
        assert_eq!(count(&mut v, "p.target = SUBSTRING(t.name FROM 2)"), 0);
        assert_eq!(
            count(&mut v, "p.target = SUBSTRING(t.name FROM 1 FOR 7)"),
            0
        );
        // Fully bound primary key through a substring.
        assert_eq!(
            count(
                &mut v,
                "p.target = SUBSTRING('..target-5' FROM 3) AND p.kind = 'user' \
                 AND p.name = 'u5' AND t.name = 'target-5'"
            ),
            1
        );
    }

    #[test]
    fn v1_revision_replay_preserves_ids_and_rejects_partial_updates() {
        let mut v = View::new().unwrap();
        let change = json!({"table":"advisory_deltas","id":43,"fields":[43,"maven","sample","[]",0,"2026-03-01T10:00:00.000000Z",null]});
        let revision = |changes: Value| {
            serde_json::from_value::<Revision>(
                json!({"parent":"","nonce":Uuid::nil(),"changes":changes}),
            )
            .unwrap()
        };
        v.apply(vec![revision(json!([change]))]).unwrap();
        let result = v
            .run("SELECT id,name FROM advisory_deltas", vec![])
            .unwrap();
        assert_eq!(result.rows[0].get::<i64, _>("id"), 43);
        assert_eq!(result.rows[0].get::<String, _>("name"), "sample");
        let deletion = json!({"table":"advisory_deltas","id":43,"fields":null});
        let malformed = json!({"table":"advisory_deltas","id":44,"fields":[44]});
        assert!(
            v.apply(vec![revision(json!([deletion, malformed]))])
                .is_err()
        );
        assert_eq!(
            v.run("SELECT * FROM advisory_deltas", vec![])
                .unwrap()
                .rows
                .len(),
            1
        );
        // An older value in the same catch-up must not resurrect a deleted row.
        v.apply(vec![revision(json!([deletion])), revision(json!([change]))])
            .unwrap();
        assert_eq!(v.db.state.tables["advisory_deltas"].len(), 0);
        let created = v
            .run(
                "INSERT INTO advisory_deltas(ecosystem,name) VALUES ('maven',$1) RETURNING id",
                vec!["next".encode()],
            )
            .unwrap();
        assert_eq!(created.rows[0].get::<i64, _>(0), 44);
    }
}
