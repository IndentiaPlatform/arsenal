//! The AQL text (`items.find(...)...`) as a pure AST (PLAN phase 4, REQ-CLI-014..022).
//!
//! Every primary domain parses ([`super::domains`]); the criteria of
//! `items` are read here, those of other domains by their loaders. The criteria JSON is read through
//! [`Json`], a tiny JSON model whose objects keep every key in order:
//! the CLI repeats keys (two `"$or"` in one object) and each occurrence is a
//! further AND condition (REQ-CLI-016), which a map-based JSON reader loses.

use std::fmt;

use chrono::Utc;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use super::dates;
use super::domains::{check_complete, keys_of, new_value_of, parse_head, Head};
pub use super::domains::{Action, Domain};
pub use super::fields_ext::StatField;
use super::fields_ext::ALL_STATS;

/// The default (and maximum) number of returned items (REQ-CLI-020).
pub const DEFAULT_LIMIT: u64 = 500_000;

/// Longest accepted query text (DEEP-REST-011).
pub const MAX_QUERY_LEN: usize = 6000;

/// Longest value one criterion compares against (R26: the wildcard matcher
/// runs once per candidate item).
pub const MAX_PATTERN_LEN: usize = 1024;

/// JSON with ordered, possibly repeated object keys.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Json;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Json, E> {
                Ok(Json::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Json, E> {
                Ok(Json::Num(v as f64))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Json, E> {
                Ok(Json::Num(v as f64))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Json, E> {
                Ok(Json::Num(v))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Json, E> {
                Ok(Json::Str(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Json, E> {
                Ok(Json::Str(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Json, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = a.next_element()? {
                    out.push(v);
                }
                Ok(Json::Arr(out))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Json, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = a.next_entry::<String, Json>()? {
                    out.push((k, v));
                }
                Ok(Json::Obj(out))
            }
        }
        d.deserialize_any(V)
    }
}

/// An item field a criterion, `include` or `sort` may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Repo,
    Path,
    Name,
    Type,
    Size,
    Created,
    Modified,
    Md5,
    Sha1,
    Sha256,
    /// Path segments below the root (REQ-AF-SEARCH-006).
    Depth,
    CreatedBy,
    ModifiedBy,
    /// `modified` under its own name.
    Updated,
    OriginalMd5,
    OriginalSha1,
    /// The virtual repositories containing the item's repository
    /// (REQ-AF-SEARCH-017).
    VirtualRepos,
    /// `stat.<field>`: a download counter (REQ-AF-SEARCH-007, 008).
    Stat(StatField),
}

impl Field {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "repo" => Self::Repo,
            "path" => Self::Path,
            "name" => Self::Name,
            "type" => Self::Type,
            "size" => Self::Size,
            "created" => Self::Created,
            "modified" => Self::Modified,
            "updated" => Self::Updated,
            "actual_md5" => Self::Md5,
            "actual_sha1" => Self::Sha1,
            "original_md5" => Self::OriginalMd5,
            "original_sha1" => Self::OriginalSha1,
            "sha256" => Self::Sha256,
            "depth" => Self::Depth,
            "created_by" => Self::CreatedBy,
            "modified_by" => Self::ModifiedBy,
            "virtual_repos" => Self::VirtualRepos,
            _ => Self::Stat(StatField::parse(s.strip_prefix("stat.")?)?),
        })
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Repo => "repo",
            Self::Path => "path",
            Self::Name => "name",
            Self::Type => "type",
            Self::Size => "size",
            Self::Created => "created",
            Self::Modified => "modified",
            Self::Md5 => "actual_md5",
            Self::Sha1 => "actual_sha1",
            Self::Sha256 => "sha256",
            Self::Depth => "depth",
            Self::CreatedBy => "created_by",
            Self::ModifiedBy => "modified_by",
            Self::Updated => "updated",
            Self::OriginalMd5 => "original_md5",
            Self::OriginalSha1 => "original_sha1",
            Self::VirtualRepos => "virtual_repos",
            Self::Stat(s) => s.key(),
        }
    }
}

/// A comparison operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Match,
    NMatch,
    Gt,
    Gte,
    Lt,
    Lte,
}

impl Op {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "$eq" => Self::Eq,
            "$ne" => Self::Ne,
            "$match" => Self::Match,
            "$nmatch" => Self::NMatch,
            "$gt" => Self::Gt,
            "$gte" => Self::Gte,
            "$lt" => Self::Lt,
            "$lte" => Self::Lte,
            _ => return None,
        })
    }
}

/// What a criterion compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    Field(Field),
    /// `@<key>`: an item property.
    Property(String),
    /// `artifact.module.build.name`.
    BuildName,
    /// `artifact.module.build.number`.
    BuildNumber,
    /// `dependency.module.build.name` (REQ-AF-BUILDS-014).
    DepBuildName,
    /// `dependency.module.build.number`.
    DepBuildNumber,
    /// A field of a related or non-`items` domain, by its full key
    /// (`artifact.name`, `build.property.key`; PLAN-core 4.1.5). On
    /// `items` it names a relation the fork does not record, so it holds
    /// no value.
    Related(String),
}

impl Subject {
    /// Whether it names a build an item belongs to (as artifact or dependency).
    pub fn is_build(&self) -> bool {
        matches!(
            self,
            Self::BuildName | Self::BuildNumber | Self::DepBuildName | Self::DepBuildNumber
        )
    }
}

/// The criteria tree.
#[derive(Debug, Clone, PartialEq)]
pub enum Criteria {
    And(Vec<Criteria>),
    Or(Vec<Criteria>),
    /// `$msp`: the property criteria must all hold for ONE property of the
    /// item (REQ-AF-SEARCH-004); field criteria inside hold for the item.
    Msp(Vec<Criteria>),
    Cmp(Subject, Op, String),
}

impl Criteria {
    /// Whether any criterion names `type` (REQ-CLI-018: without one, only
    /// files match).
    pub fn mentions_type(&self) -> bool {
        match self {
            Self::And(c) | Self::Or(c) | Self::Msp(c) => c.iter().any(Self::mentions_type),
            Self::Cmp(s, ..) => *s == Subject::Field(Field::Type),
        }
    }
}

/// Sort direction and fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    pub desc: bool,
    pub fields: Vec<Field>,
}

/// What `.include(...)` asked for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Include {
    pub fields: Vec<Field>,
    pub properties: bool,
    /// Property values too, not just keys (`"property.key"` alone names
    /// keys only, REQ-AF-SEARCH-007).
    pub property_values: bool,
}

/// A parsed `<domain>.<action>(...)` query.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    /// The primary domain (PLAN-core 4.1.1); `items` unless named otherwise.
    pub domain: Domain,
    /// `find`, `items.delete` or `properties.update` with its keys and value.
    pub action: Action,
    /// The criteria of a domain other than `items`, unread until that
    /// domain's loader interprets them (PLAN-core 4.1.5).
    pub domain_criteria: Option<Json>,
    /// `.include(...)` of a non-`items` domain, as written.
    pub domain_include: Option<Vec<String>>,
    /// `.sort(...)` of a non-`items` domain: descending, and the fields as
    /// written.
    pub domain_sort: Option<(bool, Vec<String>)>,
    pub criteria: Criteria,
    pub include: Option<Include>,
    pub sort: Option<Sort>,
    pub offset: u64,
    pub limit: Option<u64>,
}

type PResult<T> = Result<T, String>;

fn fail<T>(msg: impl Into<String>) -> PResult<T> {
    Err(format!("Failed to parse query: {}", msg.into()))
}

/// Parse the AQL text.
pub fn parse(text: &str) -> PResult<Query> {
    let text = text.trim();
    if text.len() > MAX_QUERY_LEN {
        return Err(format!(
            "AQL query is too long: it exceeds the maximum length of {MAX_QUERY_LEN} characters"
        ));
    }
    let Head {
        domain,
        mut action,
        rest,
    } = parse_head(text)?;
    let (arg, mut rest) = call_args(rest)?;
    let json = if arg.trim().is_empty() {
        None
    } else {
        Some(serde_json::from_str::<Json>(arg).or_else(|e| fail(e.to_string()))?)
    };
    let (criteria, domain_criteria) = match (domain, json) {
        (Domain::Items, Some(j)) => (criteria_of(&j)?, None),
        (_, j) => (Criteria::And(vec![]), j),
    };
    let mut q = Query {
        domain,
        action: Action::Find,
        domain_criteria,
        domain_include: None,
        domain_sort: None,
        criteria,
        include: None,
        sort: None,
        offset: 0,
        limit: None,
    };
    let (mut saw_keys, mut saw_value) = (false, false);
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let Some(r) = rest.strip_prefix('.') else {
            return fail(format!("unexpected '{rest}'"));
        };
        let r = r.trim_start();
        let name_len = r
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(r.len());
        let (name, r) = r.split_at(name_len);
        let (arg, r) = call_args(r)?;
        rest = r;
        match name {
            "include" if domain != Domain::Items => q.domain_include = Some(raw_list(arg)?),
            "sort" if domain != Domain::Items => q.domain_sort = Some(raw_sort(arg)?),
            "include" => q.include = Some(include_of(arg)?),
            "sort" => q.sort = Some(sort_of(arg)?),
            "offset" => q.offset = number_of(arg)?,
            "limit" => q.limit = Some(number_of(arg)?),
            "distinct" => {}
            "keys" if !saw_keys => {
                if let Action::Update { keys, .. } = &mut action {
                    *keys = keys_of(arg)?;
                    saw_keys = true;
                } else {
                    return fail("keys(...) belongs to properties.update");
                }
            }
            "newValue" if !saw_value => {
                if let Action::Update { new_value, .. } = &mut action {
                    *new_value = new_value_of(arg)?;
                    saw_value = true;
                } else {
                    return fail("newValue(...) belongs to properties.update");
                }
            }
            // REQ-LATER-MISC-034: accepted and ignored (observed: "true" still writes).
            "dryRun" if matches!(action, Action::Update { .. }) => {}
            other => return fail(format!("unsupported method '{other}'")),
        }
    }
    check_complete(&action, saw_keys, saw_value)?;
    q.action = action;
    if q.domain == Domain::Items {
        check_sort_fields(&q)?;
    }
    Ok(q)
}

/// REQ-AF-SEARCH-016: the refusal of a non-admin `items` query whose
/// result lacks `repo`, `path` or `name`, worded as on the original.
pub const IDENTITY_FIELDS_MESSAGE: &str =
    "For permissions reasons AQL items domain demands the following fields: repo, path and name.";

/// Whether an `items` query returns `repo`, `path` and `name` (the
/// `.include` list, or the default fields without one), which a non-admin
/// caller's query must (REQ-AF-SEARCH-016).
pub fn returns_identity(q: &Query) -> bool {
    let returned: &[Field] = match &q.include {
        Some(inc) => &inc.fields,
        None => &DEFAULT_FIELDS,
    };
    [Field::Repo, Field::Path, Field::Name]
        .iter()
        .all(|f| returned.contains(f))
}

/// REQ-AF-SEARCH-014: an `items` query sorts only on fields it returns
/// (the `.include` list, or the default fields without one).
fn check_sort_fields(q: &Query) -> PResult<()> {
    let Some(sort) = &q.sort else {
        return Ok(());
    };
    let returned: &[Field] = match &q.include {
        Some(inc) => &inc.fields,
        None => &DEFAULT_FIELDS,
    };
    if sort.fields.iter().all(|f| returned.contains(f)) {
        Ok(())
    } else {
        Err("Only the result fields are allowed to use in the sort section".into())
    }
}

/// `( ... )` at the start of `s` (after whitespace): the text between the
/// parentheses and what follows. Parentheses inside JSON strings are
/// skipped.
fn call_args(s: &str) -> PResult<(&str, &str)> {
    let s = s.trim_start();
    let Some(body) = s.strip_prefix('(') else {
        return fail("expected '('");
    };
    let (mut in_str, mut escaped, mut depth) = (false, false, 0usize);
    for (i, c) in body.char_indices() {
        if in_str {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' => depth += 1,
            ')' if depth == 0 => return Ok((&body[..i], &body[i + 1..])),
            ')' => depth -= 1,
            _ => {}
        }
    }
    fail("missing ')'")
}

/// The operand of `op`. Only wildcard operands (`$match`, `$nmatch`) are
/// capped at [`MAX_PATTERN_LEN`] (R26); other values compare by equality or
/// order, and are bounded by [`MAX_QUERY_LEN`] alone (REQ-AF-SEARCH-013).
fn operand(op: Op, j: &Json) -> PResult<String> {
    let v = scalar_text(j)?;
    if matches!(op, Op::Match | Op::NMatch) && v.chars().count() > MAX_PATTERN_LEN {
        return fail(format!(
            "a value exceeds the maximum length of {MAX_PATTERN_LEN} characters"
        ));
    }
    Ok(v)
}

fn scalar_text(j: &Json) -> PResult<String> {
    match j {
        Json::Str(s) => Ok(s.clone()),
        Json::Num(n) if n.fract() == 0.0 => Ok(format!("{}", *n as i64)),
        Json::Num(n) => Ok(n.to_string()),
        Json::Bool(b) => Ok(b.to_string()),
        Json::Null => Ok(String::new()),
        _ => fail("expected a value"),
    }
}

fn subject_of(key: &str) -> PResult<Subject> {
    if let Some(p) = key.strip_prefix('@') {
        return Ok(Subject::Property(p.to_string()));
    }
    let key = key.strip_prefix("item.").unwrap_or(key);
    match key {
        "artifact.module.build.name" => Ok(Subject::BuildName),
        "artifact.module.build.number" => Ok(Subject::BuildNumber),
        "dependency.module.build.name" => Ok(Subject::DepBuildName),
        "dependency.module.build.number" => Ok(Subject::DepBuildNumber),
        // REQ-AF-SEARCH-035: item relations to build and release rows.
        _ if RELATED_FROM_ITEMS
            .iter()
            .any(|p| key.strip_prefix(p).is_some_and(|r| r.starts_with('.'))) =>
        {
            Ok(Subject::Related(key.to_string()))
        }
        _ => Field::parse(key)
            .map(Subject::Field)
            .ok_or_else(|| format!("Failed to parse query: unknown field '{key}'")),
    }
}

/// The domains an `items` criterion may reach through a relation.
const RELATED_FROM_ITEMS: [&str; 5] = [
    "artifact",
    "dependency",
    "module",
    "release",
    "release_artifact",
];

/// A criterion key resolved to what it compares.
pub type Resolver<'a> = &'a dyn Fn(&str) -> PResult<Subject>;

/// The criteria of one JSON value: an object (all entries ANDed) or a
/// `$and`/`$or` operand list.
pub fn criteria_of(j: &Json) -> PResult<Criteria> {
    criteria_with(j, &subject_of)
}

/// [`criteria_of`] with the keys resolved by `resolve` (the non-`items`
/// domains name their own fields, PLAN-core 4.1.5).
pub fn criteria_with(j: &Json, resolve: Resolver) -> PResult<Criteria> {
    let Json::Obj(entries) = j else {
        return fail("criteria must be an object");
    };
    let mut all = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        all.push(entry_of(k, v, resolve)?);
    }
    Ok(match all.len() {
        1 => all.pop().expect("one"),
        _ => Criteria::And(all),
    })
}

/// One operand of a `$and`/`$or` list. The original joins the entries of an
/// operand object with the list's own operator, so `"$or":[{"path":{"$nmatch":"*"},
/// "name":{"$nmatch":"*.bin"}}]` (what `jf --exclusions` sends) means "path OR name
/// does not match", not AND.
fn operand_of(j: &Json, or: bool, resolve: Resolver) -> PResult<Criteria> {
    match (criteria_with(j, resolve)?, or) {
        (Criteria::And(all), true) if matches!(j, Json::Obj(e) if e.len() > 1) => {
            Ok(Criteria::Or(all))
        }
        (c, _) => Ok(c),
    }
}

fn entry_of(key: &str, v: &Json, resolve: Resolver) -> PResult<Criteria> {
    match key {
        "$and" | "$or" | "$msp" => {
            let items = match v {
                Json::Arr(a) => a
                    .iter()
                    .map(|j| operand_of(j, key == "$or", resolve))
                    .collect::<PResult<Vec<_>>>()?,
                Json::Obj(_) => vec![operand_of(v, key == "$or", resolve)?],
                _ => return fail(format!("{key} needs an array")),
            };
            Ok(match key {
                "$and" => Criteria::And(items),
                "$or" => Criteria::Or(items),
                _ => Criteria::Msp(items),
            })
        }
        _ => {
            let subject = resolve(key)?;
            match v {
                Json::Obj(ops) => {
                    let mut all = Vec::with_capacity(ops.len());
                    for (op, val) in ops {
                        // `$last` / `$before`: a comparison against the
                        // cutoff now minus the period (REQ-AF-SEARCH-003).
                        let relative = match op.as_str() {
                            "$last" => Some(Op::Gte),
                            "$before" => Some(Op::Lt),
                            _ => None,
                        };
                        if let Some(cmp) = relative {
                            let cut = dates::cutoff_iso(Utc::now(), &scalar_text(val)?)?;
                            all.push(Criteria::Cmp(subject.clone(), cmp, cut));
                            continue;
                        }
                        let op = Op::parse(op).ok_or_else(|| {
                            format!("Failed to parse query: unknown operator '{op}'")
                        })?;
                        all.push(Criteria::Cmp(subject.clone(), op, operand(op, val)?));
                    }
                    Ok(match all.len() {
                        1 => all.pop().expect("one"),
                        _ => Criteria::And(all),
                    })
                }
                other => Ok(Criteria::Cmp(subject, Op::Eq, operand(Op::Eq, other)?)),
            }
        }
    }
}

fn include_of(arg: &str) -> PResult<Include> {
    let list: Vec<String> =
        serde_json::from_str(&format!("[{arg}]")).or_else(|e| fail(e.to_string()))?;
    let mut inc = Include::default();
    let add = |inc: &mut Include, field: Field| {
        if !inc.fields.contains(&field) {
            inc.fields.push(field);
        }
    };
    for f in list {
        let f = f.strip_prefix("item.").unwrap_or(&f);
        if f.starts_with("archive.") {
            // REQ-AF-SEARCH-012: the archive domain is gone.
            return fail(format!("unknown field '{f}'"));
        }
        if f == "*" {
            ALL_FIELDS.into_iter().for_each(|x| add(&mut inc, x));
        } else if f == "property.key" {
            inc.properties = true;
        } else if f == "property" || f.starts_with("property.") || f.starts_with('@') {
            inc.properties = true;
            inc.property_values = true;
        } else if f == "stat" || f == "stat.*" {
            ALL_STATS
                .into_iter()
                .for_each(|s| add(&mut inc, Field::Stat(s)));
        } else if let Some(field) = Field::parse(f) {
            add(&mut inc, field);
        } else if f.starts_with("stat.") {
            // REQ-LATER-MISC-004: an unknown statistics field is refused.
            return fail(format!("unknown field '{f}'"));
        }
        // Other related-domain fields (artifact.*, ...) are not served.
    }
    Ok(inc)
}

/// The fields an `items` row carries without `.include` (REQ-CLI-019).
pub const DEFAULT_FIELDS: [Field; 7] = [
    Field::Repo,
    Field::Path,
    Field::Name,
    Field::Type,
    Field::Size,
    Field::Created,
    Field::Modified,
];

/// Every field, in output order.
pub const ALL_FIELDS: [Field; 16] = [
    Field::Repo,
    Field::Path,
    Field::Name,
    Field::Type,
    Field::Size,
    Field::Created,
    Field::Modified,
    Field::Md5,
    Field::Sha1,
    Field::Sha256,
    Field::Depth,
    Field::CreatedBy,
    Field::ModifiedBy,
    Field::Updated,
    Field::OriginalMd5,
    Field::OriginalSha1,
];

/// The quoted names of an `.include(...)` of a non-`items` domain.
fn raw_list(arg: &str) -> PResult<Vec<String>> {
    serde_json::from_str(&format!("[{arg}]")).or_else(|e| fail(e.to_string()))
}

/// `{"$asc"|"$desc":[...]}` of a non-`items` domain, the fields as written.
fn raw_sort(arg: &str) -> PResult<(bool, Vec<String>)> {
    #[derive(serde::Deserialize)]
    struct S {
        #[serde(rename = "$asc")]
        asc: Option<Vec<String>>,
        #[serde(rename = "$desc")]
        desc: Option<Vec<String>>,
    }
    match serde_json::from_str::<S>(arg).or_else(|e| fail(e.to_string()))? {
        S {
            asc: Some(f),
            desc: None,
        } => Ok((false, f)),
        S {
            asc: None,
            desc: Some(f),
        } => Ok((true, f)),
        _ => fail("sort needs {\"$asc\"|\"$desc\":[...]}"),
    }
}

fn sort_of(arg: &str) -> PResult<Sort> {
    let json: Json = serde_json::from_str(arg).or_else(|e| fail(e.to_string()))?;
    let Json::Obj(entries) = json else {
        return fail("sort needs an object");
    };
    let Some((dir, Json::Arr(fields))) = entries.into_iter().next() else {
        return fail("sort needs {\"$asc\"|\"$desc\":[...]}");
    };
    let desc = match dir.as_str() {
        "$asc" => false,
        "$desc" => true,
        other => return fail(format!("unknown sort direction '{other}'")),
    };
    let fields = fields
        .iter()
        .map(|f| match f {
            Json::Str(s) => Field::parse(s.strip_prefix("item.").unwrap_or(s))
                .ok_or_else(|| format!("Failed to parse query: unknown sort field '{s}'")),
            _ => fail("sort fields are strings"),
        })
        .collect::<PResult<Vec<_>>>()?;
    Ok(Sort { desc, fields })
}

fn number_of(arg: &str) -> PResult<u64> {
    arg.trim()
        .parse()
        .or_else(|_| fail(format!("'{}' is not a number", arg.trim())))
}

/// AQL wildcard match: `*` any run (including `/`), `?` exactly one
/// character.
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn cmp(f: Field, op: Op, v: &str) -> Criteria {
        Criteria::Cmp(Subject::Field(f), op, v.into())
    }

    #[test]
    fn identity_fields_are_required_of_restricted_callers() {
        let q = |text: &str| parse(text).unwrap();
        assert!(returns_identity(&q(r#"items.find({"repo":"r"})"#)));
        assert!(returns_identity(&q(
            r#"items.find().include("repo","path","name","size")"#
        )));
        assert!(returns_identity(&q(r#"items.find().include("*")"#)));
        assert!(!returns_identity(&q(r#"items.find().include("name")"#)));
        assert!(!returns_identity(&q(
            r#"items.find().include("repo","name","@color")"#
        )));
        assert!(!returns_identity(&q(r#"items.find().include("@color")"#)));
    }

    #[test]
    fn other_domains_keep_their_criteria_for_their_loader() {
        let q = parse(r#"properties.find({"item.repo":"r","key":"color"})"#).unwrap();
        assert_eq!(q.domain, Domain::Properties);
        assert_eq!(q.criteria, Criteria::And(vec![]));
        assert!(matches!(q.domain_criteria, Some(Json::Obj(ref e)) if e.len() == 2));
        let q = parse("items.find()").unwrap();
        assert_eq!((q.domain, q.action), (Domain::Items, Action::Find));
        assert!(q.domain_criteria.is_none());
        assert!(parse("build.find({})")
            .unwrap_err()
            .starts_with("Failed to parse query"));
    }

    #[test]
    fn items_delete_parses_like_a_find() {
        let q = parse(r#"items.delete({"repo":"r","name":"b.jar"})"#).unwrap();
        assert_eq!(q.action, Action::Delete);
        assert_eq!(
            q.criteria,
            Criteria::And(vec![
                cmp(Field::Repo, Op::Eq, "r"),
                cmp(Field::Name, Op::Eq, "b.jar")
            ])
        );
    }

    #[test]
    fn properties_update_accepts_and_ignores_dry_run() {
        for d in ["true", "false"] {
            let q = parse(&format!(
                r#"properties.update({{"item.repo":"r"}}).keys("k").newValue("v").dryRun("{d}")"#
            ))
            .unwrap();
            assert!(matches!(q.action, Action::Update { .. }));
        }
        assert!(parse(r#"items.find({"repo":"r"}).dryRun("true")"#).is_err());
    }

    #[test]
    fn properties_update_reads_keys_and_new_value() {
        let q = parse(r#"properties.update({"item.repo":"r"}).keys("k1","k2").newValue("nv")"#)
            .unwrap();
        assert_eq!(
            q.action,
            Action::Update {
                keys: vec!["k1".into(), "k2".into()],
                new_value: "nv".into()
            }
        );
        for bad in [
            r#"properties.update({"item.repo":"r"}).keys("k1")"#,
            r#"properties.update({"item.repo":"r"}).newValue("v")"#,
            r#"properties.update({}).keys("k").keys("k").newValue("v")"#,
            r#"items.find({}).keys("k")"#,
            r#"items.find({}).newValue("v")"#,
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.starts_with("Failed to parse query"), "{bad}: {e}");
        }
    }

    #[test]
    fn parses_find_with_all_modifiers() {
        let q = parse(
            r#" items.find({"repo":"r","name":{"$match":"*.txt"}})
                .include("name","path","property","bogus")
                .sort({"$desc":["name","path"]}).offset(1).limit(2)"#,
        )
        .unwrap();
        assert_eq!(
            q.criteria,
            Criteria::And(vec![
                cmp(Field::Repo, Op::Eq, "r"),
                cmp(Field::Name, Op::Match, "*.txt")
            ])
        );
        let inc = q.include.unwrap();
        assert_eq!(inc.fields, vec![Field::Name, Field::Path]);
        assert!(inc.properties);
        assert_eq!(
            q.sort,
            Some(Sort {
                desc: true,
                fields: vec![Field::Name, Field::Path]
            })
        );
        assert_eq!((q.offset, q.limit), (1, Some(2)));
    }

    #[test]
    fn repeated_keys_are_all_kept() {
        let q = parse(r#"items.find({"$or":[{"path":"w"}],"$or":[{"path":"."}]})"#).unwrap();
        assert_eq!(
            q.criteria,
            Criteria::And(vec![
                Criteria::Or(vec![cmp(Field::Path, Op::Eq, "w")]),
                Criteria::Or(vec![cmp(Field::Path, Op::Eq, ".")]),
            ])
        );
    }

    #[test]
    fn properties_builds_and_multi_operator_objects() {
        let q = parse(
            r#"items.find({"@k":{"$ne":"v"},"artifact.module.build.name":"b","size":{"$gt":1,"$lt":9}})"#,
        )
        .unwrap();
        assert_eq!(
            q.criteria,
            Criteria::And(vec![
                Criteria::Cmp(Subject::Property("k".into()), Op::Ne, "v".into()),
                Criteria::Cmp(Subject::BuildName, Op::Eq, "b".into()),
                Criteria::And(vec![
                    cmp(Field::Size, Op::Gt, "1"),
                    cmp(Field::Size, Op::Lt, "9")
                ]),
            ])
        );
        assert!(!q.criteria.mentions_type());
        assert!(parse(r#"items.find({"$or":[{"type":"any"}]})"#)
            .unwrap()
            .criteria
            .mentions_type());
    }

    #[test]
    fn relative_dates_and_single_property_groups() {
        let q =
            parse(r#"items.find({"created":{"$last":"1d"},"modified":{"$before":"2w"}})"#).unwrap();
        let Criteria::And(c) = q.criteria else {
            panic!("and")
        };
        assert!(
            matches!(&c[0], Criteria::Cmp(Subject::Field(Field::Created), Op::Gte, v) if v.ends_with('Z'))
        );
        assert!(
            matches!(&c[1], Criteria::Cmp(Subject::Field(Field::Modified), Op::Lt, v) if v.ends_with('Z'))
        );
        for bad in [
            r#"items.find({"created":{"$last":"1h"}})"#,
            r#"items.find({"created":{"$before":[]}})"#,
            r#"items.find({"$msp":"x"})"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let q = parse(r#"items.find({"$msp":[{"@a":"1"},{"@*":"2"}]})"#).unwrap();
        assert_eq!(
            q.criteria,
            Criteria::Msp(vec![
                Criteria::Cmp(Subject::Property("a".into()), Op::Eq, "1".into()),
                Criteria::Cmp(Subject::Property("*".into()), Op::Eq, "2".into()),
            ])
        );
        assert!(!q.criteria.mentions_type());
    }

    #[test]
    fn parentheses_inside_strings_do_not_end_the_call() {
        let q = parse(r#"items.find({"name":"a(1).txt"}).include("name")"#).unwrap();
        assert_eq!(q.criteria, cmp(Field::Name, Op::Eq, "a(1).txt"));
        let q = parse(r#"items.find({"name":"a\"(.txt"})"#).unwrap();
        assert_eq!(q.criteria, cmp(Field::Name, Op::Eq, "a\"(.txt"));
    }

    #[test]
    fn related_domain_includes_and_extended_fields() {
        let inc = |q: &str| {
            parse(&format!("items.find().include({q})"))
                .unwrap()
                .include
                .unwrap()
        };
        let keys = inc(r#""name","property.key""#);
        assert!(keys.properties && !keys.property_values);
        let both = inc(r#""property.key","property.value""#);
        assert!(both.properties && both.property_values);
        let stat = inc(r#""name","stat""#);
        assert_eq!(stat.fields.len(), 1 + ALL_STATS.len());
        assert_eq!(
            inc(r#""stat.downloads","depth","updated""#).fields,
            vec![
                Field::Stat(StatField::Downloads),
                Field::Depth,
                Field::Updated
            ]
        );
        assert!(parse(r#"items.find().include("stat.remote_bogus_field")"#).is_err());
        let q = parse(r#"items.find({"stat.downloads":{"$eq":null},"original_md5":"x"})"#).unwrap();
        assert_eq!(
            q.criteria,
            Criteria::And(vec![
                cmp(Field::Stat(StatField::Downloads), Op::Eq, ""),
                cmp(Field::OriginalMd5, Op::Eq, "x"),
            ])
        );
    }

    #[test]
    fn empty_find_and_star_include() {
        let q = parse("items.find().include(\"*\")").unwrap();
        assert_eq!(q.criteria, Criteria::And(vec![]));
        assert_eq!(q.include.unwrap().fields, ALL_FIELDS.to_vec());
    }

    #[test]
    fn rejects_bad_text() {
        for bad in [
            r#"items.find({"repo":"#,
            r#"build.find({})"#,
            r#"items.find({"nosuch":"x"})"#,
            r#"items.find({"name":{"$like":"x"}})"#,
            r#"items.find({}).limit(x)"#,
            r#"items.find({}).frobnicate()"#,
            r#"items.find({}) garbage"#,
            r#"items.find(["x"])"#,
            r#"items.find({}).sort({"$up":["name"]})"#,
            r#"items.find({}).sort({"$asc":["nope"]})"#,
            r#"items.find({"$or":"x"})"#,
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains("query"), "{bad}: {e}");
        }
        let long = format!("items.find({{\"name\":\"{}\"}})", "x".repeat(MAX_QUERY_LEN));
        assert!(parse(&long).unwrap_err().contains("too long"));
        let pattern = format!(
            "items.find({{\"name\":{{\"$match\":\"{}\"}}}})",
            "*".repeat(MAX_PATTERN_LEN + 1)
        );
        let e = parse(&pattern).unwrap_err();
        assert!(e.contains("value exceeds"), "{e}");
        let fits = format!(
            "items.find({{\"name\":{{\"$match\":\"{}\"}}}})",
            "*".repeat(MAX_PATTERN_LEN)
        );
        assert!(parse(&fits).is_ok());
        let literal = format!(
            "items.find({{\"name\":\"{}\"}})",
            "x".repeat(MAX_PATTERN_LEN * 5)
        );
        assert!(parse(&literal).is_ok(), "an $eq value is not a pattern");
    }

    #[test]
    fn sort_only_on_returned_fields() {
        let ok = [
            r#"items.find({}).include("name","size").sort({"$desc":["size","name"]})"#,
            r#"items.find({}).sort({"$asc":["size"]})"#,
            r#"items.find({}).include("*").sort({"$asc":["sha256"]})"#,
            r#"items.find({}).sort({"$asc":["name"]}).include("name")"#,
        ];
        for q in ok {
            assert!(parse(q).is_ok(), "{q}");
        }
        for q in [
            r#"items.find({}).include("name").sort({"$asc":["size"]})"#,
            r#"items.find({}).sort({"$asc":["sha256"]})"#,
        ] {
            let e = parse(q).unwrap_err();
            assert!(e.contains("Only the result fields"), "{q}: {e}");
        }
    }

    #[test]
    fn archive_fields_are_refused() {
        assert!(parse(r#"items.find({"archive.entry.name":"x"})"#).is_err());
        let e = parse(r#"items.find({}).include("archive.entry.name")"#).unwrap_err();
        assert!(e.starts_with("Failed to parse query"), "{e}");
        assert!(parse(r#"items.find({"Repo":"x"})"#).is_err());
        assert!(parse(r#"items.find({}).distinct(false)"#).is_ok());
    }

    #[test]
    fn scalars_of_other_types() {
        let q = parse(r#"items.find({"size":6,"name":true,"path":null,"repo":1.5})"#).unwrap();
        assert_eq!(
            q.criteria,
            Criteria::And(vec![
                cmp(Field::Size, Op::Eq, "6"),
                cmp(Field::Name, Op::Eq, "true"),
                cmp(Field::Path, Op::Eq, ""),
                cmp(Field::Repo, Op::Eq, "1.5"),
            ])
        );
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("*.txt", "a.txt"));
        assert!(wildcard("w*", "w/sub"));
        assert!(wildcard("?.txt", "a.txt"));
        assert!(!wildcard("?.txt", "ab.txt"));
        assert!(wildcard("*", ""));
        assert!(wildcard("a*b*c", "axxbyyc"));
        assert!(!wildcard("a*b*c", "axxbyy"));
        assert!(wildcard("exact", "exact"));
        assert!(!wildcard("exact", "exactly"));
    }
}
