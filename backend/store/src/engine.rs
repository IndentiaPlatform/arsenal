//! Evaluate registry operations directly on the current IndentiaDB revision.
//! Only changed rows are published. Shared tables are immutable across savepoints.
use crate::{Cell, Decode, Encode, Error, Record, Response, Result, plan};
use sqlparser::{ast::*, dialect::GenericDialect, parser::Parser};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, LazyLock, Mutex, Weak, atomic::AtomicBool},
};
mod catalog;
mod eval;
pub(crate) mod overview;
mod read;
mod rows;
mod scalar;
mod write;
use catalog::*;
#[cfg(test)]
pub(crate) use write::DIRECT_REFERENCE_CHECKS;

thread_local! {
    /// The interrupt of the statement this thread runs ([`interruptible`]).
    static INTERRUPT: std::cell::RefCell<Option<Arc<AtomicBool>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `f` with `flag` as this thread's interrupt: a statement it runs stops
/// with SQLSTATE 57014 at its next (sub)query or filtered row once `flag` is
/// set. A snapshot read runs on a blocking thread that outlives the request
/// that started it; without this an abandoned read kept its read engine and a
/// core until it finished, minutes later for a heavy correlated subquery.
pub(crate) fn interruptible<T>(flag: Arc<AtomicBool>, f: impl FnOnce() -> T) -> T {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            INTERRUPT.with(|i| *i.borrow_mut() = None);
        }
    }
    INTERRUPT.with(|i| *i.borrow_mut() = Some(flag));
    let _clear = Clear;
    f()
}

/// `Err` (SQLSTATE 57014) once this thread's statement was interrupted.
fn check_interrupt() -> Result<()> {
    let set = INTERRUPT.with(|i| {
        i.borrow()
            .as_ref()
            .is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed))
    });
    if set {
        Err(Error::fault(
            "57014",
            "canceling statement: the read was abandoned",
        ))
    } else {
        Ok(())
    }
}

type Data = Arc<Vec<Cell>>;
/// Row id per unique-key value, per key of one table, with the rows it
/// describes (see [`current`]).
type KeyMaps = (Weak<Rows>, Vec<HashMap<Vec<u8>, i64>>);
/// Row ids per equality-bound text column values, per (table, columns), with
/// the rows they describe (see [`current`]). `None` marks a column set holding
/// a non-text value, which a scan serves.
type EqIndex = HashMap<(String, Vec<usize>), (Weak<Rows>, Option<HashMap<Vec<u8>, Vec<i64>>>)>;
type Names = Arc<Vec<String>>;
pub(crate) use rows::Rows;
type Events = Arc<Mutex<Vec<(String, String)>>>;
/// Whether an index built from `seen` still describes `rows`.
///
/// The indexes outlive statements and transactions, so they must notice every
/// change to a table: engine writes, replayed revisions, imports, rollbacks
/// and savepoint restores. Each index holds a weak reference to the rows it
/// was built from. While a weak reference exists, `Arc::make_mut` moves the
/// rows to a new allocation on every write, and the old allocation cannot be
/// reused for other rows. Equal pointers therefore mean the rows are unchanged
/// since the index was built or last maintained.
fn current(seen: &Weak<Rows>, rows: &Arc<Rows>) -> bool {
    std::ptr::eq(seen.as_ptr(), Arc::as_ptr(rows))
}
fn invalid(detail: impl std::fmt::Display) -> Error {
    Error::fault("HY000", &format!("{detail}"))
}
fn name(v: impl ToString) -> String {
    v.to_string().trim_matches('"').to_ascii_lowercase()
}
// sqlparser 0.62 consumes the entire expression to the right of DISTINCT
// FROM. Keep a following boolean predicate outside the comparison. Explicit
// parentheses are represented by Nested and must be left intact.
fn split_distinct(lhs: Box<Expr>, rhs: Box<Expr>, negated: bool) -> Expr {
    if let Expr::BinaryOp {
        left,
        op: op @ (BinaryOperator::And | BinaryOperator::Or),
        right,
    } = *rhs
    {
        return Expr::BinaryOp {
            left: Box::new(split_distinct(lhs, left, negated)),
            op,
            right,
        };
    }
    if negated {
        Expr::IsNotDistinctFrom(lhs, rhs)
    } else {
        Expr::IsDistinctFrom(lhs, rhs)
    }
}
// A JSON selector binds more tightly than a filter in registry queries.
// GenericDialect gives arrows lower precedence than comparisons. Move the
// selector onto the predicate's first operand, keeping explicit Nested intact.
fn split_selector(expr: &mut Expr) {
    let Expr::BinaryOp {
        left,
        op: op @ (BinaryOperator::Arrow | BinaryOperator::LongArrow),
        right,
    } = expr
    else {
        return;
    };
    let operand = match right.as_mut() {
        Expr::BinaryOp {
            left,
            op:
                BinaryOperator::Eq
                | BinaryOperator::NotEq
                | BinaryOperator::Lt
                | BinaryOperator::LtEq
                | BinaryOperator::Gt
                | BinaryOperator::GtEq,
            ..
        }
        | Expr::IsDistinctFrom(left, _)
        | Expr::IsNotDistinctFrom(left, _)
        | Expr::IsNull(left)
        | Expr::IsNotNull(left)
        | Expr::InList { expr: left, .. }
        | Expr::InSubquery { expr: left, .. }
        | Expr::Between { expr: left, .. }
        | Expr::Like { expr: left, .. }
        | Expr::ILike { expr: left, .. } => left,
        _ => return,
    };
    **operand = Expr::BinaryOp {
        left: left.clone(),
        op: op.clone(),
        right: operand.clone(),
    };
    *expr = *right.clone();
}
fn parse(sql: &str) -> Result<Vec<Statement>> {
    let mut statements = Parser::parse_sql(&GenericDialect, sql).map_err(invalid)?;
    let _ = visit_expressions_mut(&mut statements, |expr| {
        split_selector(expr);
        if let Expr::IsDistinctFrom(lhs, rhs) | Expr::IsNotDistinctFrom(lhs, rhs) = expr
            && matches!(
                rhs.as_ref(),
                Expr::BinaryOp {
                    op: BinaryOperator::And | BinaryOperator::Or,
                    ..
                }
            )
        {
            let (a, b) = (lhs.clone(), rhs.clone());
            *expr = split_distinct(a, b, matches!(expr, Expr::IsNotDistinctFrom(..)));
        }
        std::ops::ControlFlow::<()>::Continue(())
    });
    Ok(statements)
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
    rank: HashMap<String, Cell>,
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
        // An alias hides the table name, so in `FROM t ... (SELECT ... FROM t s
        // WHERE s.id <> t.id)` the name `t` is the outer row. A table name
        // finds an aliased row only when nothing goes by that name.
        let named = |b: &&Binding| from.is_none_or(|a| b.alias.eq_ignore_ascii_case(a));
        let base = from
            .and_then(|a| CAT.tables.get(a))
            .map(|table| &table.fields);
        let aliased = |b: &&Binding| base.is_some_and(|fields| Arc::ptr_eq(fields, &b.names));
        for b in (self.bindings.iter().rev().filter(named))
            .chain(self.bindings.iter().rev().filter(aliased))
        {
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
    named: Vec<(usize, String, Snapshot, usize)>,
    functions: plan::Functions,
    events: Events,
    args: Vec<Cell>,
    /// `= ANY($n)` member sets of the running statement, by placeholder.
    members: HashMap<String, Arc<eval::MemberSet>>,
    conda_marks: BTreeSet<Vec<u8>>,
    ctes: HashMap<String, Relation>,
    keys: HashMap<String, KeyMaps>,
    eq_index: EqIndex,
    active: Vec<String>,
    inserted: bool,
    /// `now()` for the running statement. PostgreSQL fixes it, so rows written
    /// by one statement share a timestamp and their order falls to the next key.
    now: Option<Cell>,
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
    #[cfg(feature = "test-support")]
    pub(crate) fn has_equality_index(&self, table: &str, columns: &[&str]) -> bool {
        self.eq_index.iter().any(|((name, positions), (_, index))| {
            name == table
                && index.is_some()
                && columns.iter().all(|column| {
                    positions
                        .iter()
                        .any(|&i| CAT.tables[table].fields[i] == *column)
                })
        })
    }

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
            named: vec![],
            args: vec![],
            members: HashMap::new(),
            conda_marks: BTreeSet::new(),
            ctes: HashMap::new(),
            keys: HashMap::new(),
            eq_index: HashMap::new(),
            active: vec![],
            inserted: false,
            now: None,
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
        db.keys.clear();
        db.eq_index.clear();
        db.state.dirty.clear();
        Ok(db)
    }

    fn savepoint(&mut self, sql: &str) -> Result<bool> {
        let words = sql
            .trim_end_matches(';')
            .split_whitespace()
            .map(str::to_ascii_lowercase)
            .collect::<Vec<_>>();
        let parts = words.iter().map(String::as_str).collect::<Vec<_>>();
        let (restore, k) = match parts.as_slice() {
            ["savepoint", key] => {
                self.named.push((
                    self.stack.len(),
                    key.to_string(),
                    self.state.clone(),
                    self.events.lock().unwrap().len(),
                ));
                return Ok(true);
            }
            ["release", "savepoint", key] | ["release", key] => (false, key),
            ["rollback", "to", "savepoint", key] | ["rollback", "to", key] => (true, key),
            _ => return Ok(false),
        };
        let idx = self
            .named
            .iter()
            .rposition(|(depth, key, ..)| *depth == self.stack.len() && key == k)
            .ok_or(Error::InvalidSavePointStatement)?;
        if restore {
            self.state = self.named[idx].2.clone();
            self.events.lock().unwrap().truncate(self.named[idx].3);
        }
        self.named.truncate(idx + usize::from(restore));
        Ok(true)
    }
    /// Reused readers should not keep large indexes for obsolete table versions
    /// until a query happens to use that exact combination of columns again.
    pub(crate) fn read_snapshot(&mut self, state: Snapshot) {
        let matches = |table: &str, seen: &Weak<Rows>| {
            state
                .tables
                .get(table)
                .is_some_and(|rows| current(seen, rows))
        };
        self.keys.retain(|table, (seen, _)| matches(table, seen));
        self.eq_index
            .retain(|(table, _), (seen, _)| matches(table, seen));
        self.state = state;
    }

    pub fn begin(&mut self) {
        self.stack.push(self.state.clone());
    }
    pub fn release(&mut self) -> Result<()> {
        self.stack.pop().ok_or(Error::InvalidSavePointStatement)?;
        self.named.retain(|(d, ..)| *d <= self.stack.len());
        Ok(())
    }
    pub fn rollback(&mut self) {
        if let Some(state) = self.stack.pop() {
            self.named.retain(|(d, ..)| *d <= self.stack.len());
            self.state = state;
        }
    }
    pub fn abort(&mut self) {
        if let Some(state) = self.stack.drain(..).next() {
            self.state = state;
        }
        self.named.clear();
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
        stacker::maybe_grow(1536 * 1024, 8 * 1024 * 1024, || self.run_inner(sql, args))
    }
    fn run_inner(&mut self, sql: &str, args: Vec<Cell>) -> Result<Response> {
        #[cfg(feature = "test-support")]
        if sql
            .trim_start()
            .to_ascii_uppercase()
            .starts_with("CREATE TEMP TRIGGER ")
            || sql
                .trim_start()
                .to_ascii_uppercase()
                .starts_with("DROP TRIGGER ")
        {
            self.fixture(sql)?;
            return Ok(Response {
                rows: vec![],
                changes: 0,
            });
        }
        if args.is_empty() && self.savepoint(sql)? {
            return Ok(Response {
                rows: vec![],
                changes: 0,
            });
        }
        // PostgreSQL has no NUL in text. Callers rely on the refusal.
        if args
            .iter()
            .any(|v| matches!(v, Cell::Text(s) if s.contains('\0')))
        {
            return Err(Error::fault(
                "22021",
                "invalid byte sequence for encoding \"UTF8\": 0x00",
            ));
        }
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
        self.now = Some(chrono::Utc::now().encode());
        let result = self.statement(&stmt, &Context::default()).and_then(|r| {
            if self.state.deferred {
                self.verify_statement(&before)?;
                self.state.deferred = false;
            }
            Ok(r)
        });
        self.args.clear();
        self.members.clear();
        self.now = None;
        self.conda_marks.clear();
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

#[cfg(test)]
mod interrupt_tests {
    use super::*;

    #[test]
    fn reader_releases_only_obsolete_indexes() {
        let mut reader = Engine::new(Events::default()).unwrap();
        reader.build_keys("users").unwrap();
        reader.build_keys("artifacts").unwrap();
        reader.eq_rows("artifacts", vec![0], &[]).unwrap();
        assert_eq!(reader.eq_index.len(), 1);
        let mut next = reader.state.clone();
        next.put("artifacts", 1, None).unwrap();
        reader.read_snapshot(next);
        assert!(reader.keys.contains_key("users"));
        assert!(!reader.keys.contains_key("artifacts"));
        assert!(reader.eq_index.is_empty());
    }

    fn code(e: &Error) -> Option<String> {
        e.as_database_error()
            .and_then(|d| d.code())
            .map(|c| c.to_string())
    }

    /// A statement run under a set interrupt stops with 57014 instead of
    /// running to the end, and the interrupt covers only that closure.
    #[test]
    fn an_interrupted_statement_stops_with_57014() {
        let mut engine = Engine::new(Events::default()).expect("engine");
        let flag = Arc::new(AtomicBool::new(true));
        let Err(err) = interruptible(flag, || engine.run("SELECT 1", vec![])) else {
            panic!("an interrupted statement ran to the end");
        };
        assert_eq!(code(&err).as_deref(), Some("57014"));
        assert!(
            engine.run("SELECT 1", vec![]).is_ok(),
            "the next statement runs"
        );
        let unset = Arc::new(AtomicBool::new(false));
        assert!(interruptible(unset, || engine.run("SELECT 1", vec![])).is_ok());
    }
}
