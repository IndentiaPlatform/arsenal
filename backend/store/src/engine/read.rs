use super::*;
use std::ops::ControlFlow;
type Batch = (Context, Vec<Context>);
#[derive(Default)]
struct Aggregates {
    depth: usize,
    group: bool,
    windows: Vec<(String, Function, WindowSpec)>,
}
impl Visitor for Aggregates {
    type Break = ();
    fn pre_visit_query(&mut self, _: &Query) -> ControlFlow<()> {
        self.depth += 1;
        ControlFlow::Continue(())
    }
    fn post_visit_query(&mut self, _: &Query) -> ControlFlow<()> {
        self.depth -= 1;
        ControlFlow::Continue(())
    }
    fn pre_visit_expr(&mut self, e: &Expr) -> ControlFlow<()> {
        if self.depth == 0
            && let Expr::Function(f) = e
        {
            if let Some(WindowType::WindowSpec(w)) = &f.over {
                self.windows.push((f.to_string(), f.clone(), w.clone()))
            } else {
                self.group |= eval::aggregate(f)
            }
        }
        ControlFlow::Continue(())
    }
}

fn references(query: &Query, table: &str) -> bool {
    visit_relations(query, |r| {
        if name(r) == table {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
    .is_break()
}
fn by(a: &[Cell], b: &[Cell], order: &[OrderByExpr]) -> Ordering {
    for ((x, y), o) in a.iter().zip(b).zip(order) {
        let asc = o.options.asc.unwrap_or(true);
        let nulls = o.options.nulls_first.unwrap_or(!asc);
        let cmp = if x.null() || y.null() {
            if nulls {
                x.cmp_value(y)
            } else {
                y.cmp_value(x)
            }
        } else if asc {
            x.cmp_value(y)
        } else {
            y.cmp_value(x)
        };
        if cmp != Ordering::Equal {
            return cmp;
        }
    }
    Ordering::Equal
}
fn item_expr(p: &SelectItem) -> Option<&Expr> {
    match p {
        SelectItem::UnnamedExpr(e) | SelectItem::ExprWithAlias { expr: e, .. } => Some(e),
        _ => None,
    }
}
fn wildcard<'a>(c: &'a Context, p: &SelectItem) -> Result<Vec<&'a Binding>> {
    let alias = match p {
        SelectItem::QualifiedWildcard(qual, _) => {
            Some(name(qual).trim_end_matches(".*").to_string())
        }
        SelectItem::Wildcard(_) => None,
        _ => return Err(invalid("unsupported select item")),
    };
    let list = c.bindings[c.outer..]
        .iter()
        .filter(|b| alias.as_ref().is_none_or(|a| b.alias == *a))
        .collect::<Vec<_>>();
    if list.is_empty() {
        return Err(invalid(format!("missing wildcard source {p}")));
    }
    Ok(list)
}
pub(super) fn headings(c: &Context, p: &[SelectItem]) -> Result<Names> {
    let mut names = vec![];
    for item in p {
        match item {
            SelectItem::ExprWithAlias { alias, .. } => names.push(alias.value.clone()),
            SelectItem::UnnamedExpr(Expr::Identifier(k)) => names.push(k.value.clone()),
            SelectItem::UnnamedExpr(Expr::CompoundIdentifier(ids)) => {
                names.push(ids.last().unwrap().value.clone())
            }
            SelectItem::UnnamedExpr(e) => names.push(e.to_string()),
            _ => {
                for b in wildcard(c, item)? {
                    names.extend(b.names.iter().cloned())
                }
            }
        }
    }
    Ok(Arc::new(names))
}
/// The table function that yields one row per array element.
const ELEMENTS: &str = "jsonb_array_elements";
/// A function that returns one unnamed column takes the table alias as the
/// column's name: `unnest(xs) p` is read as `p`.
fn name_element(rel: &mut Relation, alias: Option<&TableAlias>) {
    if let Some(alias) = alias.filter(|a| a.columns.is_empty()) {
        rel.names = Arc::new(vec![name(&alias.name)]);
    }
}
fn rename(rel: &mut Relation, alias: &TableAlias) -> Result<()> {
    if !alias.columns.is_empty() {
        if alias.columns.len() != rel.names.len() {
            return Err(invalid("alias arity"));
        }
        rel.names = Arc::new(
            alias
                .columns
                .iter()
                .map(|col| col.name.value.clone())
                .collect(),
        );
    }
    Ok(())
}
pub(super) fn tuple_key(v: &[Cell]) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(invalid)
}
fn unique(rows: &mut Vec<Data>) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut result = vec![];
    for row in rows.drain(..) {
        if seen.insert(tuple_key(&row)?) {
            result.push(row)
        }
    }
    *rows = result;
    Ok(())
}
impl Engine {
    pub(super) fn query(&mut self, q: &Query, outer: &Context) -> Result<Relation> {
        check_interrupt()?;
        let mut prior = vec![];
        if let Some(with) = &q.with {
            for c in &with.cte_tables {
                let k = name(&c.alias.name);
                prior.push((k.clone(), self.ctes.remove(&k)));
                let value = if with.recursive
                    && references(&c.query, &k)
                    && let SetExpr::SetOperation {
                        left,
                        right,
                        op: SetOperator::Union,
                        set_quantifier,
                        ..
                    } = c.query.body.as_ref()
                {
                    let mut value = self.set(left, outer, &[])?;
                    rename(&mut value, &c.alias)?;
                    let mut frontier = value.clone();
                    for _ in 0..65536 {
                        if frontier.rows.is_empty() {
                            break;
                        }
                        self.ctes.insert(k.clone(), frontier);
                        frontier = self.set(right, outer, &[])?;
                        rename(&mut frontier, &c.alias)?;
                        // The non-recursive term names the columns.
                        if frontier.names.len() != value.names.len() {
                            return Err(invalid("recursive term arity"));
                        }
                        frontier.names = value.names.clone();
                        if *set_quantifier != SetQuantifier::All {
                            unique(&mut frontier.rows)?;
                            frontier.rows.retain(|row| !value.rows.contains(row));
                        }
                        value.rows.extend(frontier.rows.iter().cloned());
                    }
                    if !frontier.rows.is_empty() {
                        return Err(invalid("registry traversal depth exceeded"));
                    }
                    value
                } else {
                    let mut rel = self.query(&c.query, outer)?;
                    rename(&mut rel, &c.alias)?;
                    rel
                };
                self.ctes.insert(k, value);
            }
        }
        let order = match q.order_by.as_ref().map(|o| &o.kind) {
            Some(OrderByKind::Expressions(es)) => es.as_slice(),
            None => &[],
            _ => return Err(invalid("order by all")),
        };
        let mut result = self.set(&q.body, outer, order)?;
        if let Some(limit) = &q.limit_clause {
            let LimitClause::LimitOffset { limit, offset, .. } = limit else {
                return Err(invalid("unsupported limit"));
            };
            let offset = offset
                .as_ref()
                .map(|o| self.eval(outer, &o.value))
                .transpose()?
                .filter(|v| !v.null())
                .map(|v| usize::decode(&v))
                .transpose()?
                .unwrap_or(0);
            let count = limit
                .as_ref()
                .map(|e| self.eval(outer, e))
                .transpose()?
                .filter(|x| !x.null())
                .map(|x| usize::decode(&x))
                .transpose()?
                .unwrap_or(usize::MAX);
            result.rows = result.rows.into_iter().skip(offset).take(count).collect();
        }
        for (k, v) in prior.into_iter().rev() {
            if let Some(v) = v {
                self.ctes.insert(k, v);
            } else {
                self.ctes.remove(&k);
            }
        }
        Ok(result)
    }
    fn set(&mut self, set: &SetExpr, c: &Context, order: &[OrderByExpr]) -> Result<Relation> {
        match set {
            SetExpr::Query(q) => self.query(q, c),
            SetExpr::Select(s) => self.select(s, c, order),
            SetExpr::Values(v) => {
                let mut result = Relation::default();
                for r in &v.rows {
                    let data = self.values(c, &r.content)?;
                    if result.names.is_empty() {
                        result.names =
                            Arc::new((1..=data.len()).map(|i| format!("column{i}")).collect())
                    }
                    result.rows.push(Arc::new(data))
                }
                Ok(result)
            }
            SetExpr::Insert(s) | SetExpr::Update(s) | SetExpr::Delete(s) => self.statement(s, c),
            SetExpr::SetOperation {
                left,
                right,
                op,
                set_quantifier,
            } => {
                let mut a = self.set(left, c, &[])?;
                let mut b = self.set(right, c, &[])?;
                match op {
                    SetOperator::Union => a.rows.append(&mut b.rows),
                    SetOperator::Except => a.rows.retain(|r| !b.rows.contains(r)),
                    SetOperator::Intersect => a.rows.retain(|r| b.rows.contains(r)),
                    _ => return Err(invalid("set operator")),
                }
                if *set_quantifier != SetQuantifier::All {
                    unique(&mut a.rows)?
                }
                if !order.is_empty() {
                    let mut pairs = vec![];
                    for row in a.rows {
                        let mut current = c.child();
                        current.bindings.push(Binding {
                            alias: String::new(),
                            names: a.names.clone(),
                            row: row.clone(),
                            id: None,
                        });
                        pairs.push((self.order_keys(&current, order, Some(&row))?, row));
                    }
                    pairs.sort_by(|x, y| by(&x.0, &y.0, order));
                    a.rows = pairs.into_iter().map(|p| p.1).collect();
                }
                Ok(a)
            }
            _ => Err(invalid("unsupported set expression")),
        }
    }
    fn source(
        &mut self,
        src: &TableFactor,
        c: &Context,
        condition: Option<&Expr>,
    ) -> Result<Batch> {
        let mut ids = vec![];
        let (base, alias, mut r) = match src {
            TableFactor::NestedJoin {
                table_with_joins, ..
            } => return self.join((c.clone(), vec![c.clone()]), table_with_joins, None),
            TableFactor::Derived {
                subquery, alias, ..
            } => ("".into(), alias, self.query(subquery, c)?),
            TableFactor::Table {
                name: object,
                args,
                alias,
                ..
            } => {
                let key = name(object);
                let rel = if let Some(args) = args {
                    let Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(expr))) = args.args.first()
                    else {
                        return Err(invalid("table argument"));
                    };
                    let value = self.eval(c, expr)?;
                    let mut rel = self.table_fn(&key, value)?;
                    if key == ELEMENTS {
                        name_element(&mut rel, alias.as_ref());
                    }
                    rel
                } else if let Some(v) = self.ctes.get(&key) {
                    v.clone()
                } else if key == "registry_catalog" {
                    CAT.metadata.clone()
                } else if let Some(q) = CAT.views.get(&key) {
                    self.query(q, &Context::default())?
                } else {
                    if let Some(expr) = condition
                        && let Some(matches) = self.lookup(
                            &key,
                            &alias
                                .as_ref()
                                .map_or_else(|| key.clone(), |a| name(&a.name)),
                            expr,
                            c,
                        )?
                    {
                        ids = matches;
                        let rows = self.state.rows(&key)?;
                        Relation {
                            names: CAT.tables[&key].fields.clone(),
                            rows: ids.iter().map(|id| rows[id].clone()).collect(),
                            changes: 0,
                        }
                    } else {
                        let rows = self.state.rows(&key)?;
                        ids.extend(rows.keys().copied());
                        Relation {
                            names: CAT.tables[&key].fields.clone(),
                            rows: rows.values().cloned().collect(),
                            changes: 0,
                        }
                    }
                };
                (key, alias, rel)
            }
            TableFactor::UNNEST {
                array_exprs,
                alias,
                with_offset: false,
                with_ordinality: false,
                ..
            } if array_exprs.len() == 1 => {
                let value = self.eval(c, &array_exprs[0])?;
                let mut elements = self.table_fn(ELEMENTS, value)?;
                name_element(&mut elements, alias.as_ref());
                ("unnest".into(), alias, elements)
            }
            _ => return Err(invalid(format!("unsupported relation {src}"))),
        };
        if let Some(a) = alias {
            rename(&mut r, a)?
        }
        let alias = alias.as_ref().map_or(base, |a| name(&a.name));
        let mut shape = c.clone();
        shape.bindings.push(Binding::null(&alias, r.names.clone()));
        let rows = r
            .rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                let mut ctx = c.clone();
                ctx.bindings.push(Binding {
                    alias: alias.clone(),
                    names: r.names.clone(),
                    row,
                    id: ids.get(i).copied(),
                });
                ctx
            })
            .collect();
        Ok((shape, rows))
    }
    fn table_fn(&self, k: &str, v: Cell) -> Result<Relation> {
        let mut rows = vec![];
        let fields = match k {
            "json_each" => {
                let j = scalar::json_value(&v)?;
                match j {
                    serde_json::Value::Object(map) => {
                        for (k, v) in map {
                            rows.push(vec![k.encode(), scalar::json_cell(&v)])
                        }
                    }
                    serde_json::Value::Array(a) => {
                        for (i, v) in a.iter().enumerate() {
                            rows.push(vec![i.encode(), scalar::json_cell(v)])
                        }
                    }
                    _ if !v.null() => rows.push(vec![Cell::Null, scalar::json_cell(&j)]),
                    _ => {}
                }
                vec!["key", "value"]
            }
            ELEMENTS => {
                match scalar::json_value(&v)? {
                    serde_json::Value::Array(a) => {
                        rows.extend(a.iter().map(|v| vec![scalar::json_cell(v)]))
                    }
                    _ if v.null() => {}
                    _ => return Err(invalid("cannot extract elements from a scalar or object")),
                }
                vec!["value"]
            }
            "registry_columns" => {
                if !v.null()
                    && let Some(t) = CAT.tables.get(&v.text()?)
                {
                    for field in t.fields.iter() {
                        let pk = t
                            .keys
                            .iter()
                            .find(|k| k.primary)
                            .and_then(|k| k.columns.iter().position(|e| name(e) == *field))
                            .map_or(0, |i| i + 1);
                        rows.push(vec![field.encode(), pk.encode()])
                    }
                }
                vec!["name", "pk"]
            }
            "registry_references" => {
                if !v.null()
                    && let Some(t) = CAT.tables.get(&v.text()?)
                {
                    for (i, key) in t.refs.iter().enumerate() {
                        for (j, f) in key.columns.iter().enumerate() {
                            rows.push(vec![
                                i.encode(),
                                j.encode(),
                                f.value.encode(),
                                name(&key.foreign_table).encode(),
                            ])
                        }
                    }
                }
                vec!["id", "seq", "from", "table"]
            }
            _ => return Err(invalid(format!("unknown table function {k}"))),
        };
        Ok(Relation {
            names: Arc::new(fields.into_iter().map(String::from).collect()),
            rows: rows.into_iter().map(Arc::new).collect(),
            changes: 0,
        })
    }
    fn join(
        &mut self,
        mut batch: Batch,
        table: &TableWithJoins,
        filter: Option<&Expr>,
    ) -> Result<Batch> {
        // With joins, the WHERE terms that name no other relation of this
        // FROM clause still narrow the first relation's scan.
        let first_terms = if table.joins.is_empty() {
            None
        } else {
            filter.and_then(|f| first_relation_terms(f, table))
        };
        for (src, op) in std::iter::once((&table.relation, None)).chain(
            table
                .joins
                .iter()
                .map(|j| (&j.relation, Some(&j.join_operator))),
        ) {
            use JoinOperator::*;
            let left = matches!(op, Some(Left(_) | LeftOuter(_)));
            let constraint = match op {
                Some(Join(c) | Inner(c) | Left(c) | LeftOuter(c) | CrossJoin(c)) => Some(c),
                None => None,
                _ => return Err(invalid("unsupported join")),
            };
            if let Some(JoinConstraint::On(on)) = constraint
                && batch.1.len() > 1
                && let Some(joined) = self.hash_join(&batch, src, on, left)?
            {
                batch = joined;
                continue;
            }
            let mut result = vec![];
            let mut shape = None;
            for ctx in batch.1 {
                let (empty, candidates) = self.source(
                    src,
                    &ctx,
                    match constraint {
                        Some(JoinConstraint::On(e)) => Some(e),
                        None if table.joins.is_empty() => filter,
                        None => first_terms.as_ref(),
                        _ => None,
                    },
                )?;
                let mut found = false;
                for row in candidates {
                    let ok = match constraint {
                        Some(JoinConstraint::On(e)) => self.eval(&row, e)?.truth(),
                        Some(JoinConstraint::Using(keys)) => {
                            let mut ok = true;
                            for key in keys {
                                let k = name(key);
                                ok &= ctx.resolve(None, &k)?.same(&row.resolve(None, &k)?)
                            }
                            ok
                        }
                        None | Some(JoinConstraint::None) => true,
                        _ => return Err(invalid("unsupported join condition")),
                    };
                    if ok {
                        found = true;
                        result.push(row)
                    }
                }
                if !found && left {
                    result.push(empty.clone())
                }
                if shape.is_none() {
                    shape = Some(empty)
                }
            }
            let shape = if let Some(s) = shape {
                s
            } else {
                self.source(src, &batch.0, None)?.0
            };
            batch = (shape, result)
        }
        Ok(batch)
    }
    /// `JOIN src ON on` where `src` is a CTE, a view, the catalog or a derived
    /// table without LATERAL: rows that do not depend on the left row, which
    /// the loop still reads (or computes) again for every left row. Read them
    /// once, put them in a hash table by the joined side of the `=` terms of
    /// `on` ([`hash_terms`]), and evaluate the whole of `on` for each left
    /// row only on the rows that share its key. A pair the key rules out fails
    /// an `=` term and so cannot join; the result is the nested loop's, rows
    /// and order. None when `on` has no such term or a joined row's key does
    /// not evaluate, so the caller loops over every pair as before.
    fn hash_join(
        &mut self,
        batch: &Batch,
        src: &TableFactor,
        on: &Expr,
        left: bool,
    ) -> Result<Option<Batch>> {
        let alias = match src {
            TableFactor::Table {
                name: object,
                args: None,
                alias,
                ..
            } => {
                let key = name(object);
                // The relations `source` reads whole; a base table is probed
                // through its indexes per left row instead.
                if !(self.ctes.contains_key(&key)
                    || key == "registry_catalog"
                    || CAT.views.contains_key(&key))
                {
                    return Ok(None);
                }
                alias.as_ref().map_or(key, |a| name(&a.name))
            }
            // Without LATERAL a derived table cannot read the left row, so one
            // evaluation serves every left row.
            TableFactor::Derived {
                lateral: false,
                alias: Some(a),
                ..
            } => name(&a.name),
            _ => return Ok(None),
        };
        let terms = hash_terms(on, &alias);
        if terms.is_empty() {
            return Ok(None);
        }
        let (shape, rows) = self.source(src, &batch.0, None)?;
        let mut table: HashMap<Vec<JoinKey>, Vec<usize>> = HashMap::new();
        let mut joined = Vec::with_capacity(rows.len());
        for mut row in rows {
            let mut keys = Vec::with_capacity(terms.len());
            for (_, side) in &terms {
                let Ok(v) = self.eval(&row, side) else {
                    return Ok(None);
                };
                if scalar::literal(&v) {
                    return Ok(None);
                }
                keys.push(JoinKey::of(v));
            }
            // A null key equals nothing: the row joins no left row by key.
            if let Some(keys) = keys.into_iter().collect::<Option<Vec<_>>>() {
                table.entry(keys).or_default().push(joined.len());
            }
            joined.push(row.bindings.pop().ok_or_else(|| invalid("joined row"))?);
        }
        let null = shape
            .bindings
            .last()
            .ok_or_else(|| invalid("joined row"))?
            .clone();
        let every: Vec<usize> = (0..joined.len()).collect();
        let mut result = vec![];
        for ctx in &batch.1 {
            let mut keys = Some(Vec::with_capacity(terms.len()));
            let mut all = false;
            for (side, _) in &terms {
                match self.eval(ctx, side) {
                    Ok(v) if !scalar::literal(&v) => {
                        keys = keys.and_then(|mut k: Vec<JoinKey>| {
                            k.push(JoinKey::of(v)?);
                            Some(k)
                        })
                    }
                    // Evaluate `on` on every row: an error surfaces as in the loop,
                    // and an array literal equals the list it stands for.
                    _ => {
                        all = true;
                        break;
                    }
                }
            }
            let candidates = if all {
                every.as_slice()
            } else {
                keys.and_then(|k| table.get(&k))
                    .map_or(&[][..], Vec::as_slice)
            };
            let mut found = false;
            for &i in candidates {
                let mut row = ctx.clone();
                row.bindings.push(joined[i].clone());
                if self.eval(&row, on)?.truth() {
                    found = true;
                    result.push(row)
                }
            }
            if !found && left {
                let mut row = ctx.clone();
                row.bindings.push(null.clone());
                result.push(row)
            }
        }
        // The loop's shape: the first left row, the joined relation null.
        let shape = match batch.1.first() {
            Some(ctx) => {
                let mut s = ctx.clone();
                s.bindings.push(null);
                s
            }
            None => shape,
        };
        Ok(Some((shape, result)))
    }
    pub(super) fn join_tables(&mut self, c: &Context, tables: &[TableWithJoins]) -> Result<Batch> {
        let mut b = (c.clone(), vec![c.clone()]);
        for t in tables {
            b = self.join(b, t, None)?
        }
        Ok(b)
    }
    pub(super) fn project(&mut self, c: &Context, p: &[SelectItem]) -> Result<Data> {
        let mut values = vec![];
        for item in p {
            if let Some(e) = item_expr(item) {
                values.push(self.eval(c, e)?)
            } else {
                for b in wildcard(c, item)? {
                    values.extend(b.row.iter().cloned())
                }
            }
        }
        Ok(Arc::new(values))
    }
    fn order_keys(
        &mut self,
        c: &Context,
        order: &[OrderByExpr],
        row: Option<&Data>,
    ) -> Result<Vec<Cell>> {
        order
            .iter()
            .map(|o| {
                if let Some(row) = row
                    && let Expr::Value(v) = &o.expr
                    && let Value::Number(n, _) = &v.value
                    && let Ok(i) = n.parse::<usize>()
                {
                    return row
                        .get(i.wrapping_sub(1))
                        .cloned()
                        .ok_or_else(|| invalid("order column"));
                }
                self.eval(c, &o.expr)
            })
            .collect()
    }
    fn select(&mut self, s: &Select, outer: &Context, order: &[OrderByExpr]) -> Result<Relation> {
        // System statistics count entire tables. Avoid a context per download.
        if let [src] = s.from.as_slice()
            && let TableFactor::Table {
                name: object,
                args: None,
                alias: None,
                ..
            } = &src.relation
            && src.joins.is_empty()
            && s.selection.is_none()
            && s.having.is_none()
            && order.is_empty()
            && matches!(&s.group_by, GroupByExpr::Expressions(groups, _) if groups.is_empty())
            && let [item] = s.projection.as_slice()
            && let Some(Expr::Function(f)) = item_expr(item)
            && name(&f.name) == "count"
            && f.filter.is_none()
            && f.over.is_none()
            && let FunctionArguments::List(args) = &f.args
            && args.duplicate_treatment.is_none()
            && args.clauses.is_empty()
            && matches!(
                args.args.as_slice(),
                [FunctionArg::Unnamed(FunctionArgExpr::Wildcard)]
            )
            && !self.ctes.contains_key(&name(object))
            && let Some(rows) = self.state.tables.get(&name(object))
        {
            return Ok(Relation {
                names: headings(outer, &s.projection)?,
                rows: vec![Arc::new(vec![Cell::Integer(rows.len() as i64)])],
                changes: 0,
            });
        }
        let (shape, rows) = if let [src] = s.from.as_slice() {
            self.join(
                (outer.child(), vec![outer.child()]),
                src,
                s.selection.as_ref(),
            )?
        } else {
            self.join_tables(&outer.child(), &s.from)?
        };
        let names = headings(&shape, &s.projection)?;
        let mut filtered = vec![];
        for c in rows {
            check_interrupt()?;
            if self.condition(&c, s.selection.as_ref())? {
                filtered.push(c)
            }
        }
        let mut ag = Aggregates::default();
        let _ = s.projection.visit(&mut ag);
        let GroupByExpr::Expressions(groups, _) = &s.group_by else {
            return Err(invalid("group by all"));
        };
        if ag.group || !groups.is_empty() || s.having.is_some() {
            let mut buckets: BTreeMap<Vec<u8>, Vec<Context>> = BTreeMap::new();
            if groups.is_empty() {
                buckets.insert(tuple_key(&[])?, vec![]);
            }
            for c in filtered {
                let mut key = vec![];
                for g in groups {
                    let expr = match g {
                        Expr::Value(v) => v
                            .to_string()
                            .parse::<usize>()
                            .ok()
                            .and_then(|n| s.projection.get(n.wrapping_sub(1)))
                            .and_then(item_expr)
                            .unwrap_or(g),
                        Expr::Identifier(id) => s
                            .projection
                            .iter()
                            .find_map(|p| {
                                if let SelectItem::ExprWithAlias { alias, expr } = p
                                    && alias.value == id.value
                                {
                                    Some(expr)
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(g),
                        _ => g,
                    };
                    key.push(self.eval(&c, expr)?);
                }
                buckets.entry(tuple_key(&key)?).or_default().push(c)
            }
            filtered = vec![];
            for rows in buckets.into_values() {
                let mut c = rows.first().unwrap_or(&shape).clone();
                c.group = Some(Arc::new(rows));
                if self.condition(&c, s.having.as_ref())? {
                    filtered.push(c)
                }
            }
        }
        for (label, f, spec) in ag.windows {
            self.window(&mut filtered, &label, &f, &spec)?
        }
        let mut result = vec![];
        for mut c in filtered {
            let row = self.project(&c, &s.projection)?;
            let key = if order.is_empty() {
                vec![]
            } else {
                c.bindings.push(Binding {
                    alias: "".into(),
                    names: names.clone(),
                    row: row.clone(),
                    id: None,
                });
                self.order_keys(&c, order, Some(&row))?
            };
            result.push((key, row));
        }
        if !order.is_empty() {
            result.sort_by(|x, y| by(&x.0, &y.0, order))
        }
        let mut rows = result.into_iter().map(|r| r.1).collect();
        if s.distinct.is_some() {
            unique(&mut rows)?
        }
        Ok(Relation {
            names,
            rows,
            changes: 0,
        })
    }
    /// Evaluate one window function over `rows`, storing each row's value
    /// under `label`. Ranking functions number the ordered partition;
    /// aggregates use SQL's default frame: the whole partition without
    /// ORDER BY, else every row up to and including the current row's peers.
    fn window(
        &mut self,
        rows: &mut [Context],
        label: &str,
        f: &Function,
        spec: &WindowSpec,
    ) -> Result<()> {
        if spec.window_frame.is_some() {
            return Err(invalid(format!("unsupported window frame in {f}")));
        }
        let key = name(&f.name);
        let input = eval::args(f)?;
        let ranking = matches!(key.as_str(), "row_number" | "rank" | "dense_rank");
        if !ranking && !eval::aggregate(f) {
            return Err(invalid(format!("unsupported window function {f}")));
        }
        let mut buckets = BTreeMap::new();
        for (i, c) in rows.iter().enumerate() {
            let key = tuple_key(&self.values(c, &spec.partition_by)?)?;
            buckets
                .entry(key)
                .or_insert_with(Vec::new)
                .push((i, self.order_keys(c, &spec.order_by, None)?));
        }
        for mut bucket in buckets.into_values() {
            bucket.sort_by(|a, b| by(&a.1, &b.1, &spec.order_by));
            // Index one past the last peer of each row (rows whose ORDER BY
            // keys compare equal share a frame end and a rank).
            let mut ends = vec![bucket.len(); bucket.len()];
            let mut starts = vec![0; bucket.len()];
            let mut dense = vec![1; bucket.len()];
            let mut start = 0;
            for n in 1..=bucket.len() {
                if n == bucket.len()
                    || by(&bucket[n - 1].1, &bucket[n].1, &spec.order_by) != Ordering::Equal
                {
                    let level = if start == 0 { 1 } else { dense[start - 1] + 1 };
                    for m in start..n {
                        ends[m] = n;
                        starts[m] = start;
                        dense[m] = level;
                    }
                    start = n;
                }
            }
            let members: Vec<Context> = bucket.iter().map(|(i, _)| rows[*i].clone()).collect();
            let mut cache: Option<(usize, Cell)> = None;
            for (n, (i, _)) in bucket.iter().enumerate() {
                let value = match key.as_str() {
                    "row_number" => ((n + 1) as i64).encode(),
                    "rank" => ((starts[n] + 1) as i64).encode(),
                    "dense_rank" => (dense[n] as i64).encode(),
                    _ => {
                        let end = if spec.order_by.is_empty() {
                            members.len()
                        } else {
                            ends[n]
                        };
                        match &cache {
                            Some((e, v)) if *e == end => v.clone(),
                            _ => {
                                let frame = Context {
                                    group: Some(Arc::new(members[..end].to_vec())),
                                    ..rows[*i].clone()
                                };
                                let v = self.aggregate(&frame, f, &key, &input)?;
                                cache = Some((end, v.clone()));
                                v
                            }
                        }
                    }
                };
                rows[*i].rank.insert(label.to_owned(), value);
            }
        }
        Ok(())
    }
    pub(super) fn aggregate(
        &mut self,
        c: &Context,
        f: &Function,
        key: &str,
        input: &[&Expr],
    ) -> Result<Cell> {
        let group = c
            .group
            .as_ref()
            .ok_or_else(|| invalid("aggregate without group"))?;
        let FunctionArguments::List(args) = &f.args else {
            return Err(invalid("aggregate arguments"));
        };
        let order = args
            .clauses
            .iter()
            .find_map(|cl| match cl {
                FunctionArgumentClause::OrderBy(order) => Some(order.as_slice()),
                _ => None,
            })
            .unwrap_or_default();
        let mut pairs = vec![];
        let mut seen = BTreeSet::new();
        for row in group.iter() {
            if !self.condition(row, f.filter.as_deref())? {
                continue;
            }
            let values = input
                .iter()
                .map(|e| self.eval(row, e))
                .collect::<Result<Vec<_>>>()?;
            if matches!(args.duplicate_treatment, Some(DuplicateTreatment::Distinct))
                && !seen.insert(tuple_key(&values)?)
            {
                continue;
            }
            if !key.starts_with("json_") && values.first().is_some_and(Cell::null) {
                continue;
            }
            pairs.push((self.order_keys(row, order, None)?, values))
        }
        if !order.is_empty() {
            pairs.sort_by(|x, y| by(&x.0, &y.0, order))
        }
        if key == "count" {
            return Ok(pairs.len().encode());
        }
        if key == "json_group_array" {
            return Ok(serde_json::Value::Array(
                pairs
                    .iter()
                    .map(|p| scalar::arg(&p.1[0], input[0]))
                    .collect::<Result<_>>()?,
            )
            .to_string()
            .encode());
        }
        if key == "json_group_object" {
            let mut obj = serde_json::Map::new();
            for (_, v) in pairs {
                obj.insert(v[0].text()?, scalar::arg(&v[1], input[1])?);
            }
            return Ok(serde_json::Value::Object(obj).to_string().encode());
        }
        if pairs.is_empty() {
            return Ok(Cell::Null);
        }
        let mut sum = if matches!(key, "min" | "max") {
            pairs[0].1[0].clone()
        } else {
            0.encode()
        };
        for (_, row) in &pairs {
            let v = &row[0];
            match key {
                "max" | "min" => {
                    if v.cmp_value(&sum)
                        == if key == "max" {
                            Ordering::Greater
                        } else {
                            Ordering::Less
                        }
                    {
                        sum = v.clone()
                    }
                }
                "sum" | "avg" => sum = eval::binary(sum, &BinaryOperator::Plus, v.clone())?,
                _ => return Err(invalid("aggregate")),
            }
        }

        if key == "avg" {
            sum = (sum.number()? / pairs.len() as f64).encode()
        }
        Ok(sum)
    }
}

/// A column the filter binds by equality: the expression it must equal, and a
/// text literal the filter concatenates in front of it (`'p' || a.col = e`).
struct Probe<'a> {
    expr: &'a Expr,
    prefix: Option<&'a str>,
}

/// `alias.col`, or `'literal' || alias.col` with the literal returned.
fn column_side<'a>(e: &'a Expr, alias: &str, col: &str) -> Option<Option<&'a str>> {
    match e {
        Expr::Nested(e) => column_side(e, alias, col),
        // A bare name resolves to the innermost binding that has the column.
        // Callers pass only filters where that binding is this relation: the
        // WHERE of a sole relation, the ON of a joined one, an UPDATE or
        // DELETE without joined tables. `col` is one of its columns.
        Expr::Identifier(id) => id.value.eq_ignore_ascii_case(col).then_some(None),
        Expr::CompoundIdentifier(ids) => (ids.len() == 2
            && ids[0].value.eq_ignore_ascii_case(alias)
            && ids[1].value.eq_ignore_ascii_case(col))
        .then_some(None),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::StringConcat,
            right,
        } => match (left.as_ref(), column_side(right, alias, col)) {
            (Expr::Value(v), Some(None)) => match &v.value {
                Value::SingleQuotedString(p) => Some(Some(p.as_str())),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// Functions whose result depends only on their arguments, so a probe value
/// computed once equals what the predicate computes for every row.
const DETERMINISTIC: &[&str] = &[
    "substr", "lower", "upper", "trim", "ltrim", "rtrim", "replace", "coalesce", "ifnull",
];

/// The alias (or table name) a FROM relation is referred to by.
fn relation_alias(f: &TableFactor) -> Option<String> {
    match f {
        TableFactor::Table {
            name: object,
            alias,
            ..
        } => Some(
            alias
                .as_ref()
                .map_or_else(|| name(object), |a| name(&a.name)),
        ),
        TableFactor::Derived { alias, .. } | TableFactor::NestedJoin { alias, .. } => {
            alias.as_ref().map(|a| name(&a.name))
        }
        _ => None,
    }
}

/// The terms of `e` joined by AND (through parentheses), in order.
fn and_terms<'a>(e: &'a Expr, out: &mut Vec<&'a Expr>) {
    match e {
        Expr::BinaryOp {
            left,
            op: BinaryOperator::And,
            right,
        } => {
            and_terms(left, out);
            and_terms(right, out);
        }
        Expr::Nested(inner) => and_terms(inner, out),
        _ => out.push(e),
    }
}

/// What a hash join keys a value on. Two values that `=` holds between
/// always share a key: text by its bytes, a number by the `f64` it compares
/// as (`1 = 1.0`), a blob by its bytes; text never equals a number or a blob.
/// Values that are not equal may still share one (two integers beyond 2^53
/// that round to one `f64`), so a key only picks the candidates: the join
/// still evaluates its whole ON condition on each. `NULL` equals nothing and
/// has no key.
#[derive(Hash, PartialEq, Eq)]
enum JoinKey {
    Text(String),
    Number(u64),
    Blob(Vec<u8>),
}
impl JoinKey {
    fn of(v: Cell) -> Option<Self> {
        match v {
            Cell::Null => None,
            Cell::Text(s) => Some(Self::Text(s)),
            Cell::Integer(i) => Some(Self::Number((i as f64).to_bits())),
            Cell::Real(r) => Some(Self::Number(r.to_bits())),
            Cell::Blob(b) => Some(Self::Blob(b)),
        }
    }
}

/// The `=` terms of a join's ON condition that a hash join keys on, as (left
/// side, joined side): the joined side reads columns of `alias` and nothing
/// else, the other side none of them, both deterministically ([`fixed`]).
/// Top-level AND terms only: a term under OR or NOT need not hold for a pair
/// to join.
fn hash_terms<'a>(on: &'a Expr, alias: &str) -> Vec<(&'a Expr, &'a Expr)> {
    let joined = |e: &Expr| {
        fixed(e, &|q| q.eq_ignore_ascii_case(alias))
            && visit_expressions(e, |x| match x {
                Expr::CompoundIdentifier(ids) if ids[0].value.eq_ignore_ascii_case(alias) => {
                    ControlFlow::Break(())
                }
                _ => ControlFlow::Continue(()),
            })
            .is_break()
    };
    let mut terms = vec![];
    and_terms(on, &mut terms);
    terms
        .into_iter()
        .filter_map(|term| {
            let Expr::BinaryOp {
                left,
                op: BinaryOperator::Eq,
                right,
            } = term
            else {
                return None;
            };
            [(left, right), (right, left)]
                .into_iter()
                .find(|(l, j)| bound(l, alias) && joined(j))
                .map(|(l, j)| (&**l, &**j))
        })
        .collect()
}

/// The AND-terms of a WHERE clause that mention no relation of `table`
/// other than its first one, joined back with AND. They only narrow the first
/// relation's scan through [`Engine::lookup`]: the whole WHERE clause is still
/// evaluated on every joined row. A term naming another relation of the same
/// FROM clause is left out, since that relation is not bound while the first
/// one is scanned and an outer relation of the same name must not stand in.
fn first_relation_terms(filter: &Expr, table: &TableWithJoins) -> Option<Expr> {
    let first = relation_alias(&table.relation)?;
    let others: Vec<String> = table
        .joins
        .iter()
        .map(|j| relation_alias(&j.relation))
        .collect::<Option<_>>()?;
    let mut terms = vec![];
    and_terms(filter, &mut terms);
    terms
        .into_iter()
        .filter(|term| {
            visit_expressions(*term, |e| match e {
                Expr::CompoundIdentifier(ids)
                    if ids.len() == 2
                        && !ids[0].value.eq_ignore_ascii_case(&first)
                        && others.iter().any(|o| ids[0].value.eq_ignore_ascii_case(o)) =>
                {
                    ControlFlow::Break(())
                }
                // In the joined row a bare name resolves to the last relation
                // that has the column, which need not be the first one.
                Expr::Identifier(_) => ControlFlow::Break(()),
                _ => ControlFlow::Continue(()),
            })
            .is_continue()
        })
        .cloned()
        .reduce(|left, right| Expr::BinaryOp {
            left: Box::new(left),
            op: BinaryOperator::And,
            right: Box::new(right),
        })
}

/// Whether `e` is fixed while the relation `alias` is scanned: literals,
/// other relations' columns, and deterministic functions of those.
fn bound(e: &Expr, alias: &str) -> bool {
    fixed(e, &|q| !q.eq_ignore_ascii_case(alias))
}

/// Whether `e` is a deterministic function of literals and of `rel.col`
/// columns whose relation `reads` accepts, so it has one value per value of
/// those columns. A bare column name is not: it may resolve to any relation.
fn fixed(e: &Expr, reads: &dyn Fn(&str) -> bool) -> bool {
    match e {
        Expr::Value(_) => true,
        Expr::CompoundIdentifier(ids) => ids.len() == 2 && reads(&ids[0].value),
        Expr::Nested(e) => fixed(e, reads),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::StringConcat,
            right,
        } => fixed(left, reads) && fixed(right, reads),
        // Deterministic in fixed inputs: `SUBSTRING($2 FROM 8)` (lowered
        // to `substr(?2,8)`), casts, and plain text functions.
        Expr::Function(f) if f.over.is_none() && f.filter.is_none() => {
            DETERMINISTIC.contains(&name(&f.name).to_ascii_lowercase().as_str())
                && super::eval::args(f).is_ok_and(|a| a.iter().all(|e| fixed(e, reads)))
        }
        Expr::Cast { expr, .. } => fixed(expr, reads),
        Expr::Substring {
            expr,
            substring_from,
            substring_for,
            ..
        } => {
            fixed(expr, reads)
                && [substring_from, substring_for]
                    .into_iter()
                    .flatten()
                    .all(|e| fixed(e, reads))
        }
        _ => false,
    }
}

// Resolve simple equality terms against already-bound relations. The full
// predicate is still evaluated for the candidate, including all ACL filters.
fn equality<'a>(filter: &'a Expr, alias: &str, col: &str) -> Option<Probe<'a>> {
    match filter {
        Expr::Nested(e) => equality(e, alias, col),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::And,
            right,
        } => equality(left, alias, col).or_else(|| equality(right, alias, col)),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::Eq,
            right,
        } => {
            for (a, b) in [(left, right), (right, left)] {
                if let Some(prefix) = column_side(a, alias, col)
                    && bound(b, alias)
                {
                    return Some(Probe { expr: b, prefix });
                }
            }
            None
        }
        _ => None,
    }
}
/// Where a row sits in an equality index.
#[derive(PartialEq)]
enum EqKey {
    /// No row, or a null column: not indexed.
    Absent,
    /// A non-text column: the index cannot describe the rows.
    Unusable,
    Key(Vec<u8>),
}
impl EqKey {
    fn key(self) -> Option<Vec<u8>> {
        match self {
            EqKey::Key(key) => Some(key),
            _ => None,
        }
    }
}
fn eq_key(row: Option<&Data>, cols: &[usize]) -> Result<EqKey> {
    let Some(row) = row else {
        return Ok(EqKey::Absent);
    };
    let key = cols.iter().map(|&i| row[i].clone()).collect::<Vec<_>>();
    if key.iter().any(Cell::null) {
        return Ok(EqKey::Absent);
    }
    if !key.iter().all(|v| matches!(v, Cell::Text(_))) {
        return Ok(EqKey::Unusable);
    }
    Ok(EqKey::Key(tuple_key(&key)?))
}
/// One change a row write makes to an equality index.
pub(super) enum EqEdit {
    Drop((String, Vec<usize>)),
    /// The row's key moves from `old` to `new`; either may be absent.
    Move {
        slot: (String, Vec<usize>),
        old: Option<Vec<u8>>,
        new: Option<Vec<u8>>,
    },
}

/// The values a membership term binds a column to.
enum Members<'a> {
    /// `col IN (a, b, ...)` with every item bound.
    List(&'a [Expr]),
    /// `col IN (SELECT value FROM json_each(x))` with `x` bound: the lowering
    /// of `col = ANY($n)`.
    Values(&'a Query),
}

/// The bound argument of exactly `SELECT value FROM json_each(x)`. Comparing
/// the rendering rules out any WHERE, LIMIT, ORDER BY or join.
pub(super) fn json_values(q: &Query) -> Option<&Expr> {
    let SetExpr::Select(s) = q.body.as_ref() else {
        return None;
    };
    let [
        TableWithJoins {
            relation: TableFactor::Table {
                args: Some(args), ..
            },
            ..
        },
    ] = s.from.as_slice()
    else {
        return None;
    };
    let [FunctionArg::Unnamed(FunctionArgExpr::Expr(arg))] = args.args.as_slice() else {
        return None;
    };
    (q.to_string() == format!("SELECT value FROM json_each({arg})")).then_some(arg)
}

/// An AND-term `col IN (...)` of `filter` whose members are all bound.
fn membership<'a>(filter: &'a Expr, alias: &str, col: &str) -> Option<Members<'a>> {
    match filter {
        Expr::Nested(e) => membership(e, alias, col),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::And,
            right,
        } => membership(left, alias, col).or_else(|| membership(right, alias, col)),
        Expr::InList {
            expr,
            list,
            negated: false,
        } if column_side(expr, alias, col) == Some(None)
            && list.iter().all(|e| bound(e, alias)) =>
        {
            Some(Members::List(list))
        }
        Expr::InSubquery {
            expr,
            subquery,
            negated: false,
        } if column_side(expr, alias, col) == Some(None)
            && json_values(subquery).is_some_and(|arg| bound(arg, alias)) =>
        {
            Some(Members::Values(subquery))
        }
        _ => None,
    }
}

impl Engine {
    /// The non-null values of a membership term.
    fn members(&mut self, c: &Context, m: &Members) -> Result<Vec<Cell>> {
        let values = match m {
            Members::List(list) => self.values(c, list)?,
            Members::Values(q) => match self.bound_members(c, q)? {
                Some(set) => set.items.clone(),
                None => self
                    .query(q, c)?
                    .rows
                    .iter()
                    .filter_map(|r| r.first().cloned())
                    .collect(),
            },
        };
        Ok(values.into_iter().filter(|v| !v.null()).collect())
    }
    /// The column value a probe asks for, or `None` when no row can match:
    /// `'p' || col` is text that starts with `p` (or NULL), and text equals
    /// only identical text, so a bound value that is not text starting with
    /// `p` rules every row out.
    fn probe(&mut self, c: &Context, p: &Probe) -> Result<Option<Cell>> {
        let v = self.eval(c, p.expr)?;
        let Some(prefix) = p.prefix else {
            return Ok(Some(v));
        };
        Ok(match v {
            Cell::Text(s) => s.strip_prefix(prefix).map(|rest| Cell::Text(rest.into())),
            _ => None,
        })
    }
    pub(super) fn lookup(
        &mut self,
        table: &str,
        alias: &str,
        filter: &Expr,
        c: &Context,
    ) -> Result<Option<Vec<i64>>> {
        let Some(t) = CAT.tables.get(table) else {
            return Ok(None);
        };
        for (i, key) in t.keys.iter().enumerate() {
            if key.filter.is_some() {
                continue;
            }
            let Some(args) = key
                .columns
                .iter()
                .map(|e| {
                    if let Expr::Identifier(id) = e {
                        equality(filter, alias, &id.value)
                    } else {
                        None
                    }
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let mut values = vec![];
            for arg in &args {
                match self.probe(c, arg) {
                    Ok(Some(v)) => values.push(v),
                    Ok(None) => return Ok(Some(vec![])),
                    Err(_) => break,
                }
            }
            if values.len() != args.len() {
                continue;
            }
            // Numeric comparisons permit cross-type equality. Only use the index
            // for exact text keys so the optimization cannot exclude a valid match.
            if !values
                .iter()
                .all(|v| matches!(v, Cell::Text(_)) && !scalar::literal(v))
            {
                continue;
            }
            self.build_keys(table)?;
            return Ok(Some(
                self.keys[table].1[i]
                    .get(&tuple_key(&values)?)
                    .copied()
                    .into_iter()
                    .collect(),
            ));
        }
        self.equality_candidates(table, alias, filter, c)
    }
    /// No unique key is fully bound: narrow the scan with the text columns the
    /// filter binds by equality, plus at most one column bound by membership
    /// (`IN`, `= ANY`), probed once per member. Candidates only; the caller
    /// still evaluates the whole predicate on each. Same rule as the unique
    /// keys: only exact text keys, and a column set holding any non-text value
    /// is not indexed.
    fn equality_candidates(
        &mut self,
        table: &str,
        alias: &str,
        filter: &Expr,
        c: &Context,
    ) -> Result<Option<Vec<i64>>> {
        let mut cols = vec![];
        let mut values = vec![];
        // (position in `values`, member values) of the one membership column.
        let mut many: Option<(usize, Vec<Cell>)> = None;
        for (i, field) in CAT.tables[table].fields.iter().enumerate() {
            if let Some(arg) = equality(filter, alias, field) {
                match self.probe(c, &arg) {
                    Ok(Some(v @ Cell::Text(_))) if !scalar::literal(&v) => {
                        cols.push(i);
                        values.push(v);
                    }
                    Ok(None) => return Ok(Some(vec![])),
                    _ => {}
                }
                continue;
            }
            if many.is_some() {
                continue;
            }
            let Some(m) = membership(filter, alias, field) else {
                continue;
            };
            let Ok(set) = self.members(c, &m) else {
                continue;
            };
            // `x IN ()` and `x IN (NULL)` are never true.
            if set.is_empty() {
                return Ok(Some(vec![]));
            }
            if set.iter().all(|v| matches!(v, Cell::Text(_))) {
                many = Some((values.len(), set));
                cols.push(i);
                values.push(Cell::Null);
            }
        }
        if cols.is_empty() {
            return Ok(None);
        }
        // Reuse a single-column unique key for membership, including retention deletes.
        if let (Some((_, set)), [col]) = (&many, cols.as_slice())
            && set.iter().all(|v| !scalar::literal(v))
            && let Some(i) = CAT.tables[table].keys.iter().position(|key| {
                key.filter.is_none()
                    && matches!(key.columns.as_slice(),
                    [Expr::Identifier(id)] if id.value == CAT.tables[table].fields[*col])
            })
        {
            self.build_keys(table)?;
            let mut ids = Vec::new();
            for value in set {
                if let Some(&id) =
                    self.keys[table].1[i].get(&tuple_key(std::slice::from_ref(value))?)
                {
                    ids.push(id);
                }
            }
            ids.sort_unstable();
            ids.dedup();
            return Ok(Some(ids));
        }
        let probes = match many {
            None => vec![values],
            Some((at, set)) => set
                .into_iter()
                .map(|v| {
                    let mut probe = values.clone();
                    probe[at] = v;
                    probe
                })
                .collect(),
        };
        self.eq_rows(table, cols, &probes)
    }
    /// The ids of the rows whose `cols` (ascending field positions) hold one
    /// of `probes` (text values, in `cols` order), in table order, from the
    /// equality index of (`table`, `cols`). `None` when those columns hold a
    /// non-text value somewhere; a scan serves that.
    pub(super) fn eq_rows(
        &mut self,
        table: &str,
        cols: Vec<usize>,
        probes: &[Vec<Cell>],
    ) -> Result<Option<Vec<i64>>> {
        let slot = (table.to_owned(), cols);
        let rows = self
            .state
            .tables
            .get(table)
            .cloned()
            .ok_or_else(|| invalid(format!("unknown table {table}")))?;
        if !self
            .eq_index
            .get(&slot)
            .is_some_and(|(seen, _)| super::current(seen, &rows))
        {
            let mut index: HashMap<Vec<u8>, Vec<i64>> = HashMap::new();
            let mut usable = true;
            for (&id, row) in rows.iter() {
                match eq_key(Some(row), &slot.1)? {
                    EqKey::Absent => {}
                    EqKey::Unusable => {
                        usable = false;
                        break;
                    }
                    EqKey::Key(key) => index.entry(key).or_default().push(id),
                }
            }
            self.eq_index.insert(
                slot.clone(),
                (Arc::downgrade(&rows), usable.then_some(index)),
            );
        }
        let Some(index) = self.eq_index[&slot].1.as_ref() else {
            return Ok(None);
        };
        let mut ids = vec![];
        for probe in probes {
            if let Some(found) = index.get(&tuple_key(probe)?) {
                ids.extend_from_slice(found);
            }
        }
        if probes.len() > 1 {
            // Table order, as a scan would produce.
            ids.sort_unstable();
            ids.dedup();
        }
        Ok(Some(ids))
    }
    /// How writing `next` as row `id` of `table` changes its equality
    /// indexes. Computed before anything is applied, so an error leaves them
    /// untouched. An index that no longer describes the rows, or that the
    /// write would make unusable, is dropped.
    pub(super) fn eq_index_edits(
        &self,
        table: &str,
        id: i64,
        next: Option<&Data>,
    ) -> Result<Vec<EqEdit>> {
        let mut edits = vec![];
        let Some(rows) = self.state.tables.get(table) else {
            return Ok(edits);
        };
        for (slot, (seen, index)) in &self.eq_index {
            if slot.0 != table {
                continue;
            }
            if index.is_none() || !super::current(seen, rows) {
                edits.push(EqEdit::Drop(slot.clone()));
                continue;
            }
            match (eq_key(rows.get(&id), &slot.1)?, eq_key(next, &slot.1)?) {
                (EqKey::Unusable, _) | (_, EqKey::Unusable) => {
                    edits.push(EqEdit::Drop(slot.clone()))
                }
                (old, new) if old != new => edits.push(EqEdit::Move {
                    slot: slot.clone(),
                    old: old.key(),
                    new: new.key(),
                }),
                _ => {}
            }
        }
        Ok(edits)
    }
    /// Applies [`Self::eq_index_edits`] for row `id`. Id lists stay in table
    /// order.
    pub(super) fn apply_eq_index_edits(&mut self, id: i64, edits: Vec<EqEdit>) {
        for edit in edits {
            let (slot, old, new) = match edit {
                EqEdit::Drop(slot) => {
                    self.eq_index.remove(&slot);
                    continue;
                }
                EqEdit::Move { slot, old, new } => (slot, old, new),
            };
            let Some((_, Some(index))) = self.eq_index.get_mut(&slot) else {
                continue;
            };
            if let Some(key) = old
                && let Some(ids) = index.get_mut(&key)
            {
                if let Ok(at) = ids.binary_search(&id) {
                    ids.remove(at);
                }
                if ids.is_empty() {
                    index.remove(&key);
                }
            }
            if let Some(key) = new {
                let ids = index.entry(key).or_default();
                if let Err(at) = ids.binary_search(&id) {
                    ids.insert(at, id);
                }
            }
        }
    }
    pub(super) fn forget_eq_index(&mut self, table: &str) {
        if !self.eq_index.is_empty() {
            self.eq_index.retain(|(t, _), _| t != table);
        }
    }
}
