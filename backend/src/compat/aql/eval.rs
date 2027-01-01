//! Pure evaluation of a parsed AQL query over loaded items (REQ-CLI-015..022).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};

use super::fields_ext;
pub use super::fields_ext::ItemExt;
use super::parser::{
    wildcard, Criteria, Field, Include, Op, Query, Subject, DEFAULT_FIELDS, DEFAULT_LIMIT,
};

/// One file or folder of a repository.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub repo: String,
    /// Parent folder relative to the repository root; `.` at the root.
    pub path: String,
    pub name: String,
    pub folder: bool,
    pub size: i64,
    pub created: DateTime<Utc>,
    pub modified: DateTime<Utc>,
    pub md5: Option<String>,
    pub sha1: Option<String>,
    pub sha256: Option<String>,
    /// `(key, value)` pairs, one per value.
    pub properties: Vec<(String, String)>,
    /// Audit, client checksum, virtual and download fields (PLAN-core 4.1.4).
    pub ext: ItemExt,
}

/// Properties of folders, by `(repo, repository-relative path)`.
pub type FolderProps = BTreeMap<(String, String), Vec<(String, String)>>;

/// A published build: name, number, its artifacts' and its dependencies'
/// checksums.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Build {
    pub name: String,
    pub number: String,
    pub checksums: BTreeSet<String>,
    /// Checksums of the build's dependencies (`dependency.module.build.*`,
    /// REQ-AF-BUILDS-014).
    pub deps: BTreeSet<String>,
}

/// The `(path, name)` an item at repository path `full` gets.
pub fn split_path(full: &str) -> (String, String) {
    match full.rsplit_once('/') {
        Some((p, n)) => (p.to_string(), n.to_string()),
        None => (".".to_string(), full.to_string()),
    }
}

/// Files plus every folder above them, the root folder (`.`/`.`) included
/// when the repository has any file. Folder timestamps are the earliest
/// creation and latest modification below them. `folder_props` holds the
/// properties set on folder paths, by `(repo, path)` (`""` for the root).
pub fn with_folders(files: Vec<Item>, folder_props: &FolderProps) -> Vec<Item> {
    let mut folders: BTreeMap<(String, String), (DateTime<Utc>, DateTime<Utc>)> = BTreeMap::new();
    for f in &files {
        let mut parts: Vec<&str> = if f.path == "." {
            vec![]
        } else {
            f.path.split('/').collect()
        };
        loop {
            let full = parts.join("/");
            let e = folders
                .entry((f.repo.clone(), full))
                .or_insert((f.created, f.modified));
            e.0 = e.0.min(f.created);
            e.1 = e.1.max(f.modified);
            if parts.pop().is_none() {
                break;
            }
        }
    }
    let mut out = files;
    for ((repo, full), (created, modified)) in folders {
        let (path, name) = if full.is_empty() {
            (".".to_string(), ".".to_string())
        } else {
            split_path(&full)
        };
        let properties = folder_props
            .get(&(repo.clone(), full))
            .cloned()
            .unwrap_or_default();
        out.push(Item {
            repo,
            path,
            name,
            folder: true,
            size: 0,
            created,
            modified,
            md5: None,
            sha1: None,
            sha256: None,
            properties,
            ext: ItemExt::default(),
        });
    }
    out
}

pub(super) fn compare(op: Op, actual: &str, want: &str) -> bool {
    match op {
        Op::Eq => actual == want,
        Op::Ne => actual != want,
        Op::Match => wildcard(want, actual),
        Op::NMatch => !wildcard(want, actual),
        Op::Gt | Op::Gte | Op::Lt | Op::Lte => {
            let ord = match (actual.parse::<f64>(), want.parse::<f64>()) {
                (Ok(a), Ok(w)) => a.partial_cmp(&w).unwrap_or(Ordering::Equal),
                _ => actual.cmp(want),
            };
            match op {
                Op::Gt => ord == Ordering::Greater,
                Op::Gte => ord != Ordering::Less,
                Op::Lt => ord == Ordering::Less,
                _ => ord != Ordering::Greater,
            }
        }
    }
}

/// A negative operator holds when no value matches the positive one, so an
/// absent property or build satisfies it (REQ-CLI-017).
pub(super) fn any_of<'a>(op: Op, mut values: impl Iterator<Item = &'a str>, want: &str) -> bool {
    match op {
        Op::Ne => !values.any(|v| v == want),
        Op::NMatch => !values.any(|v| wildcard(want, v)),
        _ => values.any(|v| compare(op, v, want)),
    }
}

pub(super) fn field_value(item: &Item, f: Field) -> String {
    match f {
        Field::Repo => item.repo.clone(),
        Field::Path => item.path.clone(),
        Field::Name => item.name.clone(),
        Field::Type => if item.folder { "folder" } else { "file" }.to_string(),
        Field::Size => item.size.to_string(),
        Field::Created => iso(item.created),
        Field::Modified => iso(item.modified),
        Field::Md5 => item.md5.clone().unwrap_or_default(),
        Field::Sha1 => item.sha1.clone().unwrap_or_default(),
        Field::Sha256 => item.sha256.clone().unwrap_or_default(),
        other => fields_ext::value(item, other).unwrap_or_default(),
    }
}

/// The builds an item is an artifact of, matched by checksum
/// (REQ-CLI-022 allows that).
/// With `dep`, the builds that list the item as a dependency instead.
fn builds_of<'a>(
    item: &'a Item,
    builds: &'a [Build],
    dep: bool,
) -> impl Iterator<Item = &'a Build> {
    builds.iter().filter(move |b| {
        let set = if dep { &b.deps } else { &b.checksums };
        [&item.sha1, &item.sha256]
            .into_iter()
            .flatten()
            .any(|c| set.contains(c))
    })
}

/// Whether `item` satisfies `c`.
pub fn matches(c: &Criteria, item: &Item, builds: &[Build]) -> bool {
    match c {
        Criteria::And(all) => all.iter().all(|c| matches(c, item, builds)),
        Criteria::Or(any) => any.iter().any(|c| matches(c, item, builds)),
        Criteria::Cmp(Subject::Field(Field::Type), op, want) if want == "any" => {
            !matches!(op, Op::Ne | Op::NMatch)
        }
        Criteria::Cmp(Subject::Field(f), op, want) => match fields_ext::values(item, *f) {
            Some(all) => any_of(*op, all.iter().map(String::as_str), want),
            None => compare(*op, &field_value(item, *f), want),
        },
        Criteria::Msp(all) => item
            .properties
            .iter()
            .any(|p| all.iter().all(|c| msp_matches(c, item, p, builds))),
        Criteria::Cmp(Subject::Property(k), op, want) => {
            let (op, want) = property_op(*op, want);
            any_of(
                op,
                item.properties
                    .iter()
                    .filter(|(pk, _)| key_matches(k, pk))
                    .map(|(_, v)| v.as_str()),
                want,
            )
        }
        Criteria::Cmp(s @ (Subject::BuildName | Subject::DepBuildName), op, want) => any_of(
            *op,
            builds_of(item, builds, *s == Subject::DepBuildName).map(|b| b.name.as_str()),
            want,
        ),
        Criteria::Cmp(s @ (Subject::BuildNumber | Subject::DepBuildNumber), op, want) => any_of(
            *op,
            builds_of(item, builds, *s == Subject::DepBuildNumber).map(|b| b.number.as_str()),
            want,
        ),
        // A relation the fork does not record holds no value (REQ-AF-SEARCH-035).
        Criteria::Cmp(Subject::Related(_), op, want) => any_of(*op, std::iter::empty(), want),
    }
}

/// `@*` names any property key (REQ-AF-SEARCH-004).
pub(super) fn key_matches(want: &str, key: &str) -> bool {
    want == "*" || want == key
}

/// A property value of `"*"` means any value: `$eq "*"` holds for every
/// value, `$ne "*"` for none (REQ-AF-SEARCH-004). Other operands compare
/// as given.
pub(super) fn property_op(op: Op, want: &str) -> (Op, &str) {
    match (op, want) {
        (Op::Eq, "*") => (Op::Match, "*"),
        (Op::Ne, "*") => (Op::NMatch, "*"),
        _ => (op, want),
    }
}

/// `c` inside `$msp`, for the single property `prop` of `item`: property
/// criteria test only that property, anything else tests the item.
fn msp_matches(c: &Criteria, item: &Item, prop: &(String, String), builds: &[Build]) -> bool {
    match c {
        Criteria::And(all) => all.iter().all(|c| msp_matches(c, item, prop, builds)),
        Criteria::Or(any) => any.iter().any(|c| msp_matches(c, item, prop, builds)),
        Criteria::Cmp(Subject::Property(k), op, want) => {
            let (op, want) = property_op(*op, want);
            key_matches(k, &prop.0) && compare(op, &prop.1, want)
        }
        other => matches(other, item, builds),
    }
}

/// Three-valued check of `c` for a repository alone: `Some(false)` when no
/// item of `repo` can match, so the repository need not be loaded.
pub fn repo_may_match(c: &Criteria, repo: &str) -> bool {
    fn tri(c: &Criteria, repo: &str) -> Option<bool> {
        match c {
            Criteria::And(all) | Criteria::Msp(all) => {
                let mut unknown = false;
                for c in all {
                    match tri(c, repo) {
                        Some(false) => return Some(false),
                        None => unknown = true,
                        Some(true) => {}
                    }
                }
                (!unknown).then_some(true)
            }
            Criteria::Or(any) => {
                if any.is_empty() {
                    return Some(false);
                }
                let mut unknown = false;
                for c in any {
                    match tri(c, repo) {
                        Some(true) => return Some(true),
                        None => unknown = true,
                        Some(false) => {}
                    }
                }
                if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            Criteria::Cmp(Subject::Field(Field::Repo), op, want) => Some(compare(*op, repo, want)),
            Criteria::Cmp(..) => None,
        }
    }
    tri(c, repo) != Some(false)
}

/// The repository keys every match of `c` lies in, when the criteria bound
/// them: a `repo` `$eq` in a conjunction, or in every branch of a
/// disjunction (an empty `$or` matches nothing). `None` when a match may lie
/// in any repository. Lets AQL load just the named repositories instead of
/// counting the whole listing against its cap (R44, B6).
pub fn named_repos(c: &Criteria) -> Option<BTreeSet<String>> {
    match c {
        Criteria::Cmp(Subject::Field(Field::Repo), Op::Eq, want) => {
            Some(BTreeSet::from([want.clone()]))
        }
        Criteria::Cmp(..) => None,
        Criteria::And(all) | Criteria::Msp(all) => all
            .iter()
            .filter_map(named_repos)
            .reduce(|a, b| a.intersection(&b).cloned().collect()),
        Criteria::Or(any) => any.iter().try_fold(BTreeSet::new(), |mut acc, c| {
            acc.extend(named_repos(c)?);
            Some(acc)
        }),
    }
}

/// The criteria with the implicit `type: file` (REQ-CLI-018).
pub fn effective(c: &Criteria) -> Criteria {
    if c.mentions_type() {
        c.clone()
    } else {
        Criteria::And(vec![
            c.clone(),
            Criteria::Cmp(Subject::Field(Field::Type), Op::Eq, "file".into()),
        ])
    }
}

/// ISO-8601 UTC with milliseconds.
pub fn iso(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn sort_key_cmp(a: &Item, b: &Item, f: Field) -> Ordering {
    match f {
        Field::Size => a.size.cmp(&b.size),
        Field::Created => a.created.cmp(&b.created),
        Field::Modified | Field::Updated => a.modified.cmp(&b.modified),
        Field::Depth => fields_ext::depth(a).cmp(&fields_ext::depth(b)),
        _ => field_value(a, f).cmp(&field_value(b, f)),
    }
}

fn render(item: &Item, include: Option<&Include>) -> Value {
    let (fields, props, values): (&[Field], bool, bool) = match include {
        Some(i) => (&i.fields, i.properties, i.property_values),
        None => (&DEFAULT_FIELDS, false, false),
    };
    let mut m = Map::new();
    for f in fields {
        let v = match f {
            Field::Stat(_) => continue,
            Field::Size => json!(item.size),
            Field::Md5 => json!(item.md5),
            Field::Sha1 => json!(item.sha1),
            Field::Sha256 => json!(item.sha256),
            other => {
                fields_ext::render(item, *other).unwrap_or_else(|| json!(field_value(item, *other)))
            }
        };
        m.insert(f.key().to_string(), v);
    }
    if props && !item.properties.is_empty() {
        let list: Vec<Value> = item
            .properties
            .iter()
            .map(|(k, v)| match values {
                true => json!({ "key": k, "value": v }),
                false => json!({ "key": k }),
            })
            .collect();
        m.insert("properties".into(), Value::Array(list));
    }
    if let Some(stats) = fields_ext::render_stats(item, fields) {
        m.insert("stats".into(), stats);
    }
    Value::Object(m)
}

/// Filter, order, page and render: the `{results, range}` answer
/// (REQ-CLI-014, 020).
pub fn run(q: &Query, items: Vec<Item>, builds: &[Build]) -> Value {
    let criteria = effective(&q.criteria);
    let mut hits: Vec<Item> = items
        .into_iter()
        .filter(|i| matches(&criteria, i, builds))
        .collect();
    hits.sort_by(|a, b| {
        if let Some(s) = &q.sort {
            for f in &s.fields {
                let o = sort_key_cmp(a, b, *f);
                let o = if s.desc { o.reverse() } else { o };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
        (&a.repo, &a.path, &a.name).cmp(&(&b.repo, &b.path, &b.name))
    });
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).min(DEFAULT_LIMIT);
    let results: Vec<Value> = hits
        .iter()
        .skip(q.offset as usize)
        .take(limit as usize)
        .map(|i| render(i, q.include.as_ref()))
        .collect();
    let n = results.len() as u64;
    json!({
        "results": results,
        "range": {
            "start_pos": q.offset,
            "end_pos": q.offset + n,
            "total": n,
            "limit": limit,
        }
    })
}

/// The answer body with `results` before `range`, as the original sends
/// it: the CLI's streaming reader finds nothing when `range` comes first.
pub fn body(out: &Value) -> String {
    format!(
        "{{\"results\":{},\"range\":{}}}",
        out["results"], out["range"]
    )
}

/// What of a query can be decided in SQL before items are loaded (R26):
/// SQL `LIKE` patterns (backslash escapes) every candidate must satisfy.
/// Only the positive `$eq`/`$match` criteria of the top-level conjunction
/// are taken, so a pushed filter never drops an item [`run`] would keep.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pushdown {
    /// On the file's parent folder (`.` at the root).
    pub path: Vec<String>,
    /// On the file name.
    pub name: Vec<String>,
    /// On the build name, for the build rows loaded.
    pub build_name: Vec<String>,
}

/// The criteria that must all hold: the operands of nested `$and`s, from
/// the top.
fn conjuncts(c: &Criteria) -> Vec<&Criteria> {
    match c {
        Criteria::And(all) => all.iter().flat_map(conjuncts).collect(),
        other => vec![other],
    }
}

fn count_build_subjects(c: &Criteria) -> usize {
    match c {
        Criteria::And(all) | Criteria::Or(all) | Criteria::Msp(all) => {
            all.iter().map(count_build_subjects).sum()
        }
        Criteria::Cmp(s, ..) if s.is_build() => 1,
        Criteria::Cmp(..) => 0,
    }
}

/// `want` as a SQL `LIKE` pattern: a literal for `$eq`, the wildcards
/// mapped for `$match`; `None` for any other operator.
pub(super) fn like_of(op: Op, want: &str) -> Option<String> {
    if !matches!(op, Op::Eq | Op::Match) {
        return None;
    }
    let mut out = String::with_capacity(want.len());
    for ch in want.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            '*' if op == Op::Match => out.push('%'),
            '?' if op == Op::Match => out.push('_'),
            other => out.push(other),
        }
    }
    Some(out)
}

/// The SQL-side filters of `c` (the query's own criteria).
pub fn pushdown(c: &Criteria) -> Pushdown {
    let eff = effective(c);
    let top = conjuncts(&eff);
    // Folders are derived from the loaded files, so file filters only hold
    // when no folder can match.
    let files_only = top
        .iter()
        .any(|c| matches!(c, Criteria::Cmp(Subject::Field(Field::Type), Op::Eq, v) if v == "file"));
    // A build-name filter on the rows would change what a separate
    // build-number criterion (or a nested build criterion) sees.
    let build_rows_free = top
        .iter()
        .filter(|c| {
            matches!(
                c,
                Criteria::Cmp(
                    Subject::BuildName | Subject::DepBuildName,
                    Op::Eq | Op::Match,
                    _
                )
            )
        })
        .count()
        == count_build_subjects(&eff);
    let mut p = Pushdown::default();
    for c in top {
        let Criteria::Cmp(subject, op, want) = c else {
            continue;
        };
        let Some(like) = like_of(*op, want) else {
            continue;
        };
        match subject {
            Subject::Field(Field::Path) if files_only => p.path.push(like),
            Subject::Field(Field::Name) if files_only => p.name.push(like),
            Subject::BuildName | Subject::DepBuildName if build_rows_free => {
                p.build_name.push(like)
            }
            _ => {}
        }
    }
    p
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::super::parser::parse;
    use super::*;

    fn named(q: &str) -> Option<Vec<String>> {
        let q = parse(&format!("items.find({q})")).unwrap();
        named_repos(&q.criteria).map(|s| s.into_iter().collect())
    }

    #[test]
    fn named_repos_bounds_only_what_every_match_must_lie_in() {
        let v = |k: &[&str]| Some(k.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(named(r#"{"repo":"a"}"#), v(&["a"]));
        assert_eq!(named(r#"{"repo":"a","name":"x"}"#), v(&["a"]));
        assert_eq!(
            named(r#"{"$or":[{"repo":"a"},{"repo":"b"}]}"#),
            v(&["a", "b"])
        );
        assert_eq!(
            named(r#"{"$and":[{"$or":[{"repo":"a"},{"repo":"b"}]},{"repo":"b"}]}"#),
            v(&["b"])
        );
        assert_eq!(named(r#"{"$and":[{"repo":"a"},{"repo":"b"}]}"#), v(&[]));
        // An unbounded branch, a pattern or a negation names nothing.
        assert_eq!(named(r#"{"$or":[{"repo":"a"},{"name":"x"}]}"#), None);
        assert_eq!(named(r#"{"repo":{"$match":"a*"}}"#), None);
        assert_eq!(named(r#"{"repo":{"$ne":"a"}}"#), None);
        assert_eq!(named(r#"{"name":"x"}"#), None);
    }

    fn t(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000 + s, 0).unwrap()
    }

    fn file(full: &str, props: &[(&str, &str)], sha1: &str) -> Item {
        let (path, name) = split_path(full);
        Item {
            repo: "r".into(),
            path,
            name,
            folder: false,
            size: full.len() as i64,
            created: t(full.len() as i64),
            modified: t(100),
            md5: Some("m".into()),
            sha1: Some(sha1.into()),
            sha256: Some(format!("{sha1}-256")),
            properties: props
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ext: ItemExt::default(),
        }
    }

    /// The conformance fixture: a.txt, w/a.txt (k1=v1,k2=v2), w/b.txt,
    /// w/c.bin, w/sub/d.txt.
    fn fixture() -> Vec<Item> {
        let files = vec![
            file("a.txt", &[], "s-a"),
            file("w/a.txt", &[("k1", "v1"), ("k2", "v2")], "s-a"),
            file("w/b.txt", &[], "s-b"),
            file("w/c.bin", &[], "s-c"),
            file("w/sub/d.txt", &[], "s-d"),
        ];
        let mut fp = BTreeMap::new();
        fp.insert(
            ("r".to_string(), "w".to_string()),
            vec![("fk".to_string(), "fv".to_string())],
        );
        with_folders(files, &fp)
    }

    fn names(q: &str) -> String {
        names_with(q, &[])
    }

    fn names_with(q: &str, builds: &[Build]) -> String {
        let out = run(&parse(q).unwrap(), fixture(), builds);
        let mut v: Vec<String> = out["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                format!(
                    "{}/{}",
                    r["path"].as_str().unwrap(),
                    r["name"].as_str().unwrap()
                )
            })
            .collect();
        v.sort();
        v.join(" ")
    }

    #[test]
    fn field_operators() {
        let r = r#""repo":"r""#;
        assert_eq!(
            names(&format!(
                r#"items.find({{{r},"path":"w","name":{{"$match":"*.txt"}}}})"#
            )),
            "w/a.txt w/b.txt"
        );
        assert_eq!(
            names(&format!(r#"items.find({{{r},"path":{{"$match":"w*"}}}})"#)),
            "w/a.txt w/b.txt w/c.bin w/sub/d.txt"
        );
        assert_eq!(
            names(&format!(
                r#"items.find({{{r},"name":{{"$match":"?.txt"}},"path":{{"$ne":"w"}}}})"#
            )),
            "./a.txt w/sub/d.txt"
        );
        assert_eq!(
            names(r#"items.find({"path":"w","name":{"$nmatch":"*.txt"}})"#),
            "w/c.bin"
        );
        assert_eq!(
            names(
                r#"items.find({"$or":[{"$and":[{"path":"w","name":"b.txt"}]},{"$and":[{"path":"w/sub","name":{"$eq":"d.txt"}}]}]})"#
            ),
            "w/b.txt w/sub/d.txt"
        );
        assert_eq!(names(r#"items.find({"repo":"other"})"#), "");
        assert_eq!(
            names(r#"items.find({"size":{"$gte":7},"path":"w"})"#),
            "w/a.txt w/b.txt w/c.bin"
        );
        assert_eq!(names(r#"items.find({"size":{"$lt":6}})"#), "./a.txt");
        assert_eq!(
            names(r#"items.find({"size":{"$lte":5},"path":"."})"#),
            "./a.txt"
        );
        assert_eq!(names(r#"items.find({"size":{"$gt":"10"}})"#), "w/sub/d.txt");
        assert_eq!(
            names(r#"items.find({"name":{"$gt":"c"},"path":"w"})"#),
            "w/c.bin"
        );
    }

    #[test]
    fn repeated_or_is_anded() {
        assert_eq!(
            names(r#"items.find({"name":"a.txt","$or":[{"path":"w"}],"$or":[{"path":"."}]})"#),
            ""
        );
        assert_eq!(
            names(
                r#"items.find({"name":"a.txt","$or":[{"path":"w"},{"path":"."}],"$or":[{"path":"w"}]})"#
            ),
            "w/a.txt"
        );
    }

    #[test]
    fn jf_exclusions_or_operand_fields_are_ored() {
        // Verbatim from `jf rt s "r/w/" --exclusions "*.bin"` (jf 2.133.0).
        let q = r#"items.find({"path":{"$ne":"."},"$or":[{"path":{"$nmatch":"*"},"name":{"$nmatch":"*.bin"}}],"$or":[{"repo":{"$nmatch":"*.bin"},"path":{"$nmatch":"*"},"name":{"$nmatch":"*"}}],"$or":[{"$and":[{"repo":"r","path":"w","name":{"$match":"*"}}]},{"$and":[{"repo":"r","path":{"$match":"w/*"},"name":{"$match":"*"}}]}]}).include("name","repo","path","actual_md5","actual_sha1","sha256","size","type","modified","created","property")"#;
        assert_eq!(names(q), "w/a.txt w/b.txt w/sub/d.txt");
        // `$and` operands keep AND, and a lone multi-operator field stays ANDed.
        assert_eq!(
            names(r#"items.find({"$and":[{"path":"w","name":{"$nmatch":"*.txt"}}]})"#),
            "w/c.bin"
        );
        assert_eq!(
            names(r#"items.find({"$or":[{"name":{"$match":"*.txt","$ne":"a.txt"}}]})"#),
            "w/b.txt w/sub/d.txt"
        );
    }

    #[test]
    fn properties() {
        assert_eq!(names(r#"items.find({"path":"w","@k1":"v1"})"#), "w/a.txt");
        assert_eq!(
            names(r#"items.find({"path":"w","@k1":{"$match":"v*"}})"#),
            "w/a.txt"
        );
        assert_eq!(
            names(r#"items.find({"path":"w","$or":[{"@k1":{"$ne":"v1"}}]})"#),
            "w/b.txt w/c.bin"
        );
        assert_eq!(
            names(r#"items.find({"path":"w","@k1":{"$nmatch":"v*"}})"#),
            "w/b.txt w/c.bin"
        );
        assert_eq!(names(r#"items.find({"type":"folder","@fk":"fv"})"#), "./w");
    }

    #[test]
    fn property_wildcards_and_single_property_groups() {
        // REQ-AF-SEARCH-004: `@*` any key, `"*"` any value.
        assert_eq!(names(r#"items.find({"path":"w","@*":"v2"})"#), "w/a.txt");
        assert_eq!(names(r#"items.find({"path":"w","@*":"fv"})"#), "");
        assert_eq!(names(r#"items.find({"path":"w","@k2":"*"})"#), "w/a.txt");
        assert_eq!(
            names(r#"items.find({"path":"w","@k2":{"$ne":"*"}})"#),
            "w/b.txt w/c.bin"
        );
        assert_eq!(names(r#"items.find({"path":"w","@k3":"*"})"#), "");
        // `"*"` stays literal for item fields (REQ-AF-SEARCH-005).
        assert_eq!(names(r#"items.find({"name":"*"})"#), "");
        // `$msp`: one property must satisfy every inner criterion.
        assert_eq!(
            names(r#"items.find({"$msp":[{"@k1":"v1"},{"@k1":{"$match":"v*"}}]})"#),
            "w/a.txt"
        );
        assert_eq!(
            names(r#"items.find({"$msp":[{"@k1":"v1"},{"@k2":"v2"}]})"#),
            ""
        );
        assert_eq!(names(r#"items.find({"@k1":"v1","@k2":"v2"})"#), "w/a.txt");
        assert_eq!(
            names(
                r#"items.find({"$msp":[{"@*":"v2"},{"path":"w"},{"$or":[{"@k2":"x"},{"@k2":{"$ne":"x"}}]}]})"#
            ),
            "w/a.txt"
        );
        assert_eq!(
            names(r#"items.find({"$msp":[{"@k2":"v2"},{"path":"."}]})"#),
            ""
        );
    }

    #[test]
    fn relative_dates() {
        // The fixture dates lie in 2023: all older than a day, none recent.
        assert_eq!(
            names(r#"items.find({"path":"w","created":{"$last":"1d"}})"#),
            ""
        );
        assert_eq!(
            names(r#"items.find({"path":"w","modified":{"$before":"1y"}})"#),
            "w/a.txt w/b.txt w/c.bin"
        );
        let mut fresh = file("n.txt", &[], "s-n");
        fresh.created = Utc::now();
        fresh.modified = Utc::now();
        let q = |c: &str| {
            let q = parse(&format!(r#"items.find({{{c}}}).include("name")"#)).unwrap();
            run(&q, vec![fresh.clone()], &[])["results"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(q(r#""created":{"$last":"30minutes"}"#), 1);
        assert_eq!(q(r#""created":{"$last":"2w"}"#), 1);
        assert_eq!(q(r#""created":{"$before":"1mo"}"#), 0);
        assert_eq!(q(r#""modified":{"$before":"1d"}"#), 0);
    }

    #[test]
    fn types_and_folders() {
        assert_eq!(names(r#"items.find({"path":"."})"#), "./a.txt");
        assert_eq!(
            names(r#"items.find({"path":"w","type":"folder"})"#),
            "w/sub"
        );
        assert_eq!(
            names(r#"items.find({"path":".","type":"any"})"#),
            "./. ./a.txt ./w"
        );
        assert_eq!(names(r#"items.find({"type":"folder","name":"."})"#), "./.");
        assert_eq!(
            names(r#"items.find({"type":{"$ne":"any"},"path":"."})"#),
            ""
        );
        let all = fixture();
        let root = all.iter().find(|i| i.name == ".").unwrap();
        assert_eq!((root.created, root.modified), (t(5), t(100)));
    }

    #[test]
    fn builds_match_by_checksum() {
        let builds = vec![
            Build {
                name: "b".into(),
                number: "7".into(),
                checksums: ["s-b".to_string()].into(),
                deps: ["s-c-256".to_string()].into(),
            },
            Build {
                name: "c".into(),
                number: "1".into(),
                checksums: ["s-c-256".to_string()].into(),
                ..Default::default()
            },
        ];
        let q = r#"items.find({"$and":[{"artifact.module.build.name":"b","artifact.module.build.number":"7"}]})"#;
        assert_eq!(names_with(q, &builds), "w/b.txt");
        let q = r#"items.find({"artifact.module.build.name":"c"})"#;
        assert_eq!(names_with(q, &builds), "w/c.bin");
        let q = r#"items.find({"path":"w","artifact.module.build.number":{"$ne":"7"}})"#;
        assert_eq!(names_with(q, &builds), "w/a.txt w/c.bin");
        assert_eq!(
            names(r#"items.find({"artifact.module.build.name":"b"})"#),
            ""
        );
        // REQ-AF-BUILDS-014: dependencies of a build, apart from its artifacts.
        let q = r#"items.find({"dependency.module.build.name":"b","dependency.module.build.number":"7"})"#;
        assert_eq!(names_with(q, &builds), "w/c.bin");
        let q = r#"items.find({"dependency.module.build.name":"c"})"#;
        assert_eq!(names_with(q, &builds), "");
    }

    #[test]
    fn include_sort_and_paging() {
        let q = parse(
            r#"items.find({"path":"w"}).include("name","size","actual_sha1","sha256","actual_md5","property").sort({"$desc":["name"]}).offset(1).limit(1)"#,
        )
        .unwrap();
        let out = run(&q, fixture(), &[]);
        assert_eq!(out["results"].as_array().unwrap().len(), 1);
        let r = &out["results"][0];
        assert_eq!(r["name"], "b.txt");
        assert_eq!(r["size"], 7);
        assert_eq!(r["actual_sha1"], "s-b");
        assert!(r.get("properties").is_none());
        assert!(r.get("path").is_none());
        assert_eq!(
            out["range"],
            json!({"start_pos":1,"end_pos":2,"total":1,"limit":1})
        );

        let q =
            parse(r#"items.find({"path":"w","name":"a.txt"}).include("name","property")"#).unwrap();
        let out = run(&q, fixture(), &[]);
        assert_eq!(
            out["results"][0]["properties"],
            json!([{"key":"k1","value":"v1"},{"key":"k2","value":"v2"}])
        );

        let q = parse(
            r#"items.find({"path":"w"}).sort({"$asc":["size","created","modified","name"]})"#,
        )
        .unwrap();
        let out = run(&q, fixture(), &[]);
        let keys: Vec<&String> = out["results"][0].as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 7);
        assert_eq!(out["range"]["limit"], DEFAULT_LIMIT);
        assert!(out["results"][0]["created"]
            .as_str()
            .unwrap()
            .ends_with(".000Z"));
    }

    #[test]
    fn body_puts_results_first() {
        let q = parse(r#"items.find({"path":"."}).include("name")"#).unwrap();
        let b = body(&run(&q, fixture(), &[]));
        assert!(
            b.starts_with(r#"{"results":[{"name":"a.txt"}],"range":{"#),
            "{b}"
        );
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["range"]["total"], 1);
    }

    #[test]
    fn repository_pruning() {
        let c = |q: &str| parse(q).unwrap().criteria;
        assert!(repo_may_match(
            &c(r#"items.find({"repo":"r","name":"x"})"#),
            "r"
        ));
        assert!(!repo_may_match(
            &c(r#"items.find({"repo":"r","name":"x"})"#),
            "s"
        ));
        let or = c(r#"items.find({"$or":[{"$and":[{"repo":"a"}]},{"repo":{"$match":"b*"}}]})"#);
        assert!(repo_may_match(&or, "a"));
        assert!(repo_may_match(&or, "bx"));
        assert!(!repo_may_match(&or, "c"));
        assert!(repo_may_match(
            &c(r#"items.find({"$or":[{"repo":"a"},{"name":"x"}]})"#),
            "z"
        ));
        assert!(repo_may_match(&c("items.find({})"), "z"));
        assert!(!repo_may_match(&Criteria::Or(vec![]), "z"));
    }

    fn like(text: &str, pattern: &str) -> bool {
        // SQL LIKE with backslash escapes, as Postgres evaluates it.
        fn go(t: &[char], p: &[char]) -> bool {
            match p.split_first() {
                None => t.is_empty(),
                Some(('%', rest)) => (0..=t.len()).any(|i| go(&t[i..], rest)),
                Some(('_', rest)) => !t.is_empty() && go(&t[1..], rest),
                Some(('\\', rest)) if !rest.is_empty() => {
                    t.first() == Some(&rest[0]) && go(&t[1..], &rest[1..])
                }
                Some((c, rest)) => t.first() == Some(c) && go(&t[1..], rest),
            }
        }
        let t: Vec<char> = text.chars().collect();
        let p: Vec<char> = pattern.chars().collect();
        go(&t, &p)
    }

    #[test]
    fn like_patterns_agree_with_the_matcher() {
        for (want, text) in [
            ("a_%.txt", "a_%.txt"),
            ("a_%.txt", "ab%.txt"),
            (r"x\y", r"x\y"),
            ("*.t?t", "w/a.txt"),
            ("*.t?t", "a.bin"),
            ("w*", "w/sub"),
            ("50%_*", "50%_off"),
            ("50%_*", "50x_off"),
        ] {
            let eq = like_of(Op::Eq, want).unwrap();
            assert_eq!(like(text, &eq), text == want, "eq {want} / {text}");
            let m = like_of(Op::Match, want).unwrap();
            assert_eq!(
                like(text, &m),
                wildcard(want, text),
                "match {want} / {text}"
            );
        }
        assert_eq!(like_of(Op::Ne, "x"), None);
        assert_eq!(like_of(Op::NMatch, "x"), None);
    }

    #[test]
    fn pushdown_takes_only_what_cannot_drop_a_hit() {
        let p = |q: &str| pushdown(&parse(q).unwrap().criteria);
        let files = p(
            r#"items.find({"repo":"r","path":"w","name":{"$match":"*.txt"},"$or":[{"name":"x"}]})"#,
        );
        assert_eq!(files.path, vec!["w".to_string()]);
        assert_eq!(files.name, vec!["%.txt".to_string()]);
        // A folder may match: its files are needed to derive it.
        let any = p(r#"items.find({"type":"any","name":"w"})"#);
        assert_eq!(any, Pushdown::default());
        let folders = p(r#"items.find({"type":"folder","path":"."})"#);
        assert_eq!(folders, Pushdown::default());
        // Negations and nested criteria stay in memory.
        let neg = p(r#"items.find({"name":{"$ne":"a.txt"},"$or":[{"path":"w"},{"path":"v"}]})"#);
        assert_eq!(neg, Pushdown::default());
        // Build names: only when no other build criterion looks at the rows.
        let b = p(r#"items.find({"artifact.module.build.name":{"$match":"b*"}})"#);
        assert_eq!(b.build_name, vec!["b%".to_string()]);
        let bn = p(
            r#"items.find({"artifact.module.build.name":"b","artifact.module.build.number":"1"})"#,
        );
        assert!(bn.build_name.is_empty());
        let nested = p(
            r#"items.find({"artifact.module.build.name":"b","$or":[{"artifact.module.build.name":"c"}]})"#,
        );
        assert!(nested.build_name.is_empty());
    }

    #[test]
    fn pushed_filters_keep_every_hit() {
        // Every file the in-memory run keeps satisfies the pushed patterns.
        for q in [
            r#"items.find({"path":"w","name":{"$match":"*.txt"}})"#,
            r#"items.find({"path":{"$match":"w*"}})"#,
            r#"items.find({"name":"a.txt"})"#,
            r#"items.find({"path":".","name":{"$match":"?.txt"}})"#,
        ] {
            let parsed = parse(q).unwrap();
            let p = pushdown(&parsed.criteria);
            assert!(!p.path.is_empty() || !p.name.is_empty(), "{q}");
            let out = run(&parsed, fixture(), &[]);
            let hits = out["results"].as_array().unwrap();
            assert!(!hits.is_empty(), "{q}");
            for h in hits {
                let (path, name) = (h["path"].as_str().unwrap(), h["name"].as_str().unwrap());
                assert!(p.path.iter().all(|l| like(path, l)), "{q}: {path}");
                assert!(p.name.iter().all(|l| like(name, l)), "{q}: {name}");
            }
        }
    }
}
