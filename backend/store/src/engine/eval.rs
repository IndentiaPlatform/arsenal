use super::*;
use BinaryOperator as Op;
impl Cell {
    pub(super) fn truth(&self) -> bool {
        matches!(self,Cell::Integer(v) if *v!=0)
            || matches!(self,Cell::Real(v) if *v!=0.)
            || matches!(self,Cell::Text(s) if s=="true"||s=="1")
    }
    pub(super) fn null(&self) -> bool {
        matches!(self, Self::Null)
    }
    pub(super) fn cmp_value(&self, b: &Self) -> Ordering {
        use Cell::*;
        match (self, b) {
            (Null, Null) => Ordering::Equal,
            (Null, _) => Ordering::Less,
            (_, Null) => Ordering::Greater,
            (Integer(x), Integer(y)) => x.cmp(y),
            (Real(x), Real(y)) => x.total_cmp(y),
            (Real(x), Integer(y)) => x.total_cmp(&(*y as f64)),
            (Integer(x), Real(y)) => (*x as f64).total_cmp(y),
            (Text(x), Text(y)) => x.cmp(y),
            (Blob(x), Blob(y)) => x.cmp(y),
            (Blob(_), _) => Ordering::Greater,
            (_, Blob(_)) => Ordering::Less,
            (Text(_), _) => Ordering::Greater,
            _ => Ordering::Less,
        }
    }
    pub(super) fn same(&self, b: &Self) -> bool {
        !self.null() && self.cmp_value(b).is_eq()
    }
    pub(super) fn text(&self) -> Result<String> {
        String::decode(self)
    }
    pub(super) fn number(&self) -> Result<f64> {
        f64::decode(self)
    }
}
fn member(x: Cell, items: impl Iterator<Item = Cell>, not: bool) -> Cell {
    let mut nil = false;
    for value in items {
        if value.same(&x) {
            return (!not).encode();
        }
        nil |= value.null() || x.null();
    }
    if nil { Cell::Null } else { not.encode() }
}
/// The values of `SELECT value FROM json_each(?n)`, the lowering of
/// `col = ANY($n)`, kept for one statement: the argument cannot change while
/// the statement runs, so the array is decoded once rather than once per row,
/// and a text value is found by hash rather than by a scan of every member.
pub(super) struct MemberSet {
    pub(super) items: Vec<Cell>,
    text: std::collections::HashSet<String>,
    null: bool,
}
impl MemberSet {
    fn new(items: Vec<Cell>) -> Self {
        Self {
            text: items
                .iter()
                .filter_map(|v| match v {
                    Cell::Text(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
            null: items.iter().any(Cell::null),
            items,
        }
    }
    /// [`member`] over the items. Text equals only identical text, so a text
    /// `x` is decided by the hash set alone.
    fn member(&self, x: Cell, not: bool) -> Cell {
        match &x {
            Cell::Text(s) if !self.items.is_empty() => {
                if self.text.contains(s) {
                    (!not).encode()
                } else if self.null {
                    Cell::Null
                } else {
                    not.encode()
                }
            }
            _ => member(x, self.items.iter().cloned(), not),
        }
    }
}
fn logic(a: &Cell, b: &Cell, and: bool) -> Cell {
    if [a, b].iter().any(|v| !v.null() && v.truth() != and) {
        return (!and).encode();
    }
    if a.null() || b.null() {
        Cell::Null
    } else {
        and.encode()
    }
}
fn like(text: &str, pat: &str, escape: Option<char>) -> Result<bool> {
    use std::{cell::RefCell, collections::HashMap};
    thread_local! {
        // The translated regex per (pattern, escape), so a constant pattern is
        // translated and compiled once per thread, not once per row.
        static LIKE: RefCell<HashMap<(String, Option<char>), regex::Regex>> =
            RefCell::new(HashMap::new());
    }
    let key = (pat.to_owned(), escape);
    LIKE.with(|m| {
        // Matched in place: a cloned `Regex` would start with a cold cache.
        if let Some(r) = m.borrow().get(&key) {
            return Ok(r.is_match(text));
        }
        let r = like_pattern(pat, escape)?;
        let matched = r.is_match(text);
        let mut m = m.borrow_mut();
        if m.len() >= 256 {
            m.clear();
        }
        m.insert(key, r);
        Ok(matched)
    })
}
fn like_pattern(pat: &str, escape: Option<char>) -> Result<regex::Regex> {
    let mut source = String::from("(?is)^");
    let mut chars = pat.chars();
    while let Some(c) = chars.next() {
        if Some(c) == escape {
            let ch = chars
                .next()
                .ok_or_else(|| invalid("missing escaped character"))?;
            source.push_str(&regex::escape(&ch.to_string()))
        } else {
            match c {
                '%' => source.push_str(".*"),
                '_' => source.push('.'),
                c => source.push_str(&regex::escape(&c.to_string())),
            }
        }
    }
    source.push('$');
    crate::registry_pattern(&source).map_err(invalid)
}
pub(super) fn binary(a: Cell, op: &Op, b: Cell) -> Result<Cell> {
    if matches!(op, Op::And | Op::Or) {
        return Ok(logic(&a, &b, *op == Op::And));
    }
    if a.null() || b.null() {
        return Ok(Cell::Null);
    }
    let cmp = a.cmp_value(&b);
    Ok(match op {
        Op::Eq => cmp.is_eq().encode(),
        Op::NotEq => (!cmp.is_eq()).encode(),
        Op::Gt => cmp.is_gt().encode(),
        Op::Lt => cmp.is_lt().encode(),
        Op::GtEq => cmp.is_ge().encode(),
        Op::LtEq => cmp.is_le().encode(),
        Op::StringConcat => format!("{}{}", a.text()?, b.text()?).encode(),
        Op::Arrow | Op::LongArrow => scalar::extract(&a, &b, *op == Op::Arrow)?,
        Op::Regexp | Op::PGRegexMatch | Op::PGRegexNotMatch => {
            (crate::pattern::pattern_matches(&b.text()?, &a.text()?).map_err(invalid)?
                ^ (*op == Op::PGRegexNotMatch))
                .encode()
        }
        Op::Plus | Op::Minus | Op::Multiply | Op::Divide | Op::Modulo => {
            if matches!(op, Op::Plus | Op::Minus)
                && let Some(value) = scalar::temporal(&a, &b, *op == Op::Minus)
            {
                return value;
            }
            if let (Cell::Integer(x), Cell::Integer(y)) = (&a, &b) {
                let value = match op {
                    Op::Plus => x.checked_add(*y),
                    Op::Minus => x.checked_sub(*y),
                    Op::Multiply => x.checked_mul(*y),
                    Op::Divide => x.checked_div(*y),
                    _ => x.checked_rem(*y),
                };
                value
                    .ok_or_else(|| invalid("integer overflow or division by zero"))?
                    .encode()
            } else {
                let (x, y) = (a.number()?, b.number()?);
                let val = match op {
                    Op::Plus => x + y,
                    Op::Minus => x - y,
                    Op::Multiply => x * y,
                    Op::Divide => x / y,
                    _ => x % y,
                };
                if !val.is_finite() {
                    return Err(invalid("non-finite result"));
                }
                val.encode()
            }
        }
        _ => return Err(invalid(format!("unsupported operator {op}"))),
    })
}
pub(super) fn args(f: &Function) -> Result<Vec<&Expr>> {
    let FunctionArguments::List(l) = &f.args else {
        return Ok(vec![]);
    };
    l.args
        .iter()
        .filter(|a| {
            !matches!(
                a,
                FunctionArg::Unnamed(
                    FunctionArgExpr::Wildcard | FunctionArgExpr::QualifiedWildcard(_)
                )
            )
        })
        .map(|a| match a {
            FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => Ok(e),
            _ => Err(invalid("unsupported function argument")),
        })
        .collect()
}
pub(super) fn aggregate(f: &Function) -> bool {
    matches!(
        name(&f.name).as_str(),
        "avg" | "sum" | "count" | "json_group_array" | "json_group_object"
    ) || matches!(name(&f.name).as_str(), "min" | "max")
        && matches!(&f.args,FunctionArguments::List(l) if l.args.len()==1)
}
impl Engine {
    pub(super) fn condition(&mut self, c: &Context, e: Option<&Expr>) -> Result<bool> {
        match e {
            None => Ok(true),
            Some(e) => Ok(self.eval(c, e)?.truth()),
        }
    }
    pub(super) fn values(&mut self, c: &Context, es: &[Expr]) -> Result<Vec<Cell>> {
        es.iter().map(|e| self.eval(c, e)).collect()
    }
    /// The members of `q` when it is exactly `SELECT value FROM json_each(?n)`,
    /// computed on first use in the statement and kept until it ends
    /// ([`MemberSet`]). `None` for any other subquery, which may depend on the
    /// row and is evaluated each time.
    pub(super) fn bound_members(
        &mut self,
        c: &Context,
        q: &Query,
    ) -> Result<Option<Arc<MemberSet>>> {
        let Some(Expr::Value(v)) = super::read::json_values(q) else {
            return Ok(None);
        };
        let Value::Placeholder(p) = &v.value else {
            return Ok(None);
        };
        if let Some(set) = self.members.get(p) {
            return Ok(Some(set.clone()));
        }
        let items = self
            .query(q, c)?
            .rows
            .iter()
            .filter_map(|r| r.first().cloned())
            .collect();
        let set = Arc::new(MemberSet::new(items));
        self.members.insert(p.clone(), set.clone());
        Ok(Some(set))
    }
    pub(super) fn eval(&mut self, c: &Context, e: &Expr) -> Result<Cell> {
        stacker::maybe_grow(384 * 1024, 4 * 1024 * 1024, || self.expression(c, e))
    }
    fn expression(&mut self, c: &Context, e: &Expr) -> Result<Cell> {
        use Expr as E;
        Ok(match e {
            E::Identifier(k) => c.resolve(None, &k.value)?,
            E::CompoundIdentifier(ids) if ids.len() == 2 => {
                c.resolve(Some(&ids[0].value), &ids[1].value)?
            }
            E::Value(v) => match &v.value {
                Value::Number(s, _) => {
                    if let Ok(n) = s.parse::<i64>() {
                        n.encode()
                    } else {
                        s.parse::<f64>().map_err(invalid)?.encode()
                    }
                }
                Value::SingleQuotedString(s) | Value::DoubleQuotedString(s) => s.encode(),
                Value::Boolean(b) => b.encode(),
                Value::Null => Cell::Null,
                Value::Placeholder(p) => {
                    let i = p
                        .trim_start_matches(['?', '$'])
                        .parse::<usize>()
                        .map_err(invalid)?;
                    self.args
                        .get(i.wrapping_sub(1))
                        .cloned()
                        .ok_or_else(|| invalid(format!("missing argument {p}")))?
                }
                Value::HexStringLiteral(s) => Cell::Blob(hex::decode(s).map_err(invalid)?),
                _ => return Err(invalid("unsupported literal")),
            },
            E::Nested(e) | E::Collate { expr: e, .. } => self.eval(c, e)?,
            E::UnaryOp { op, expr } => {
                let v = self.eval(c, expr)?;
                if v.null() {
                    return Ok(v);
                }
                match op {
                    UnaryOperator::Not => (!v.truth()).encode(),
                    UnaryOperator::Minus => binary(0.encode(), &Op::Minus, v)?,
                    UnaryOperator::Plus => v,
                    _ => return Err(invalid("unary operator")),
                }
            }
            E::IsNull(x) => self.eval(c, x)?.null().encode(),
            E::IsNotNull(x) => (!self.eval(c, x)?.null()).encode(),
            E::IsTrue(x) => self.eval(c, x)?.truth().encode(),
            E::IsNotTrue(x) => (!self.eval(c, x)?.truth()).encode(),
            E::IsFalse(x) | E::IsNotFalse(x) => {
                let v = self.eval(c, x)?;
                ((!v.null() && !v.truth()) ^ matches!(e, E::IsNotFalse(_))).encode()
            }
            E::IsDistinctFrom(a, b) | E::IsNotDistinctFrom(a, b)
                if matches!(a.as_ref(), E::Tuple(_)) || matches!(b.as_ref(), E::Tuple(_)) =>
            {
                let (x, y) = (self.tuple(c, a)?, self.tuple(c, b)?);
                // A row subquery without a row is a row of NULLs.
                let n = x.as_ref().or(y.as_ref()).map_or(0, Vec::len);
                let (x, y) = (
                    x.unwrap_or_else(|| vec![Cell::Null; n]),
                    y.unwrap_or_else(|| vec![Cell::Null; n]),
                );
                if x.len() != y.len() {
                    return Err(invalid("tuple arity"));
                }
                (x.iter().zip(&y).all(|(x, y)| x.cmp_value(y).is_eq())
                    ^ matches!(e, E::IsDistinctFrom(..)))
                .encode()
            }
            E::IsDistinctFrom(a, b) | E::IsNotDistinctFrom(a, b) => {
                (self.eval(c, a)?.cmp_value(&self.eval(c, b)?).is_eq()
                    ^ matches!(e, E::IsDistinctFrom(..)))
                .encode()
            }
            E::BinaryOp { left, op, right }
                if matches!(left.as_ref(), E::Tuple(_))
                    && matches!(right.as_ref(), E::Tuple(_)) =>
            {
                let (E::Tuple(a), E::Tuple(b)) = (left.as_ref(), right.as_ref()) else {
                    unreachable!()
                };
                if a.len() != b.len() {
                    return Err(invalid("tuple arity"));
                }
                let mut nil = false;
                for (x, y) in a.iter().zip(b) {
                    let (x, y) = (self.eval(c, x)?, self.eval(c, y)?);
                    if x.null() || y.null() {
                        if !matches!(op, Op::Eq | Op::NotEq) {
                            return Ok(Cell::Null);
                        }
                        nil = true;
                    } else if !x.same(&y) {
                        return binary(x, op, y);
                    }
                }
                if nil {
                    Cell::Null
                } else {
                    binary(0.encode(), op, 0.encode())?
                }
            }
            E::BinaryOp { left, op, right } => {
                let v = self.eval(c, left)?;
                if (*op == Op::And && !v.null() && !v.truth()) || (*op == Op::Or && v.truth()) {
                    return Ok(v.truth().encode());
                }
                let b = self.eval(c, right)?;
                if matches!(op, Op::Minus | Op::StringConcat) && scalar::document(c, left) {
                    scalar::modify(&v, &b, *op == Op::Minus)?
                } else if matches!(op, Op::Eq | Op::NotEq) {
                    let [v, b] = scalar::comparable(c, [(left, v), (right, b)]);
                    binary(v, op, b)?
                } else {
                    binary(v, op, b)?
                }
            }
            E::Between {
                expr,
                negated,
                low,
                high,
            } => {
                let x = self.eval(c, expr)?;
                let v = logic(
                    &binary(x.clone(), &Op::GtEq, self.eval(c, low)?)?,
                    &binary(x, &Op::LtEq, self.eval(c, high)?)?,
                    true,
                );
                if v.null() {
                    v
                } else {
                    (v.truth() ^ negated).encode()
                }
            }
            E::Like {
                expr,
                pattern,
                negated,
                escape_char,
                ..
            }
            | E::ILike {
                expr,
                pattern,
                negated,
                escape_char,
                ..
            } => {
                let (v, p) = (self.eval(c, expr)?, self.eval(c, pattern)?);
                if v.null() || p.null() {
                    return Ok(Cell::Null);
                }
                // A backslash escapes unless the statement says otherwise;
                // `ESCAPE ''` turns escaping off.
                let esc = match escape_char {
                    None => Some('\\'),
                    Some(v) => v.value.clone().into_string().and_then(|s| s.chars().next()),
                };
                (like(&v.text()?, &p.text()?, esc)? ^ negated).encode()
            }
            E::RLike {
                expr,
                pattern,
                negated,
                ..
            } => {
                let x = binary(self.eval(c, expr)?, &Op::Regexp, self.eval(c, pattern)?)?;
                if x.null() {
                    x
                } else {
                    (x.truth() ^ negated).encode()
                }
            }
            E::InList {
                expr,
                list,
                negated,
            } => member(
                self.eval(c, expr)?,
                self.values(c, list)?.into_iter(),
                *negated,
            ),
            E::InSubquery {
                expr,
                subquery,
                negated,
            } if matches!(expr.as_ref(), E::Tuple(_)) => {
                let E::Tuple(keys) = expr.as_ref() else {
                    unreachable!()
                };
                let tuple = self.values(c, keys)?;
                let mut result = false.encode();
                for row in self.query(subquery, c)?.rows {
                    if row.len() != tuple.len() {
                        return Err(invalid("tuple arity"));
                    }
                    let mut eq = true.encode();
                    for (a, b) in tuple.iter().zip(row.iter()) {
                        eq = logic(&eq, &binary(a.clone(), &Op::Eq, b.clone())?, true);
                    }
                    result = logic(&result, &eq, false);
                    if result.truth() {
                        break;
                    }
                }
                if result.null() {
                    result
                } else {
                    (result.truth() ^ negated).encode()
                }
            }
            E::InSubquery {
                expr,
                subquery,
                negated,
            } => {
                let x = self.eval(c, expr)?;
                match self.bound_members(c, subquery)? {
                    Some(set) => set.member(x, *negated),
                    None => member(
                        x,
                        self.query(subquery, c)?
                            .rows
                            .iter()
                            .filter_map(|r| r.first().cloned()),
                        *negated,
                    ),
                }
            }
            E::Exists { subquery, negated } => {
                ((!self.query(subquery, c)?.rows.is_empty()) ^ negated).encode()
            }
            E::Subquery(q) => self
                .query(q, c)?
                .rows
                .first()
                .and_then(|r| r.first())
                .cloned()
                .unwrap_or(Cell::Null),
            E::Case {
                operand,
                conditions,
                else_result,
                ..
            } => {
                let x = operand.as_ref().map(|e| self.eval(c, e)).transpose()?;
                for case in conditions {
                    let v = self.eval(c, &case.condition)?;
                    if x.as_ref().map_or_else(|| v.truth(), |x| x.same(&v)) {
                        return self.eval(c, &case.result);
                    }
                }
                match else_result {
                    Some(e) => self.eval(c, e)?,
                    None => Cell::Null,
                }
            }
            E::Cast {
                expr, data_type, ..
            } => {
                let x = self.eval(c, expr)?;
                if x.null() {
                    return Ok(x);
                }
                match name(data_type).as_str() {
                    "integer" | "int" | "bigint" => x
                        .text()?
                        .parse::<i64>()
                        .unwrap_or_else(|_| x.number().unwrap_or_default() as i64)
                        .encode(),
                    "real" | "float" | "double" => x.number()?.encode(),
                    "text" | "varchar" => x.text()?.encode(),
                    "blob" => Cell::Blob(x.text()?.into_bytes()),
                    _ => return Err(invalid(format!("cast {data_type}"))),
                }
            }
            E::Trim {
                expr,
                trim_what,
                trim_characters,
                ..
            } => {
                let x = self.eval(c, expr)?;
                if x.null() {
                    return Ok(x);
                }
                let chars = trim_what
                    .as_deref()
                    .or_else(|| trim_characters.as_ref()?.first())
                    .map(|e| self.eval(c, e)?.text())
                    .transpose()?
                    .unwrap_or_else(|| " ".into());
                x.text()?.trim_matches(|ch| chars.contains(ch)).encode()
            }
            E::Substring {
                expr,
                substring_from,
                substring_for,
                ..
            } => {
                let mut vs = vec![self.eval(c, expr)?];
                for arg in [substring_from, substring_for].into_iter().flatten() {
                    vs.push(self.eval(c, arg)?)
                }
                scalar::substr(&vs)?
            }
            E::Function(f) => self.function(c, f)?,
            E::Interval(i) => {
                let v = self.eval(c, &i.value)?;
                if v.null() {
                    return Ok(v);
                }
                match &i.leading_field {
                    None => scalar::interval(&v.text()?)?.encode(),
                    Some(unit) if i.last_field.is_none() => (v.number()?
                        * scalar::unit_secs(&unit.to_string())
                            .ok_or_else(|| invalid(format!("interval unit {unit}")))?)
                    .encode(),
                    _ => return Err(invalid(format!("unsupported expression {e}"))),
                }
            }
            E::Extract { field, expr, .. } => {
                let v = self.eval(c, expr)?;
                if v.null() {
                    return Ok(v);
                }
                match field {
                    DateTimeField::Epoch => scalar::epoch(&v)?.encode(),
                    _ => return Err(invalid(format!("unsupported expression {e}"))),
                }
            }
            E::Floor { expr, .. } | E::Ceil { expr, .. } => {
                let v = self.eval(c, expr)?;
                if v.null() || matches!(v, Cell::Integer(_)) {
                    return Ok(v);
                }
                let (n, near) = (v.number()?, v.number()?.round());
                // PostgreSQL computes this in decimal. A timestamp in
                // milliseconds is exact to 0.001 there and to 0.00025 in a
                // double, so a value this close to an integer is that integer.
                if (n - near).abs() < 4e-4 {
                    near
                } else if matches!(e, E::Floor { .. }) {
                    n.floor()
                } else {
                    n.ceil()
                }
                .encode()
            }
            E::CompoundFieldAccess { root, access_chain } => {
                let mut v = self.eval(c, root)?;
                for access in access_chain {
                    v = match access {
                        AccessExpr::Subscript(Subscript::Index { index }) => {
                            let at = self.eval(c, index)?;
                            let one = scalar::slice(&v, Some(at.clone()), Some(at))?;
                            scalar::extract(&one, &0.encode(), false)?
                        }
                        AccessExpr::Subscript(Subscript::Slice {
                            lower_bound,
                            upper_bound,
                            stride: None,
                        }) => {
                            let from = lower_bound.as_ref().map(|e| self.eval(c, e)).transpose()?;
                            let to = upper_bound.as_ref().map(|e| self.eval(c, e)).transpose()?;
                            scalar::slice(&v, from, to)?
                        }
                        _ => return Err(invalid(format!("unsupported expression {e}"))),
                    };
                }
                v
            }
            _ => return Err(invalid(format!("unsupported expression {e}"))),
        })
    }
    /// The columns of a row value: `(a, b)`, or the first row of a subquery
    /// (`None` when it has no rows).
    pub(super) fn tuple(&mut self, c: &Context, e: &Expr) -> Result<Option<Vec<Cell>>> {
        match e {
            Expr::Tuple(es) => self.values(c, es).map(Some),
            Expr::Subquery(q) => Ok(self
                .query(q, c)?
                .rows
                .into_iter()
                .next()
                .map(Arc::unwrap_or_clone)),
            _ => Err(invalid(format!("row value {e}"))),
        }
    }
    /// `make_interval(days => 1, secs => $2)`, in seconds.
    fn make_interval(&mut self, c: &Context, f: &Function) -> Result<Cell> {
        let FunctionArguments::List(l) = &f.args else {
            return Err(invalid("interval arguments"));
        };
        let mut total = 0.;
        for a in &l.args {
            let FunctionArg::Named {
                name: unit,
                arg: FunctionArgExpr::Expr(e),
                ..
            } = a
            else {
                return Err(invalid("interval arguments"));
            };
            let v = self.eval(c, e)?;
            if v.null() {
                return Ok(v);
            }
            total += v.number()?
                * scalar::unit_secs(&unit.value)
                    .ok_or_else(|| invalid(format!("interval unit {unit}")))?;
        }
        Ok(total.encode())
    }
    fn function(&mut self, c: &Context, f: &Function) -> Result<Cell> {
        let key = name(&f.name);
        if key == "make_interval" {
            return self.make_interval(c, f);
        }
        if key == "clock_time"
            && let Some(now) = &self.now
        {
            return Ok(now.clone());
        }
        let input = args(f)?;
        if f.over.is_some() {
            return c
                .rank
                .get(&f.to_string())
                .cloned()
                .ok_or_else(|| invalid("missing window"));
        }
        if aggregate(f) {
            return self.aggregate(c, f, &key, &input);
        }
        if key == "coalesce" {
            for arg in input {
                let v = self.eval(c, arg)?;
                if !v.null() {
                    return Ok(v);
                }
            }
            return Ok(Cell::Null);
        }
        if key == "registry_inserted" {
            return Ok(self.inserted.encode());
        }
        if key == "row_to_json" {
            let alias = name(input.first().ok_or_else(|| invalid("missing row"))?);
            let b = c
                .bindings
                .iter()
                .rev()
                .find(|b| b.alias == alias)
                .ok_or_else(|| invalid("missing binding"))?;
            return Ok(scalar::project(b)?.to_string().encode());
        }
        let vs = input
            .iter()
            .map(|e| self.eval(c, e))
            .collect::<Result<Vec<_>>>()?;
        if let Some(result) = self.functions.call(&key, &vs) {
            return result;
        }
        #[cfg(feature = "test-support")]
        {
            if key == "fixture_pause" {
                self.pause = u32::decode(vs.first().ok_or_else(|| invalid("pause"))?)? as u64;
                return Ok(0.encode());
            }
            if let Some(count) = self.counters.get(&key) {
                return Ok((count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1).encode());
            }
        }
        // `to_jsonb` of a document or an array column is that document.
        if key == "json_quote" && !vs[0].null() && scalar::document(c, input[0]) {
            return Ok(scalar::json_value(&vs[0])?.to_string().encode());
        }
        scalar::apply(&key, &vs, &input)
    }
}
