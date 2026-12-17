//! Evaluate registry operations directly on the current IndentiaDB revision.
//! Only changed rows are published. Shared tables are immutable across savepoints.
use crate::{Cell, Decode, Encode, Error, Record, Response, Result, plan};
use sqlparser::{ast::*, dialect::GenericDialect, parser::Parser};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, LazyLock, Mutex},
};
mod catalog;
mod eval;
mod read;
mod scalar;
mod write;
use catalog::*;
type Data = Arc<Vec<Cell>>;
type Names = Arc<Vec<String>>;
type Rows = BTreeMap<i64, Data>;
type Events = Arc<Mutex<Vec<(String, String)>>>;
fn invalid(detail: impl std::fmt::Display) -> Error {
    Error::fault("HY000", &format!("{detail}"))
}
fn name(v: impl ToString) -> String {
    v.to_string().trim_matches('"').to_ascii_lowercase()
}
fn parse(sql: &str) -> Result<Vec<Statement>> {
    Parser::parse_sql(&GenericDialect, sql).map_err(invalid)
}
fn one(sql: &str) -> Result<Statement> {
    let mut s = parse(sql)?;
    if s.len() != 1 {
        return Err(invalid("expected one statement"));
    }
    Ok(s.remove(0))
}
#[derive(Clone, Default)]
pub(crate) struct Snapshot {
    pub tables: BTreeMap<String, Arc<Rows>>,
    pub high_water: BTreeMap<String, i64>,
    pub dirty: BTreeSet<(String, i64)>,
    pub deferred: bool,
    #[cfg(feature = "test-support")]
    pub veto: bool,
}
impl Snapshot {
    pub fn rows(&self, table: &str) -> Result<&Rows> {
        self.tables
            .get(table)
            .map(AsRef::as_ref)
            .ok_or_else(|| invalid(format!("unknown table {table}")))
    }
    pub fn put(&mut self, table: &str, id: i64, row: Option<Data>) -> Result<()> {
        let last = self.high_water.entry(table.into()).or_default();
        *last = (*last).max(id);
        let rows = Arc::make_mut(
            self.tables
                .get_mut(table)
                .ok_or_else(|| invalid("unknown registry table"))?,
        );
        if let Some(data) = row {
            rows.insert(id, data);
        } else {
            rows.remove(&id);
        }
        self.dirty.insert((table.into(), id));
        Ok(())
    }
}
#[derive(Clone, Default)]
struct Relation {
    names: Names,
    rows: Vec<Data>,
    changes: u64,
}
#[derive(Clone)]
struct Binding {
    alias: String,
    names: Names,
    row: Data,
    id: Option<i64>,
}
impl Binding {
    fn null(alias: &str, names: Names) -> Self {
        Self {
            alias: alias.into(),
            row: Arc::new(vec![Cell::Null; names.len()]),
            names,
            id: None,
        }
    }
}
#[derive(Clone, Default)]
struct Context {
    bindings: Vec<Binding>,
    outer: usize,
    group: Option<Arc<Vec<Context>>>,
    rank: HashMap<String, i64>,
}
impl Context {
    fn child(&self) -> Self {
        Self {
            bindings: self.bindings.clone(),
            outer: self.bindings.len(),
            ..Default::default()
        }
    }
    fn resolve(&self, from: Option<&str>, field: &str) -> Result<Cell> {
        for b in self.bindings.iter().rev() {
            if let Some(alias) = from
                && !b.alias.eq_ignore_ascii_case(alias)
                && !CAT
                    .tables
                    .get(alias)
                    .is_some_and(|t| Arc::ptr_eq(&t.fields, &b.names))
            {
                continue;
            }
            if field.eq_ignore_ascii_case("rowid") && b.id.is_some() {
                return Ok(b.id.encode());
            }
            if let Some(i) = b.names.iter().position(|k| k.eq_ignore_ascii_case(field)) {
                return Ok(b.row[i].clone());
            }
        }
        Err(invalid(format!(
            "unknown field {}.{field}",
            from.unwrap_or("")
        )))
    }
}
pub(crate) struct Engine {
    pub state: Snapshot,
    pub stack: Vec<Snapshot>,
    functions: plan::Functions,
    events: Events,
    args: Vec<Cell>,
    ctes: HashMap<String, Relation>,
    active: Vec<String>,
    inserted: bool,
    pub replay: bool,
    pub readonly: bool,
    #[cfg(feature = "test-support")]
    pub pause: u64,
    #[cfg(feature = "test-support")]
    pub counters: HashMap<String, Arc<std::sync::atomic::AtomicUsize>>,
    #[cfg(feature = "test-support")]
    fixtures: Vec<Arc<Rule>>,
}
impl Engine {
    pub fn new(events: Events) -> Result<Self> {
        let mut functions = plan::Functions::default();
        plan::register(&mut functions, events.clone())?;
        let mut db = Self {
            state: Snapshot {
                tables: CAT
                    .tables
                    .keys()
                    .map(|n| (n.clone(), Arc::default()))
                    .collect(),
                ..Default::default()
            },
            events,
            functions,
            stack: vec![],
            args: vec![],
            ctes: HashMap::new(),
            active: vec![],
            inserted: false,
            replay: true,
            readonly: false,
            #[cfg(feature = "test-support")]
            pause: 0,
            #[cfg(feature = "test-support")]
            counters: HashMap::new(),
            #[cfg(feature = "test-support")]
            fixtures: vec![],
        };
        for stmt in &CAT.seed {
            db.statement(stmt, &Context::default())?;
        }
        db.replay = false;
        db.state.dirty.clear();
        Ok(db)
    }
    pub fn begin(&mut self) {
        self.stack.push(self.state.clone());
    }
    pub fn release(&mut self) -> Result<()> {
        self.stack.pop().ok_or(Error::InvalidSavePointStatement)?;
        Ok(())
    }
    pub fn rollback(&mut self) {
        if let Some(state) = self.stack.pop() {
            self.state = state;
        }
    }
    pub fn abort(&mut self) {
        if let Some(state) = self.stack.drain(..).next() {
            self.state = state;
        }
        self.readonly = false;
        self.state.deferred = false;
        self.state.dirty.clear();
        self.events.lock().unwrap().clear();
    }
    #[cfg(test)]
    pub fn validate(sql: &str) -> Result<()> {
        one(sql)?;
        Ok(())
    }
    #[cfg(test)]
    pub fn parameter_count(sql: &str) -> Result<usize> {
        Ok(Self::arity(&one(sql)?))
    }
    fn arity(stmt: &Statement) -> usize {
        let mut n = 0;
        let _ = visit_expressions(stmt, |e| {
            if let Expr::Value(v) = e
                && let Value::Placeholder(p) = &v.value
            {
                n = n.max(p.get(1..).unwrap_or_default().parse::<usize>().unwrap_or(0));
            }
            std::ops::ControlFlow::<()>::Continue(())
        });
        n
    }
    pub fn run(&mut self, sql: &str, args: Vec<Cell>) -> Result<Response> {
        let stmt = one(sql)?;
        let n = Self::arity(&stmt);
        if n != args.len() {
            return Err(invalid(format!(
                "expected {n} arguments, got {}",
                args.len()
            )));
        }

        let before = self.state.clone();
        let events = self.events.lock().unwrap().len();
        self.args = args;
        let result = self.statement(&stmt, &Context::default());
        self.args.clear();
        self.ctes.clear();
        self.active.clear();
        match result {
            Err(e) => {
                self.state = before;
                self.events.lock().unwrap().truncate(events);
                Err(e)
            }
            Ok(r) => {
                let names = Arc::new(
                    r.names
                        .iter()
                        .map(|s| {
                            s.split(':')
                                .next()
                                .unwrap()
                                .trim_end_matches(['!', '?'])
                                .to_string()
                        })
                        .collect::<Vec<_>>(),
                );
                Ok(Response {
                    rows: r
                        .rows
                        .into_iter()
                        .map(|row| Record {
                            names: names.clone(),
                            data: Arc::unwrap_or_clone(row),
                        })
                        .collect(),
                    changes: r.changes,
                })
            }
        }
    }
    fn statement(&mut self, s: &Statement, ctx: &Context) -> Result<Relation> {
        match s {
            Statement::Query(q) => self.query(q, ctx),
            _ if self.readonly => Err(Error::fault("25006", "read-only transaction")),
            Statement::Insert(i) => self.insert(i, ctx),
            Statement::Update(u) => self.update(u, ctx),
            Statement::Delete(d) => self.delete(d, ctx),
            _ => Err(invalid("unsupported registry operation")),
        }
    }
}
