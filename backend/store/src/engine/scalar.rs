use super::*;
use chrono::{DateTime, Utc};
use serde_json::{Value as Json, json};
pub(super) fn raw(v: &Cell) -> Json {
    match v {
        Cell::Null => Json::Null,
        Cell::Integer(v) => json!(v),
        Cell::Real(v) => json!(v),
        Cell::Text(s) => json!(s),
        Cell::Blob(data) => json!(format!("\\x{}", hex::encode(data))),
    }
}
pub(super) fn json_cell(v: &Json) -> Cell {
    match v {
        Json::Null => Cell::Null,
        Json::Bool(b) => b.encode(),
        Json::Number(n) => n
            .as_i64()
            .map(|n| n.encode())
            .unwrap_or_else(|| n.as_f64().encode()),
        Json::String(s) => s.encode(),
        _ => v.to_string().encode(),
    }
}
pub(super) fn json_value(v: &Cell) -> Result<Json> {
    match v {
        Cell::Text(s) => serde_json::from_str(s).map_err(|_| invalid("malformed JSON")),
        _ => Ok(raw(v)),
    }
}
pub(super) fn arg(v: &Cell, e: &Expr) -> Result<Json> {
    if matches!(e,Expr::Function(f) if matches!(name(&f.name).as_str(),"json"|"json_object"|"json_array"|"json_patch"|"json_set"|"jsonb_set"|"json_quote"|"json_group_array"|"json_group_object"))
        || matches!(
            e,
            Expr::BinaryOp {
                op: BinaryOperator::Arrow,
                ..
            }
        )
    {
        json_value(v)
    } else {
        Ok(raw(v))
    }
}
/// A `jsonb` argument. A string taken out of a document with `->` has lost its
/// quotes, so text that does not parse there is that string.
fn document_value(v: &Cell, e: &Expr) -> Result<Json> {
    let mut inner = e;
    while let Expr::Nested(e) = inner {
        inner = e;
    }
    match inner {
        Expr::BinaryOp {
            op: BinaryOperator::Arrow,
            ..
        } => Ok(json_value(v).unwrap_or_else(|_| raw(v))),
        _ => json_value(v),
    }
}
/// Sets the value at `keys`. As in Postgres, a path whose parent does not
/// exist leaves the document as it is, and `create` decides whether the last
/// key may be new.
fn set_path<'a>(
    mut node: &mut Json,
    keys: impl Iterator<Item = &'a str>,
    value: Json,
    create: bool,
) {
    let mut keys = keys.peekable();
    while let Some(key) = keys.next() {
        let last = keys.peek().is_none();
        let next = match node {
            Json::Object(map) => {
                if last && create && !map.contains_key(key) {
                    map.insert(key.into(), Json::Null);
                }
                map.get_mut(key)
            }
            Json::Array(items) => {
                let Ok(at) = key.parse::<i64>() else { return };
                let len = items.len() as i64;
                let at = if at < 0 { at + len } else { at };
                if last && create && !(0..len).contains(&at) {
                    let end = if at < 0 { 0 } else { items.len() };
                    return items.insert(end, value);
                }
                usize::try_from(at).ok().and_then(|at| items.get_mut(at))
            }
            _ => None,
        };
        let Some(next) = next else { return };
        node = next;
    }
    *node = value;
}
pub(super) fn project(b: &Binding) -> Result<Json> {
    let t = CAT
        .tables
        .iter()
        .find(|(_, t)| Arc::ptr_eq(&t.fields, &b.names))
        .ok_or_else(|| invalid("archive table"))?;
    let fields = &crate::archive::SCHEMA[t.0];
    let mut obj = serde_json::Map::new();
    for (k, v) in b.names.iter().zip(b.row.iter()) {
        let ty = fields
            .get(k)
            .ok_or_else(|| invalid("unknown archive field"))?;
        let value = if v.null() {
            Json::Null
        } else if ty == "bool" {
            Json::Bool(v.truth())
        } else if ty.starts_with('_') || ty.starts_with("json") {
            json_value(v)?
        } else {
            raw(v)
        };
        obj.insert(k.clone(), value);
    }
    Ok(Json::Object(obj))
}
fn path<'a>(mut v: &'a Json, key: &Cell) -> Result<Option<&'a Json>> {
    let k = key.text()?;
    if k == "$" {
        return Ok(Some(v));
    }
    if !k.starts_with("$.") && !k.starts_with("$[") {
        return Ok(if v.is_array() {
            k.parse::<usize>().ok().and_then(|i| v.get(i))
        } else {
            v.get(&k)
        });
    }
    for part in k[1..].split(['.', '[', ']']).filter(|p| !p.is_empty()) {
        let next = if v.is_array() {
            part.parse::<usize>().ok().and_then(|i| v.get(i))
        } else {
            v.get(part.trim_matches('"'))
        };
        let Some(x) = next else { return Ok(None) };
        v = x;
    }
    Ok(Some(v))
}
pub(super) fn extract(x: &Cell, key: &Cell, json: bool) -> Result<Cell> {
    if x.null() || key.null() {
        return Ok(Cell::Null);
    }
    let v = json_value(x)?;
    Ok(match path(&v, key)? {
        Some(v) if json => v.to_string().encode(),
        // `->>` gives text, and PostgreSQL spells a boolean out in it.
        Some(Json::Bool(b)) => b.to_string().encode(),
        Some(v) => json_cell(v),
        None => Cell::Null,
    })
}
fn patch(v: &mut Json, update: Json) {
    if let Json::Object(map) = update {
        if !v.is_object() {
            *v = json!({})
        }
        for (k, x) in map {
            if x.is_null() {
                v.as_object_mut().unwrap().remove(&k);
            } else {
                patch(&mut v[k], x)
            }
        }
    } else {
        *v = update
    }
}
pub(super) fn substr(v: &[Cell]) -> Result<Cell> {
    if v.iter().any(Cell::null) {
        return Ok(Cell::Null);
    }
    let s = v[0].text()?;
    let start = i64::decode(&v[1])?;
    let start = if start < 0 {
        (s.chars().count() as i64 + start).max(0)
    } else {
        (start - 1).max(0)
    };
    let len = v
        .get(2)
        .map(i64::decode)
        .transpose()?
        .unwrap_or(i64::MAX)
        .max(0);
    Ok(s.chars()
        .skip(start as usize)
        .take(len as usize)
        .collect::<String>()
        .encode())
}
fn time(s: &str) -> Result<DateTime<Utc>> {
    if s == "now" {
        return Ok(Utc::now());
    }
    if s.len() == 10 {
        return format!("{s}T00:00:00Z").parse().map_err(invalid);
    }
    s.parse().map_err(invalid)
}
fn shift(t: DateTime<Utc>, s: &str) -> Result<DateTime<Utc>> {
    let mut parts = s.split_whitespace();
    let n = parts
        .next()
        .ok_or_else(|| invalid("time amount"))?
        .parse::<f64>()
        .map_err(invalid)?;
    let scale = match parts.next().unwrap_or("").trim_end_matches('s') {
        "second" => 1.,
        "minute" => 60.,
        "hour" => 3600.,
        "day" => 86400.,
        "week" => 604800.,
        _ => return Err(invalid("unknown time unit")),
    };
    t.checked_add_signed(chrono::Duration::microseconds((n * scale * 1e6) as i64))
        .ok_or_else(|| invalid("time overflow"))
}
/// The length in seconds of an interval such as `15 minutes`,
/// `5 minutes 5 seconds`, `01:30:00` or `0`. An interval is a `Real` number
/// of seconds everywhere in the engine, so it scales, adds and compares as
/// one. Months have no fixed length and are refused.
pub(super) fn interval(s: &str) -> Result<f64> {
    let bad = || invalid(format!("interval '{s}'"));
    let clock = |text: &str| -> Option<f64> {
        let (sign, text) = match text.strip_prefix('-') {
            Some(rest) => (-1., rest),
            None => (1., text.trim_start_matches('+')),
        };
        let parts = text.split(':').collect::<Vec<_>>();
        if !(2..=3).contains(&parts.len()) {
            return None;
        }
        let mut total = 0.;
        for (part, scale) in parts.iter().zip([3600., 60., 1.]) {
            total += part.parse::<f64>().ok()? * scale;
        }
        Some(sign * total)
    };
    let mut words = s.split_whitespace().peekable();
    if words.peek().is_none() {
        return Err(bad());
    }
    let mut total = 0.;
    while let Some(word) = words.next() {
        if let Some(secs) = clock(word) {
            total += secs;
            continue;
        }
        let n = word.parse::<f64>().map_err(|_| bad())?;
        let Some(unit) = words.next() else {
            total += n;
            break;
        };
        total += n * unit_secs(unit).ok_or_else(bad)?;
    }
    if total.is_finite() {
        Ok(total)
    } else {
        Err(bad())
    }
}
pub(super) fn unit_secs(unit: &str) -> Option<f64> {
    Some(match unit.to_ascii_lowercase().trim_end_matches('s') {
        "microsecond" => 1e-6,
        "millisecond" => 1e-3,
        "second" | "sec" => 1.,
        "minute" | "min" => 60.,
        "hour" => 3600.,
        "day" => 86400.,
        "week" => 604800.,
        _ => return None,
    })
}
fn moment(v: &Cell) -> Option<DateTime<Utc>> {
    let Cell::Text(s) = v else { return None };
    // "now" is a keyword of the time functions, not a stored value.
    if s == "now" { None } else { time(s).ok() }
}
/// Seconds since the epoch of a timestamp, or the length of an interval.
pub(super) fn epoch(v: &Cell) -> Result<f64> {
    match v {
        Cell::Integer(_) | Cell::Real(_) => v.number(),
        _ => moment(v)
            .map(|t| t.timestamp_micros() as f64 / 1e6)
            .ok_or_else(|| invalid("timestamp or interval")),
    }
}
/// `+` and `-` on a timestamp or a JSON document held in a parameter; `None`
/// when the operands are neither.
pub(super) fn temporal(a: &Cell, b: &Cell, minus: bool) -> Option<Result<Cell>> {
    let Cell::Text(text) = a else {
        return if minus || moment(b).is_none() {
            None
        } else {
            temporal(b, a, false)
        };
    };
    let Some(t) = moment(a) else {
        // `$1::jsonb - 'key'`: the planner drops the cast, but no number
        // starts with a brace or a bracket.
        return (minus && matches!(b, Cell::Text(_)) && text.starts_with(['{', '[']))
            .then(|| modify(a, b, true));
    };
    let date = text.len() == 10;
    let secs = match b {
        Cell::Real(secs) => *secs,
        Cell::Integer(days) if date => *days as f64 * 86400.,
        Cell::Text(s) => {
            if let Some(other) = moment(b) {
                return minus.then(|| {
                    (t - other)
                        .num_microseconds()
                        .map(|n| (n as f64 / 1e6).encode())
                        .ok_or_else(|| invalid("time overflow"))
                });
            }
            match interval(s) {
                Ok(secs) => secs,
                Err(e) => return Some(Err(e)),
            }
        }
        _ => return None,
    };
    let micros = if minus { -secs } else { secs } * 1e6;
    if micros.abs() > 9e18 {
        return Some(Err(invalid("time overflow")));
    }
    let Some(t) = t.checked_add_signed(chrono::Duration::microseconds(micros.round() as i64))
    else {
        return Some(Err(invalid("time overflow")));
    };
    Some(Ok(if date && secs % 86400. == 0. {
        t.date_naive().to_string().encode()
    } else {
        t.encode()
    }))
}
/// One element (`a[n]`) or a slice (`a[n:m]`) of an array; both count from 1.
pub(super) fn slice(array: &Cell, from: Option<Cell>, to: Option<Cell>) -> Result<Cell> {
    if array.null()
        || [&from, &to]
            .iter()
            .any(|v| v.as_ref().is_some_and(Cell::null))
    {
        return Ok(Cell::Null);
    }
    let Json::Array(items) = json_value(array)? else {
        return Err(invalid("subscript of a non-array"));
    };
    let bound = |v: Option<Cell>, or: i64| v.map_or(Ok(or), |v| i64::decode(&v));
    let (from, to) = (bound(from, 1)?.max(1), bound(to, i64::MAX)?);
    Ok(Json::Array(
        items
            .into_iter()
            .zip(1..)
            .filter(|(_, i)| (from..=to).contains(i))
            .map(|(v, _)| v)
            .collect(),
    )
    .to_string()
    .encode())
}
pub(super) fn apply(key: &str, vs: &[Cell], exprs: &[&Expr]) -> Result<Cell> {
    let get = |i: usize| {
        vs.get(i)
            .ok_or_else(|| invalid(format!("argument {i} to {key}")))
    };
    if key == "current_date" {
        return Ok(Utc::now().date_naive().to_string().encode());
    }
    if key == "json_array" {
        return Ok(Json::Array(
            vs.iter()
                .zip(exprs)
                .map(|(v, e)| arg(v, e))
                .collect::<Result<_>>()?,
        )
        .to_string()
        .encode());
    }
    if key == "json_object" {
        let mut obj = serde_json::Map::new();
        for i in (0..vs.len()).step_by(2) {
            obj.insert(get(i)?.text()?, arg(get(i + 1)?, exprs[i + 1])?);
        }
        return Ok(Json::Object(obj).to_string().encode());
    }
    let v = get(0)?;
    if key == "concat_ws" {
        if v.null() {
            return Ok(Cell::Null);
        }
        return Ok(vs[1..]
            .iter()
            .filter(|v| !v.null())
            .map(Cell::text)
            .collect::<Result<Vec<_>>>()?
            .join(&v.text()?)
            .encode());
    }
    if key == "json_quote" {
        return Ok(raw(v).to_string().encode());
    }
    if key == "nullif" {
        return Ok(if v.same(get(1)?) {
            Cell::Null
        } else {
            v.clone()
        });
    }
    if v.null() || key != "json_set" && vs.iter().any(Cell::null) {
        return Ok(Cell::Null);
    }
    Ok(match key {
        "lower" => v.text()?.to_lowercase().encode(),
        "upper" => v.text()?.to_uppercase().encode(),
        "octet_length" => match v {
            Cell::Blob(b) => b.len().encode(),
            _ => v.text()?.len().encode(),
        },
        "length" => match v {
            Cell::Blob(b) => b.len().encode(),
            _ => v.text()?.chars().count().encode(),
        },
        "trim" | "rtrim" | "ltrim" => {
            let chars = vs
                .get(1)
                .map(Cell::text)
                .transpose()?
                .unwrap_or_else(|| " ".into());
            let remove = |c: char| chars.contains(c);
            let text = v.text()?;
            match key {
                "ltrim" => text.trim_start_matches(remove),
                "rtrim" => text.trim_end_matches(remove),
                _ => text.trim_matches(remove),
            }
            .encode()
        }
        "replace" => v
            .text()?
            .replace(&get(1)?.text()?, &get(2)?.text()?)
            .encode(),
        "substr" | "substring" => {
            get(1)?;
            substr(vs)?
        }
        "instr" => {
            let s = v.text()?;
            s.find(&get(1)?.text()?)
                .map_or(0, |i| s[..i].chars().count() + 1)
                .encode()
        }
        #[cfg(any(test, feature = "test-support"))]
        "printf" => {
            let pattern = v.text()?;
            let width = pattern
                .strip_prefix("%0")
                .and_then(|p| p.strip_suffix('d'))
                .and_then(|p| p.parse::<usize>().ok())
                .filter(|w| *w <= 128)
                .ok_or_else(|| invalid("number format"))?;
            format!("{:0width$}", i64::decode(get(1)?)?).encode()
        }
        "repeat" => {
            let text = v.text()?;
            let count = usize::decode(get(1)?)?;
            if count > 65536 || text.len().saturating_mul(count) > 65536 {
                return Err(invalid("repeat limit"));
            }
            text.repeat(count).encode()
        }
        "min" => vs.iter().min_by(|x, y| x.cmp_value(y)).unwrap().clone(),
        "max" => vs.iter().max_by(|x, y| x.cmp_value(y)).unwrap().clone(),
        "hex" => match v {
            Cell::Blob(b) => hex::encode_upper(b).encode(),
            _ => hex::encode_upper(v.text()?).encode(),
        },
        "unhex" => Cell::Blob(hex::decode(v.text()?).map_err(invalid)?),
        "unixepoch" => time(&v.text()?)?.timestamp().encode(),
        "julianday" => (time(&v.text()?)?.timestamp_micros() as f64 / 86400e6 + 2440587.5).encode(),
        "strftime" => {
            let mut t = time(&get(1)?.text()?)?;
            for a in &vs[2..] {
                t = shift(t, &a.text()?)?
            }
            t.encode()
        }
        "json_valid" => json_value(v).is_ok().encode(),
        "json" => json_value(v)?.to_string().encode(),
        "json_extract" => extract(v, get(1)?, false)?,
        "json_type" | "json_array_length" => {
            let j = json_value(v)?;
            let value = if let Some(k) = vs.get(1) {
                let Some(item) = path(&j, k)? else {
                    return Ok(Cell::Null);
                };
                item
            } else {
                &j
            };
            if key == "json_array_length" {
                value.as_array().map_or(0, Vec::len).encode()
            } else {
                match value {
                    Json::Number(x) if x.is_f64() => "real",
                    Json::Number(_) => "integer",
                    Json::Null => "null",
                    Json::Array(_) => "array",
                    Json::Object(_) => "object",
                    Json::Bool(true) => "true",
                    Json::Bool(false) => "false",
                    Json::String(_) => "text",
                }
                .encode()
            }
        }
        "json_patch" => {
            let mut j = json_value(v)?;
            patch(&mut j, json_value(get(1)?)?);
            j.to_string().encode()
        }
        "jsonb_set" => {
            let mut j = json_value(v)?;
            let keys = get(1)?.text()?;
            let keys = keys.trim_matches(['{', '}']);
            let value = document_value(get(2)?, exprs[2])?;
            let create = vs.get(3).is_none_or(Cell::truth);
            set_path(
                &mut j,
                keys.split(',').map(|k| k.trim().trim_matches('"')),
                value,
                create,
            );
            j.to_string().encode()
        }
        "json_remove" | "json_set" => {
            let mut j = json_value(v)?;
            let remove = key == "json_remove";
            for i in (1..vs.len()).step_by(if remove { 1 } else { 2 }) {
                let key = get(i)?.text()?;
                let mut parts = key.trim_start_matches("$.").split('.').peekable();
                let mut node = &mut j;
                while let Some(k) = parts.next() {
                    if node.is_null() && !remove {
                        *node = json!({})
                    }
                    let Some(map) = node.as_object_mut() else {
                        break;
                    };
                    if parts.peek().is_none() {
                        if remove {
                            map.remove(k);
                        } else {
                            map.insert(k.into(), arg(get(i + 1)?, exprs[i + 1])?);
                        }
                        break;
                    }
                    if remove && !map.contains_key(k) {
                        break;
                    }
                    node = map.entry(k).or_insert(json!({}));
                }
            }
            j.to_string().encode()
        }
        "registry_locks_tag" => {
            let policy = json_value(v)?;
            let patterns = policy
                .get("immutableTags")
                .and_then(Json::as_array)
                .ok_or_else(|| invalid("invalid OCI tag rules"))?;
            let tag = get(1)?.text()?;
            let mut locked = false;
            for glob in patterns {
                let pattern = glob
                    .as_str()
                    .ok_or_else(|| invalid("invalid OCI tag pattern"))?;
                let escaped = regex::escape(pattern)
                    .replace(r"\*", ".*")
                    .replace(r"\?", ".");
                if crate::pattern::pattern_matches(&format!("^{escaped}$"), &tag)
                    .map_err(invalid)?
                {
                    locked = true;
                    break;
                }
            }
            locked.encode()
        }
        // The guard of a purged version reports a duplicate key, which callers
        // answer with a conflict.
        "registry_raise" => {
            return Err(match v.text()?.as_str() {
                key @ "mcp_version_tombstones" => Error::constraint(
                    "23505",
                    key,
                    &format!("duplicate key value violates unique constraint \"{key}\""),
                ),
                message => Error::fault("23514", message),
            });
        }
        _ => return Err(invalid(format!("unsupported function {key}"))),
    })
}

// Decide from the schema and expression, never from a string that happens
// to look like JSON. In particular concatenating two path strings must stay text.
pub(super) fn document(c: &Context, e: &Expr) -> bool {
    match e {
        Expr::Nested(inner) => return document(c, inner),
        Expr::BinaryOp {
            op: BinaryOperator::Arrow,
            ..
        } => return true,
        Expr::BinaryOp {
            op: BinaryOperator::Minus | BinaryOperator::StringConcat,
            left,
            ..
        } => return document(c, left),
        Expr::Function(f) => {
            return match name(&f.name).as_str() {
                "json" | "json_object" | "json_array" | "json_set" | "jsonb_set" | "json_patch"
                | "json_quote" => true,
                "coalesce" => eval::args(f).is_ok_and(|args| args.iter().any(|e| document(c, e))),
                _ => false,
            };
        }
        _ => {}
    }
    column_type(c, e).is_some_and(|ty| ty.starts_with("json") || ty.starts_with('_'))
}

/// The declared type of the column `e` names, if it names one.
fn column_type(c: &Context, e: &Expr) -> Option<&'static str> {
    let (alias, field) = match e {
        Expr::Nested(inner) => return column_type(c, inner),
        Expr::Identifier(id) => (None, id.value.as_str()),
        Expr::CompoundIdentifier(ids) if ids.len() == 2 => {
            (Some(ids[0].value.as_str()), ids[1].value.as_str())
        }
        _ => return None,
    };
    let b = c.bindings.iter().rev().find(|b| {
        alias.is_none_or(|a| b.alias.eq_ignore_ascii_case(a))
            && b.names.iter().any(|n| n.eq_ignore_ascii_case(field))
    })?;
    let (table, _) = CAT
        .tables
        .iter()
        .find(|(_, t)| Arc::ptr_eq(&t.fields, &b.names))?;
    crate::archive::SCHEMA[table].get(field).map(String::as_str)
}

/// A plain PostgreSQL array literal such as `{read,write}`, as the list the store
/// keeps. Quoted items are left alone.
pub(super) fn array_literal(s: &str) -> Option<Cell> {
    let items = s.strip_prefix('{')?.strip_suffix('}')?;
    if items.contains(['"', '\\']) {
        return None;
    }
    Some(
        items
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect::<Vec<String>>()
            .encode(),
    )
}

/// Text spelled like an array literal. Beside an array column it stands for a
/// list ([`comparable`]), so an index on the stored text cannot look it up.
pub(super) fn literal(v: &Cell) -> bool {
    matches!(v, Cell::Text(s) if s.starts_with('{') && s.ends_with('}'))
}

/// The two sides of a comparison. Beside an array column, `'{}'` is the empty
/// list and not a text: `actions <> '{}'` decides who may see a repository.
pub(super) fn comparable(c: &Context, sides: [(&Expr, Cell); 2]) -> [Cell; 2] {
    let [(l, a), (r, b)] = sides;
    if !(literal(&a) || literal(&b))
        || ![l, r]
            .iter()
            .any(|e| matches!(column_type(c, e), Some("_text" | "_varchar")))
    {
        return [a, b];
    }
    [a, b].map(|v| match &v {
        Cell::Text(s) => array_literal(s).unwrap_or(v),
        _ => v,
    })
}

pub(super) fn modify(base: &Cell, operand: &Cell, remove: bool) -> Result<Cell> {
    if base.null() || operand.null() {
        return Ok(Cell::Null);
    }
    let mut left = json_value(base)?;
    if remove {
        let key = operand.text()?;
        match &mut left {
            Json::Object(map) => {
                map.remove(&key);
            }
            Json::Array(values) => values.retain(|v| v.as_str() != Some(&key)),
            _ => return Err(invalid("document key removal requires an array or object")),
        }
    } else {
        let right = json_value(operand)?;
        // Object concatenation replaces keys at one level and preserves JSON null.
        // A merge patch would remove those keys and recursively merge children.
        match (&mut left, right) {
            (Json::Object(map), Json::Object(add)) => map.extend(add),
            (Json::Array(values), Json::Array(add)) => values.extend(add),
            (Json::Array(values), v) => values.push(v),
            (v, Json::Array(mut values)) => {
                values.insert(0, v.take());
                *v = Json::Array(values);
            }
            (v, other) => *v = Json::Array(vec![v.take(), other]),
        }
    }
    Ok(left.to_string().encode())
}
