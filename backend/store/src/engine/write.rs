use super::*;
use serde_json::Value as Json;
fn position(fields: &[String], key: &str) -> Result<usize> {
    fields
        .iter()
        .position(|k| k.eq_ignore_ascii_case(key))
        .ok_or_else(|| invalid(format!("unknown column {key}")))
}
/// Up to this many written rows, a commit checks references by scanning.
pub(crate) const DIRECT_REFERENCE_CHECKS: usize = 16;
/// Parent key tuples per (parent table, referred columns), built lazily
/// for one verify pass and dropped with it.
type ParentKeys = HashMap<(String, Vec<String>), std::collections::HashSet<Vec<u8>>>;
fn record(table: &str, id: i64, row: Data) -> Binding {
    Binding {
        alias: table.into(),
        names: CAT.tables[table].fields.clone(),
        row,
        id: Some(id),
    }
}
fn scope(b: &Binding) -> Context {
    Context {
        bindings: vec![b.clone()],
        ..Default::default()
    }
}
fn fields(b: &Binding, keys: &[Ident]) -> Result<Vec<Cell>> {
    keys.iter()
        .map(|k| Ok(b.row[position(&b.names, &k.value)?].clone()))
        .collect()
}
fn target(f: &TableFactor) -> Result<(String, String)> {
    let TableFactor::Table { name: n, alias, .. } = f else {
        return Err(invalid("mutation target"));
    };
    Ok((
        name(n),
        alias
            .as_ref()
            .map(|x| name(&x.name))
            .unwrap_or_else(|| name(n)),
    ))
}
/// The unique key of `parent` whose columns are exactly `columns`, in order,
/// covering every row (no partial-index filter).
fn parent_key(parent: &str, columns: &[Ident]) -> Option<usize> {
    CAT.tables.get(parent)?.keys.iter().position(|k| {
        k.filter.is_none()
            && k.columns.len() == columns.len()
            && k.columns.iter().zip(columns).all(|(e, c)| {
                matches!(e, Expr::Identifier(id) if id.value.eq_ignore_ascii_case(&c.value))
            })
    })
}
/// An index expression without its spelling. PostgreSQL's indexes hash long text
/// with `md5(...)` to fit a page and ours store it whole: the same uniqueness.
fn index_key(s: &str) -> String {
    static HASHED: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\bmd5\((\w+)\)").unwrap());
    let key: String = s
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '"')
        .collect();
    HASHED.replace_all(&key, "$1").into_owned()
}
fn applies(key: &Key, conflict: &OnConflict) -> bool {
    match &conflict.conflict_target {
        None => true,
        Some(ConflictTarget::OnConstraint(n)) => key.name == name(n),
        Some(ConflictTarget::Columns(cols)) => {
            let input = cols
                .iter()
                .map(|k| k.value.as_str())
                .collect::<Vec<_>>()
                .join(",");
            let stored = key
                .columns
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join(",");
            index_key(&input) == index_key(&stored)
        }
    }
}
/// Callers recognise a conflict by PostgreSQL's words, so report it in them.
fn violation(key: &Key) -> Error {
    Error::constraint(
        "23505",
        &key.name,
        &format!(
            "duplicate key value violates unique constraint \"{}\"",
            key.name
        ),
    )
}
/// A row of `table` names a `parent` row that does not exist.
fn dangling(fk: &ForeignKeyConstraint, table: &str, parent: &str) -> Error {
    Error::constraint(
        "23503",
        &fk.name.as_ref().map(name).unwrap_or_default(),
        &format!(
            "insert or update on table \"{table}\" violates foreign key constraint \
             (no such row in \"{parent}\")"
        ),
    )
}
/// The value a column keeps of a text: PostgreSQL's literal forms become the
/// form the store compares and reads back.
fn column_value(table: &str, field: &str, v: Cell) -> Result<Cell> {
    let Cell::Text(s) = &v else { return Ok(v) };
    let Some(ty) = crate::archive::SCHEMA.get(table).and_then(|t| t.get(field)) else {
        return Ok(v);
    };
    Ok(match ty.as_str() {
        // The name of the zero timestamp would sort after every real one.
        "timestamptz" if s == "epoch" => chrono::DateTime::<chrono::Utc>::UNIX_EPOCH.encode(),
        // A bare date is midnight, in the form every other timestamp has.
        "timestamptz" if s.len() == 10 => match s.parse::<chrono::NaiveDate>() {
            Ok(day) => day.and_time(chrono::NaiveTime::MIN).and_utc().encode(),
            Err(_) => v,
        },
        // The text of a document's boolean (`->>`).
        "bool" => match s.as_str() {
            "true" => true.encode(),
            "false" => false.encode(),
            _ => v,
        },
        "bytea" => Cell::Blob(match s.strip_prefix("\\x") {
            Some(digits) => hex::decode(digits).map_err(invalid)?,
            None => s.clone().into_bytes(),
        }),
        // A plain array literal such as `{read,write}`.
        "_text" | "_varchar" => scalar::array_literal(s).unwrap_or(v),
        _ => v,
    })
}
impl Engine {
    fn check_row(&mut self, table: &str, b: &Binding) -> Result<()> {
        let t = &CAT.tables[table];
        if b.row.len() != t.fields.len() {
            return Err(invalid("wrong number of revision fields"));
        }
        for &i in &t.required {
            if b.row[i].null() {
                return Err(Error::fault(
                    "23502",
                    &format!("NOT NULL constraint failed: {table}.{}", t.fields[i]),
                ));
            }
        }
        for (key, expr) in &t.checks {
            let check = self.eval(&scope(b), expr)?;
            if !check.null() && !check.truth() {
                return Err(Error::constraint(
                    "23514",
                    key,
                    &format!("CHECK constraint failed: {key}"),
                ));
            }
        }
        Ok(())
    }
    fn key(&mut self, b: &Binding, k: &Key) -> Result<Option<Vec<Cell>>> {
        let ctx = scope(b);
        if !self.condition(&ctx, k.filter.as_ref())? {
            return Ok(None);
        }
        let vs = self.values(&ctx, &k.columns)?;
        if vs.iter().any(Cell::null) {
            if k.primary {
                return Err(Error::fault("23502", "null primary key"));
            }
            return Ok(None);
        }
        Ok(Some(vs))
    }
    /// Drops the unique-key index of `table` when its rows changed outside
    /// [`Self::write_row`], or were replaced by a rollback or a restore.
    fn forget_stale_keys(&mut self, table: &str) {
        if let Some((seen, _)) = self.keys.get(table)
            && !self
                .state
                .tables
                .get(table)
                .is_some_and(|rows| super::current(seen, rows))
        {
            self.keys.remove(table);
        }
    }
    // These indexes outlive the statement: `write_row` maintains them, and
    // `forget_stale_keys` drops them once the rows changed any other way.
    pub(super) fn build_keys(&mut self, table: &str) -> Result<()> {
        self.forget_stale_keys(table);
        if self.keys.contains_key(table) {
            return Ok(());
        }
        let mut maps = vec![HashMap::new(); CAT.tables[table].keys.len()];
        let rows = self.state.tables[table].clone();
        for (&id, row) in rows.iter() {
            let b = record(table, id, row.clone());
            for (i, key) in CAT.tables[table].keys.iter().enumerate() {
                if let Some(value) = self.key(&b, key)?
                    && maps[i].insert(read::tuple_key(&value)?, id).is_some()
                {
                    return Err(violation(key));
                }
            }
        }
        self.keys
            .insert(table.into(), (Arc::downgrade(&rows), maps));
        Ok(())
    }
    fn conflict(
        &mut self,
        table: &str,
        b: &Binding,
        skip: Option<i64>,
    ) -> Result<Option<(&'static Key, i64)>> {
        self.conflict_on(table, b, skip, |_| true)
    }
    /// The first of `table`'s keys that `wanted` accepts on which `b`
    /// collides with a row other than `skip`, and that row.
    fn conflict_on(
        &mut self,
        table: &str,
        b: &Binding,
        skip: Option<i64>,
        wanted: impl Fn(&Key) -> bool,
    ) -> Result<Option<(&'static Key, i64)>> {
        self.build_keys(table)?;
        for (i, key) in CAT.tables[table].keys.iter().enumerate() {
            if wanted(key)
                && let Some(values) = self.key(b, key)?
                && let Some(&id) = self.keys[table].1[i].get(&read::tuple_key(&values)?)
                && Some(id) != skip
            {
                return Ok(Some((key, id)));
            }
        }
        Ok(None)
    }
    fn write_row(&mut self, table: &str, id: i64, next: Option<&Binding>) -> Result<()> {
        let eq_edits = self.eq_index_edits(table, id, next.map(|b| &b.row))?;
        self.forget_stale_keys(table);
        if self.keys.contains_key(table) {
            let old = self
                .state
                .rows(table)?
                .get(&id)
                .map(|row| record(table, id, row.clone()));
            // Evaluate every key before touching the index, so an error
            // cannot leave it half updated.
            let mut edits = vec![];
            for (i, key) in CAT.tables[table].keys.iter().enumerate() {
                if let Some(ref b) = old
                    && let Some(v) = self.key(b, key)?
                {
                    edits.push((i, read::tuple_key(&v)?, None));
                }
                if let Some(b) = next
                    && let Some(v) = self.key(b, key)?
                {
                    edits.push((i, read::tuple_key(&v)?, Some(id)));
                }
            }
            let maps = &mut self.keys.get_mut(table).unwrap().1;
            for (i, value, owner) in edits {
                match owner {
                    Some(id) => maps[i].insert(value, id),
                    None => maps[i].remove(&value),
                };
            }
        }
        self.apply_eq_index_edits(id, eq_edits);
        self.state.put(table, id, next.map(|b| b.row.clone()))?;
        // The write moved the rows; the maintained indexes describe them.
        let rows = Arc::downgrade(&self.state.tables[table]);
        if let Some((seen, _)) = self.keys.get_mut(table) {
            *seen = rows.clone();
        }
        for ((t, _), (seen, _)) in self.eq_index.iter_mut() {
            if t == table {
                *seen = rows.clone();
            }
        }
        Ok(())
    }
    /// The ids of the rows of `table` whose `columns` hold `values`: from the
    /// equality index when the values are text, else by a scan.
    fn rows_with(&mut self, table: &str, columns: &[Ident], values: &[Cell]) -> Result<Vec<i64>> {
        let names = &CAT.tables[table].fields;
        let mut probe = columns
            .iter()
            .zip(values)
            .map(|(c, v)| Ok((position(names, &c.value)?, v.clone())))
            .collect::<Result<Vec<_>>>()?;
        probe.sort_by_key(|(i, _)| *i);
        if probe.iter().all(|(_, v)| matches!(v, Cell::Text(_)))
            && probe.windows(2).all(|w| w[0].0 != w[1].0)
        {
            let (cols, probe): (Vec<usize>, Vec<Cell>) = probe.into_iter().unzip();
            if let Some(ids) = self.eq_rows(table, cols, &[probe])? {
                return Ok(ids);
            }
        }
        let rows = self.state.tables[table].clone();
        let mut ids = vec![];
        for (&id, row) in rows.iter() {
            if fields(&record(table, id, row.clone()), columns)? == values {
                ids.push(id);
            }
        }
        Ok(ids)
    }
    /// Whether a row of `parent` holds `values` in `columns`.
    fn parent_holds(&mut self, parent: &str, columns: &[Ident], values: &[Cell]) -> Result<bool> {
        if !values.iter().any(|c| matches!(c, Cell::Real(_)))
            && let Some(i) = parent_key(parent, columns)
        {
            self.build_keys(parent)?;
            return Ok(self.keys[parent].1[i].contains_key(&read::tuple_key(values)?));
        }
        Ok(!self.rows_with(parent, columns, values)?.is_empty())
    }
    /// The reference check at the end of a statement that deferred it (one
    /// that removed rows): the rows it wrote reference existing parents, and
    /// no row still references a key it removed or changed. The rows it did
    /// not touch were consistent before it, so this is the whole-registry
    /// check restricted to what the statement can have broken.
    pub(crate) fn verify_statement(&mut self, before: &Snapshot) -> Result<()> {
        let row = |s: &Snapshot, t: &str, id: i64| s.tables.get(t)?.get(&id).cloned();
        let changed = self
            .state
            .dirty
            .iter()
            .filter(|(t, id)| {
                CAT.tables.contains_key(t)
                    && match (row(before, t, *id), row(&self.state, t, *id)) {
                        (Some(a), Some(b)) => !Arc::ptr_eq(&a, &b),
                        (a, b) => a.is_some() != b.is_some(),
                    }
            })
            .cloned()
            .collect::<Vec<_>>();
        for (table, id) in &changed {
            if let Some(now) = row(&self.state, table, *id) {
                self.check_references(table, &record(table, *id, now), None)?;
            }
        }
        for (table, id) in &changed {
            let Some(old) = row(before, table, *id) else {
                continue;
            };
            let old = record(table, *id, old);
            let new = row(&self.state, table, *id).map(|r| record(table, *id, r));
            for (child, t) in &CAT.tables {
                for fk in &t.refs {
                    if name(&fk.foreign_table) != *table {
                        continue;
                    }
                    let keys = fields(&old, &fk.referred_columns)?;
                    if keys.iter().any(Cell::null) {
                        continue;
                    }
                    if let Some(new) = &new
                        && fields(new, &fk.referred_columns)? == keys
                    {
                        continue;
                    }
                    if self.parent_holds(table, &fk.referred_columns, &keys)?
                        || self.rows_with(child, &fk.columns, &keys)?.is_empty()
                    {
                        continue;
                    }
                    return Err(Error::constraint(
                        "23503",
                        &fk.name.as_ref().map(name).unwrap_or_default(),
                        &format!(
                            "update or delete on table \"{table}\" violates foreign key \
                             constraint on table \"{child}\""
                        ),
                    ));
                }
            }
        }
        self.verify_visibility()
    }
    fn references(&mut self, table: &str, b: &Binding) -> Result<()> {
        self.check_references(table, b, None)
    }
    /// Foreign-key check for one row. With `index`, parent keys are looked up
    /// in a set built once per (parent, columns) for the current state, so a
    /// whole-table verify is linear instead of scanning the parent per row.
    /// Reuse a current unique index even in a batch, so verifying many downloads
    /// never rebuilds an already indexed parent. Keys holding a `Real` keep the
    /// scan: `f64` equality is not the same as equality of its encoding
    /// (`-0.0`, `NaN`).
    fn check_references(
        &mut self,
        table: &str,
        b: &Binding,
        mut index: Option<&mut ParentKeys>,
    ) -> Result<()> {
        for fk in &CAT.tables[table].refs {
            let keys = fields(b, &fk.columns)?;
            if keys.iter().any(Cell::null) {
                continue;
            }
            let parent = name(&fk.foreign_table);
            let exact = keys.iter().any(|c| matches!(c, Cell::Real(_)));
            let indexed = self.keys.get(&parent).is_some_and(|(seen, _)| {
                self.state
                    .tables
                    .get(&parent)
                    .is_some_and(|rows| super::current(seen, rows))
            });
            let unique = if exact || (index.is_some() && !indexed) {
                None
            } else {
                parent_key(&parent, &fk.referred_columns)
            };
            if let Some(i) = unique {
                self.build_keys(&parent)?;
                if !self.keys[&parent].1[i].contains_key(&read::tuple_key(&keys)?) {
                    return Err(dangling(fk, table, &parent));
                }
                continue;
            }
            let found = match index.as_deref_mut() {
                Some(index) if !exact => {
                    let slot = (
                        parent.clone(),
                        fk.referred_columns
                            .iter()
                            .map(|c| c.value.to_lowercase())
                            .collect::<Vec<_>>(),
                    );
                    if !index.contains_key(&slot) {
                        let mut set = std::collections::HashSet::new();
                        for (&id, v) in self.state.rows(&parent)?.iter() {
                            if let Ok(vs) =
                                fields(&record(&parent, id, v.clone()), &fk.referred_columns)
                            {
                                set.insert(read::tuple_key(&vs)?);
                            }
                        }
                        index.insert(slot.clone(), set);
                    }
                    index[&slot].contains(&read::tuple_key(&keys)?)
                }
                _ => self.state.rows(&parent)?.iter().any(|(&id, v)| {
                    fields(&record(&parent, id, v.clone()), &fk.referred_columns)
                        .is_ok_and(|vs| vs == keys)
                }),
            };
            if !found {
                return Err(dangling(fk, table, &parent));
            }
        }
        Ok(())
    }
    pub(crate) fn verify_visibility(&self) -> Result<()> {
        let fields = &CAT.tables["repositories"].fields;
        let v = position(fields, "visibility")?;
        let p = position(fields, "is_public")?;
        for r in self.state.rows("repositories")?.values() {
            if r[v].null() || r[p].null() || r[p].truth() != (r[v] == "public".encode()) {
                return Err(Error::invalid("repository visibility"));
            }
        }
        Ok(())
    }
    pub(crate) fn verify(&mut self, full: bool) -> Result<()> {
        let mut index = ParentKeys::new();
        if !full && !self.state.deferred {
            // Only rows written since the last commit need a reference check.
            // `dirty` is ordered like the catalog walk below, so the first
            // failure reported is the same one. A handful of rows is cheaper
            // to check against the parents' kept unique-key indexes (or by
            // scanning) than by indexing every large parent table afresh.
            let dirty = self.state.dirty.iter().cloned().collect::<Vec<_>>();
            let indexed = dirty.len() > DIRECT_REFERENCE_CHECKS;
            for (table, id) in dirty {
                if !CAT.tables.contains_key(&table) {
                    continue;
                }
                let Some(row) = self.state.rows(&table)?.get(&id).cloned() else {
                    continue;
                };
                let b = record(&table, id, row);
                self.check_references(&table, &b, indexed.then_some(&mut index))?
            }
            return self.verify_visibility();
        }
        for (table, t) in &CAT.tables {
            let rows = self.state.tables[table].clone();
            let mut sets = vec![BTreeSet::new(); t.keys.len()];
            for (&id, row) in rows.iter() {
                let b = record(table, id, row.clone());
                if full {
                    self.check_row(table, &b)?;
                    for (i, key) in t.keys.iter().enumerate() {
                        if let Some(v) = self.key(&b, key)?
                            && !sets[i].insert(read::tuple_key(&v)?)
                        {
                            return Err(violation(key));
                        }
                    }
                }
                self.check_references(table, &b, Some(&mut index))?
            }
        }
        self.verify_visibility()
    }
    fn fresh(&mut self, table: &str) -> Result<Binding> {
        let t = CAT
            .tables
            .get(table)
            .ok_or_else(|| invalid(format!("unknown table {table}")))?;
        let id = self
            .state
            .high_water
            .get(table)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .ok_or_else(|| invalid("row identifier overflow"))?;
        let mut values = vec![Cell::Null; t.fields.len()];
        for (i, e) in &t.defaults {
            values[*i] = self.eval(&Context::default(), e)?
        }
        Ok(record(table, id, Arc::new(values)))
    }
    fn prepare_id(&self, table: &str, b: &mut Binding) -> Result<i64> {
        let mut id = b.id.ok_or_else(|| invalid("missing row identifier"))?;
        if let Some(i) = CAT.tables[table].serial {
            if b.row[i].null() {
                Arc::make_mut(&mut b.row)[i] = id.encode()
            } else {
                id = i64::decode(&b.row[i])?;
                b.id = Some(id)
            }
        }
        Ok(id)
    }
    pub(crate) fn import_row(&mut self, table: &str, data: &Json) -> Result<Json> {
        let mut b = self.fresh(table)?;
        let types = &crate::archive::SCHEMA[table];
        for (i, field) in b.names.iter().enumerate() {
            let Some(value) = data.get(field) else {
                continue;
            };
            let ty = &types[field];
            Arc::make_mut(&mut b.row)[i] = if value.is_null() {
                Cell::Null
            } else if ty == "bytea" {
                Cell::Blob(
                    hex::decode(
                        value
                            .as_str()
                            .and_then(|v| v.strip_prefix("\\x"))
                            .ok_or_else(|| invalid("archive bytes"))?,
                    )
                    .map_err(invalid)?,
                )
            } else if ty.starts_with('_') || ty.starts_with("json") {
                value.to_string().encode()
            } else {
                scalar::json_cell(value)
            };
        }
        let id = self.prepare_id(table, &mut b)?;
        if self.state.rows(table)?.get(&id).is_some() {
            return Err(invalid("duplicate row identifier"));
        }
        self.forget_eq_index(table);
        self.state.put(table, id, Some(b.row.clone()))?;
        scalar::project(&b)
    }
    #[cfg(feature = "test-support")]
    pub fn fixture(&mut self, sql: &str) -> Result<()> {
        let boundary =
            regex::Regex::new(r"(?i)\b(?:CREATE\s+(?:TEMP\s+)?TRIGGER|DROP\s+TRIGGER)\s+").unwrap();
        let mut starts = boundary
            .find_iter(sql)
            .map(|m| m.start())
            .collect::<Vec<_>>();
        starts.push(sql.len());
        if starts.len() < 2 {
            return Err(invalid("expected test rule"));
        }
        let raise = regex::Regex::new(r"(?i)RAISE\(\s*(?:ABORT|FAIL|ROLLBACK)\s*,").unwrap();
        for pair in starts.windows(2) {
            let fragment = sql[pair[0]..pair[1]].trim();
            if fragment.to_uppercase().starts_with("DROP") {
                let id = fragment
                    .trim_end_matches(';')
                    .split_whitespace()
                    .last()
                    .unwrap();
                let id = name(id);
                self.fixtures.retain(|r| r.name != id);
            } else {
                self.fixtures
                    .push(rule(&raise.replace_all(fragment, "registry_raise("))?)
            }
        }
        Ok(())
    }
    fn fire(
        &mut self,
        table: &str,
        timing: &str,
        event: &str,
        old: Option<&Binding>,
        new: Option<&Binding>,
        changed: &[String],
    ) -> Result<()> {
        if self.replay {
            return Ok(());
        }
        let mut ctx = Context::default();
        for (alias, row) in [("old", old), ("new", new)] {
            if let Some(b) = row {
                let mut b = b.clone();
                b.alias = alias.into();
                ctx.bindings.push(b)
            }
        }
        let rules = CAT.rules.iter();
        #[cfg(feature = "test-support")]
        let rules = rules.chain(self.fixtures.iter());
        let rules = rules
            .rev()
            .filter(|r| {
                r.table == table
                    && r.timing == timing
                    && r.event == event
                    && !self.active.contains(&r.name)
                    && (r.columns.is_empty() || r.columns.iter().any(|k| changed.contains(k)))
            })
            .cloned()
            .collect::<Vec<_>>();
        for rule in rules {
            if self.condition(&ctx, rule.when.as_ref())? {
                self.active.push(rule.name.clone());
                let flag = self.inserted;
                for stmt in &rule.body {
                    self.statement(stmt, &ctx)?;
                }
                self.inserted = flag;
                self.active.pop();
            }
        }
        Ok(())
    }
    fn returning(
        &mut self,
        result: &mut Relation,
        items: Option<&[SelectItem]>,
        row: &Binding,
    ) -> Result<()> {
        result.changes += 1;
        if let Some(p) = items {
            let c = scope(row);
            result.names = read::headings(&c, p)?;
            result.rows.push(self.project(&c, p)?)
        }
        Ok(())
    }
    pub(super) fn insert(&mut self, i: &Insert, outer: &Context) -> Result<Relation> {
        let TableObject::TableName(n) = &i.table else {
            return Err(invalid("insert target"));
        };
        let table = name(n);
        let t = table.as_str();
        #[cfg(feature = "test-support")]
        if t == "fixture_veto" {
            self.state.veto = true;
            return Ok(Relation::default());
        }
        let source = if let Some(q) = &i.source {
            self.query(q, outer)?.rows
        } else {
            vec![Arc::default()]
        };
        let mut result = Relation::default();
        let view = CAT.views.get(t);
        let names = if let Some(v) = view {
            if let SetExpr::Select(select) = v.body.as_ref() {
                read::headings(&Context::default(), &select.projection)?
            } else {
                return Err(invalid("non-writable view"));
            }
        } else {
            CAT.tables
                .get(t)
                .ok_or_else(|| invalid(format!("unknown table {table}")))?
                .fields
                .clone()
        };
        let cols = if i.columns.is_empty() {
            (0..names.len()).collect::<Vec<_>>()
        } else {
            i.columns
                .iter()
                .map(|o| position(&names, &name(o)))
                .collect::<Result<_>>()?
        };
        if let Some(p) = &i.returning {
            result.names = read::headings(&scope(&Binding::null(t, names.clone())), p)?
        }
        for data in source {
            if i.source.is_some() && cols.len() != data.len() {
                return Err(invalid(format!(
                    "{t} insert has {} fields for {} columns",
                    data.len(),
                    cols.len()
                )));
            }
            // The row trigger emits (repository, subdir, package, mark).
            // Coalesce only within this statement, never across writers.
            if t == "conda_shard_dirty"
                && self.active.last().is_some_and(|rule| rule == "mark_conda")
                && !self.conda_marks.insert(read::tuple_key(&data[..3])?)
            {
                continue;
            }
            let mut b = if view.is_some() {
                Binding::null(t, names.clone())
            } else {
                self.fresh(t)?
            };
            for (&pos, v) in cols.iter().zip(data.iter()) {
                Arc::make_mut(&mut b.row)[pos] = if view.is_some() {
                    v.clone()
                } else {
                    column_value(t, &names[pos], v.clone())?
                }
            }
            if view.is_some() {
                self.fire(t, "INSTEAD OF", "INSERT", None, Some(&b), &[])?;
                continue;
            }
            let id = self.prepare_id(t, &mut b)?;
            self.fire(t, "BEFORE", "INSERT", None, Some(&b), &[])?;
            self.check_row(t, &b)?;
            // The conflict target decides first, as in PostgreSQL: a row that
            // collides on it takes the DO action even when it also collides
            // on another key, which is usually the same existing row. Any
            // other collision is a violation; the DO UPDATE checks its result
            // against the other rows.
            let arbiter = match &i.on {
                Some(OnInsert::OnConflict(on)) => {
                    self.conflict_on(t, &b, None, |key| applies(key, on))?
                }
                _ => None,
            };
            let collision = match arbiter {
                Some(hit) => Some(hit),
                None => self.conflict(t, &b, None)?,
            };
            if let Some((key, existing)) = collision {
                let Some(OnInsert::OnConflict(on)) = &i.on else {
                    return Err(violation(key));
                };
                if !applies(key, on) {
                    return Err(violation(key));
                }
                let OnConflictAction::DoUpdate(change) = &on.action else {
                    continue;
                };
                let old = record(t, existing, self.state.rows(t)?[&existing].clone());
                b.alias = "excluded".into();
                let mut c = outer.child();
                c.bindings.push(b);
                c.bindings.push(old.clone());
                if !self.condition(&c, change.selection.as_ref())? {
                    continue;
                }
                let updated = self.assign(t, &old, &c, &change.assignments)?;
                self.inserted = false;
                self.returning(&mut result, i.returning.as_deref(), &updated)?;
            } else {
                self.write_row(t, id, Some(&b))?;
                if !self.replay && !self.state.deferred {
                    self.references(t, &b)?
                }
                self.fire(t, "AFTER", "INSERT", None, Some(&b), &[])?;
                let b = self.settled(t, b)?;
                self.inserted = true;
                self.returning(&mut result, i.returning.as_deref(), &b)?;
            }
        }
        Ok(result)
    }
    fn assign(
        &mut self,
        t: &str,
        old: &Binding,
        c: &Context,
        assignments: &[Assignment],
    ) -> Result<Binding> {
        let mut next = old.clone();
        let mut changed = vec![];
        for a in assignments {
            let (targets, values) = match &a.target {
                AssignmentTarget::ColumnName(k) => {
                    (std::slice::from_ref(k), vec![self.eval(c, &a.value)?])
                }
                AssignmentTarget::Tuple(ks) => {
                    let row = self.tuple(c, &a.value)?;
                    (
                        ks.as_slice(),
                        row.unwrap_or_else(|| vec![Cell::Null; ks.len()]),
                    )
                }
            };
            if targets.len() != values.len() {
                return Err(invalid("tuple arity"));
            }
            for (k, value) in targets.iter().zip(values) {
                let k = name(k);
                let field = k.rsplit('.').next().unwrap();
                let i = position(&old.names, field)?;
                Arc::make_mut(&mut next.row)[i] = column_value(t, field, value)?;
                changed.push(field.to_string());
            }
        }
        self.replace(t, old, &next, &changed)?;
        self.settled(t, next)
    }
    /// The row as its own table's rules left it. Most of those rules replace
    /// PostgreSQL `BEFORE` triggers, whose changes `RETURNING` reports.
    fn settled(&self, t: &str, mut b: Binding) -> Result<Binding> {
        if let Some(id) = b.id
            && let Some(row) = self.state.rows(t)?.get(&id)
        {
            b.row = row.clone()
        }
        Ok(b)
    }
    fn replace(
        &mut self,
        t: &str,
        old: &Binding,
        next: &Binding,
        changed: &[String],
    ) -> Result<()> {
        self.fire(t, "BEFORE", "UPDATE", Some(old), Some(next), changed)?;
        self.check_row(t, next)?;
        if let Some((key, _)) = self.conflict(t, next, old.id)? {
            return Err(violation(key));
        }
        self.write_row(t, old.id.unwrap(), Some(next))?;
        if !self.state.deferred {
            self.references(t, next)?
        }
        self.cascade(t, old, Some(next))?;
        self.fire(t, "AFTER", "UPDATE", Some(old), Some(next), changed)
    }
    fn cascade(&mut self, table: &str, old: &Binding, new: Option<&Binding>) -> Result<()> {
        for (child, t) in &CAT.tables {
            for fk in &t.refs {
                if name(&fk.foreign_table) != table {
                    continue;
                }
                let keys = fields(old, &fk.referred_columns)?;
                if keys.iter().any(Cell::null) {
                    continue;
                }
                if let Some(new) = new
                    && fields(new, &fk.referred_columns)? == keys
                {
                    continue;
                }
                for id in self.rows_with(child, &fk.columns, &keys)? {
                    // An earlier action of this loop may have changed the row.
                    let Some(row) = self.state.rows(child)?.get(&id).cloned() else {
                        continue;
                    };
                    let b = record(child, id, row);
                    if fields(&b, &fk.columns)? != keys {
                        continue;
                    }
                    match if new.is_some() {
                        fk.on_update
                    } else {
                        fk.on_delete
                    } {
                        Some(ReferentialAction::Cascade) if new.is_none() => {
                            self.remove(child, &b)?
                        }
                        Some(ReferentialAction::SetNull | ReferentialAction::Cascade) => {
                            let mut next = b.clone();
                            let mut changed = vec![];
                            for (i, k) in fk.columns.iter().enumerate() {
                                let pos = position(&next.names, &k.value)?;
                                Arc::make_mut(&mut next.row)[pos] = if fk.on_update
                                    == Some(ReferentialAction::Cascade)
                                    && let Some(new) = new
                                {
                                    fields(new, &fk.referred_columns)?[i].clone()
                                } else {
                                    Cell::Null
                                };
                                changed.push(k.value.clone())
                            }
                            self.replace(child, &b, &next, &changed)?;
                        }
                        _ if self.state.deferred => {}
                        _ => {
                            return Err(Error::fault(
                                "23503",
                                &format!(
                                    "update or delete on table \"{table}\" violates foreign key \
                                     constraint on table \"{child}\""
                                ),
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn remove(&mut self, t: &str, b: &Binding) -> Result<()> {
        let id = b.id.unwrap();
        if self.state.rows(t)?.get(&id).is_none() {
            return Ok(());
        }
        // A child rule can update another child before both are removed. Check
        // references after the complete cascade and before publishing the statement.
        self.state.deferred = true;
        self.fire(t, "BEFORE", "DELETE", Some(b), None, &[])?;
        self.write_row(t, id, None)?;
        self.cascade(t, b, None)?;
        self.fire(t, "AFTER", "DELETE", Some(b), None, &[])
    }
    /// The rows an UPDATE or DELETE may touch: the candidates `lookup`
    /// derives from its WHERE clause, or every row. Only without joined
    /// tables, whose bindings would shadow the target's bare column names.
    /// The statement still evaluates its full condition on each candidate.
    fn mutation_candidates(
        &mut self,
        t: &str,
        alias: &str,
        selection: Option<&Expr>,
        joined: bool,
        outer: &Context,
    ) -> Result<Vec<(i64, Data)>> {
        if !joined
            && let Some(filter) = selection
            && let Some(mut ids) = self.lookup(t, alias, filter, &outer.child())?
        {
            ids.sort_unstable();
            ids.dedup();
            let rows = self.state.rows(t)?;
            return Ok(ids
                .into_iter()
                .filter_map(|id| rows.get(&id).map(|v| (id, v.clone())))
                .collect());
        }
        Ok(self
            .state
            .rows(t)?
            .iter()
            .map(|(&id, v)| (id, v.clone()))
            .collect())
    }
    pub(super) fn update(&mut self, u: &Update, outer: &Context) -> Result<Relation> {
        let (t, alias) = target(&u.table.relation)?;
        let from = match &u.from {
            Some(UpdateTableFromKind::AfterSet(t) | UpdateTableFromKind::BeforeSet(t)) => {
                t.as_slice()
            }
            None => &[],
        };
        let mut result = Relation::default();
        // Normalization rules update the row they have just inserted.
        // Narrow that common case without scanning or cloning the whole table.
        let candidates = if let Some(Expr::BinaryOp {
            left,
            op: BinaryOperator::Eq,
            right,
        }) = &u.selection
            && let Expr::Identifier(field) = left.as_ref()
            && field.value == "id"
            && let Expr::CompoundIdentifier(ids) = right.as_ref()
            && ids.len() == 2
            && ids[0].value.eq_ignore_ascii_case("new")
            && ids[1].value == "id"
            && let Some(b) = outer.bindings.iter().rev().find(|b| b.alias == "new")
            && Arc::ptr_eq(&b.names, &CAT.tables[&t].fields)
            && let Some(id) = b.id
            && CAT.tables[&t]
                .keys
                .iter()
                .any(|key| key.primary && key.columns.len() == 1 && name(&key.columns[0]) == "id")
        {
            self.state
                .rows(&t)?
                .get(&id)
                .map(|v| vec![(id, v.clone())])
                .unwrap_or_default()
        } else {
            let joined = !from.is_empty() || !u.table.joins.is_empty();
            self.mutation_candidates(&t, &alias, u.selection.as_ref(), joined, outer)?
        };

        // With a FROM list, RETURNING may name its columns as well.
        let joined = !from.is_empty()
            && u.returning.as_ref().is_some_and(|p| {
                p.iter().all(|i| {
                    matches!(
                        i,
                        SelectItem::UnnamedExpr(_) | SelectItem::ExprWithAlias { .. }
                    )
                })
            });
        if let Some(p) = &u.returning {
            result.names = read::headings(
                &scope(&Binding::null(&alias, CAT.tables[&t].fields.clone())),
                p,
            )?
        }
        for (id, row) in candidates {
            let mut old = record(&t, id, row);
            old.alias = alias.clone();
            let mut c = outer.child();
            c.bindings.push(old.clone());
            for ctx in self.join_tables(&c, from)?.1 {
                if self.condition(&ctx, u.selection.as_ref())? {
                    let next = self.assign(&t, &old, &ctx, &u.assignments)?;
                    if joined && let Some(p) = &u.returning {
                        let mut ctx = ctx;
                        ctx.bindings.push(next);
                        result.changes += 1;
                        result.rows.push(self.project(&ctx, p)?);
                    } else {
                        self.returning(&mut result, u.returning.as_deref(), &next)?;
                    }
                    break;
                }
            }
        }
        Ok(result)
    }
    pub(super) fn delete(&mut self, d: &Delete, outer: &Context) -> Result<Relation> {
        let (FromTable::WithFromKeyword(tables) | FromTable::WithoutKeyword(tables)) = &d.from;
        let (t, alias) = target(
            &tables
                .first()
                .ok_or_else(|| invalid("delete source"))?
                .relation,
        )?;
        let mut result = Relation::default();
        if !self.state.tables.contains_key(&t) {
            return Err(invalid(format!("unknown table {t}")));
        }
        let joined = tables.len() > 1
            || tables.first().is_some_and(|f| !f.joins.is_empty())
            || d.using.as_deref().is_some_and(|u| !u.is_empty());
        let rows = self.mutation_candidates(&t, &alias, d.selection.as_ref(), joined, outer)?;
        if let Some(p) = &d.returning {
            result.names = read::headings(
                &scope(&Binding::null(&alias, CAT.tables[&t].fields.clone())),
                p,
            )?
        }
        let mut selected = vec![];
        for (id, row) in rows {
            let mut old = record(&t, id, row);
            old.alias = alias.clone();
            let mut c = outer.child();
            c.bindings.push(old.clone());
            for ctx in self
                .join_tables(&c, d.using.as_deref().unwrap_or_default())?
                .1
            {
                if self.condition(&ctx, d.selection.as_ref())? {
                    selected.push(old);
                    break;
                }
            }
        }
        for old in selected {
            self.remove(&t, &old)?;
            self.returning(&mut result, d.returning.as_deref(), &old)?;
        }
        Ok(result)
    }
}
