//! The AQL domains other than `items` (PLAN-core 4.1.5, REQ-AF-SEARCH-009,
//! 010, 011, 035; REQ-AF-BUILDS-015), as pure rows.
//!
//! A domain row is a flat map from *canonical* keys to values. The canonical
//! key of a criterion, include or sort field is the domain prefix and the
//! field's path from the domain (`name` in `builds` is `build.name`,
//! `module.build.name` in `artifacts` is `artifact.module.build.name`), so
//! one lookup serves the domain's own fields and its relations. A field the
//! loader did not fill holds no value: `$eq` fails, `$ne` holds, as on an
//! `items` property (REQ-CLI-017). The loaders live in
//! [`super::domain_load`].

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use super::eval::{any_of, compare, key_matches, property_op};
use super::parser::{criteria_with, Criteria, Domain, Json, Query, Subject, DEFAULT_LIMIT};

/// The words a dotted criterion key may start with: the AQL domains a row
/// can relate to. `archive.*` is not one (REQ-AF-SEARCH-012).
const DOMAIN_WORDS: [&str; 9] = [
    "item",
    "build",
    "module",
    "artifact",
    "dependency",
    "release",
    "release_artifact",
    "property",
    "stat",
];

/// What a domain names: its key prefix, its own fields (in default output
/// order) and whether its own fields render without the prefix.
#[derive(Debug, Clone, Copy)]
pub struct Spec {
    pub prefix: &'static str,
    pub own: &'static [&'static str],
    /// The fields a row carries without `.include(...)`.
    pub defaults: &'static [&'static str],
    /// `properties` rows render `key` / `value`, not `property.key`.
    pub bare: bool,
}

const BUILD_OWN: &[&str] = &[
    "name",
    "number",
    "repo",
    "started",
    "url",
    "created",
    "created_by",
    "modified",
    "modified_by",
];
const PROMOTION_OWN: &[&str] = &["created", "created_by", "status", "comment", "repo", "user"];
const KEY_VALUE: &[&str] = &["key", "value"];
const MODULE_OWN: &[&str] = &["name", "type"];
const ARTIFACT_OWN: &[&str] = &["name", "type", "md5", "sha1", "sha256"];
const DEPENDENCY_OWN: &[&str] = &["name", "scope", "type", "md5", "sha1", "sha256"];
const STAT_OWN: &[&str] = &[
    "downloads",
    "downloaded",
    "downloaded_by",
    "remote_downloads",
    "remote_downloaded",
    "remote_downloaded_by",
    "remote_origin",
    "remote_path",
];
/// The original's own spelling of the last key (REQ-AF-SEARCH-010).
const INFO_OWN: &[&str] = &[
    "props_md5",
    "props_modified",
    "props_modofied_by",
    "repo",
    "path",
    "name",
    "type",
    "size",
    "created",
    "modified",
    "created_by",
    "modified_by",
    "depth",
    "actual_md5",
    "actual_sha1",
    "sha256",
];
const RELEASE_OWN: &[&str] = &[
    "name",
    "version",
    "status",
    "type",
    "storing_repo",
    "signature",
    "source_service_id",
    "created",
    "keep",
];
const RELEASE_ARTIFACT_OWN: &[&str] = &["path", "name", "repo", "sha256"];

pub fn spec(d: Domain) -> Spec {
    let s = |prefix, own, defaults| Spec {
        prefix,
        own,
        defaults,
        bare: false,
    };
    match d {
        Domain::Items => s("item", INFO_OWN, &[]),
        Domain::Builds => s("build", BUILD_OWN, BUILD_OWN),
        Domain::BuildPromotions => s("build.promotion", PROMOTION_OWN, PROMOTION_OWN),
        Domain::BuildProperties => s("build.property", KEY_VALUE, KEY_VALUE),
        Domain::Modules => s("module", MODULE_OWN, &["name"]),
        Domain::ModuleProperties => s("module.property", KEY_VALUE, KEY_VALUE),
        Domain::Artifacts => s("artifact", ARTIFACT_OWN, ARTIFACT_OWN),
        Domain::Dependencies => s("dependency", DEPENDENCY_OWN, DEPENDENCY_OWN),
        Domain::Stats => s("stat", STAT_OWN, STAT_OWN),
        Domain::Properties => Spec {
            bare: true,
            ..s("property", KEY_VALUE, KEY_VALUE)
        },
        Domain::ItemInfos => s(
            "item",
            INFO_OWN,
            &["props_md5", "props_modified", "props_modofied_by"],
        ),
        Domain::Releases => s("release", RELEASE_OWN, RELEASE_OWN),
        Domain::ReleaseArtifacts => s("release_artifact", RELEASE_ARTIFACT_OWN, &["path"]),
    }
}

fn unknown(key: &str) -> String {
    format!("Failed to parse query: unknown field '{key}'")
}

impl Spec {
    /// The canonical key of `key` as written in a query of this domain.
    pub fn canonical(&self, key: &str) -> Result<String, String> {
        let own_prefix = format!("{}.", self.prefix);
        if self.own.contains(&key) {
            return Ok(format!("{own_prefix}{key}"));
        }
        if let Some(rest) = key.strip_prefix(&own_prefix) {
            if self.own.contains(&rest) || rest.contains('.') {
                return Ok(key.to_string());
            }
            return Err(unknown(key));
        }
        let first = key.split('.').next().unwrap_or_default();
        if key.contains('.') && DOMAIN_WORDS.contains(&first) && !key.ends_with('.') {
            return Ok(format!("{own_prefix}{key}"));
        }
        Err(unknown(key))
    }

    /// The name a canonical key renders under: own fields with the prefix
    /// (bare for `properties`), relations by their path from the domain.
    pub fn display(&self, canonical: &str) -> String {
        let rest = canonical
            .strip_prefix(self.prefix)
            .and_then(|r| r.strip_prefix('.'))
            .unwrap_or(canonical);
        if self.own.contains(&rest) {
            if self.bare {
                rest.to_string()
            } else {
                canonical.to_string()
            }
        } else {
            rest.to_string()
        }
    }

    /// The canonical prefix of the item a row of this domain belongs to
    /// (`property.item.` for `properties`, `item.` for `item.infos`).
    pub fn item_prefix(&self) -> String {
        if self.prefix == "item" {
            "item.".into()
        } else {
            format!("{}.item.", self.prefix)
        }
    }
}

/// The criteria of a non-`items` domain: `@k` names a property of the row
/// (build, module or item properties), anything else a canonical key.
pub fn criteria(d: Domain, j: Option<&Json>) -> Result<Criteria, String> {
    let sp = spec(d);
    let resolve = |key: &str| -> Result<Subject, String> {
        if let Some(p) = key.strip_prefix('@') {
            return Ok(Subject::Property(p.to_string()));
        }
        sp.canonical(key).map(Subject::Related)
    };
    match j {
        Some(j) => criteria_with(j, &resolve),
        None => Ok(Criteria::And(vec![])),
    }
}

/// One row of a non-`items` domain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    /// Canonical key → value (`null` reads as one empty value, an array as
    /// several values).
    pub fields: BTreeMap<String, Value>,
    /// The properties `@k` criteria test.
    pub props: Vec<(String, String)>,
}

impl Row {
    /// Set `<prefix>.<rel>`.
    pub fn put(&mut self, sp: &Spec, rel: &str, v: impl Into<Value>) -> &mut Self {
        self.fields.insert(format!("{}.{rel}", sp.prefix), v.into());
        self
    }

    fn texts(&self, key: &str) -> Vec<String> {
        fn text(v: &Value) -> String {
            match v {
                Value::Null => String::new(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            }
        }
        match self.fields.get(key) {
            None => Vec::new(),
            Some(Value::Array(a)) => a.iter().map(text).collect(),
            Some(v) => vec![text(v)],
        }
    }
}

/// Whether `row` satisfies `c`.
pub fn matches(c: &Criteria, row: &Row) -> bool {
    match c {
        Criteria::And(all) => all.iter().all(|c| matches(c, row)),
        Criteria::Or(any) => any.iter().any(|c| matches(c, row)),
        Criteria::Msp(all) => row
            .props
            .iter()
            .any(|p| all.iter().all(|c| msp_matches(c, row, p))),
        Criteria::Cmp(Subject::Property(k), op, want) => {
            let (op, want) = property_op(*op, want);
            any_of(
                op,
                row.props
                    .iter()
                    .filter(|(pk, _)| key_matches(k, pk))
                    .map(|(_, v)| v.as_str()),
                want,
            )
        }
        Criteria::Cmp(Subject::Related(k), op, want) => {
            let values = row.texts(k);
            any_of(*op, values.iter().map(String::as_str), want)
        }
        // Item-only subjects never reach a domain row.
        Criteria::Cmp(_, op, want) => any_of(*op, std::iter::empty(), want),
    }
}

fn msp_matches(c: &Criteria, row: &Row, prop: &(String, String)) -> bool {
    match c {
        Criteria::And(all) => all.iter().all(|c| msp_matches(c, row, prop)),
        Criteria::Or(any) => any.iter().any(|c| msp_matches(c, row, prop)),
        Criteria::Cmp(Subject::Property(k), op, want) => {
            let (op, want) = property_op(*op, want);
            key_matches(k, &prop.0) && compare(op, &prop.1, want)
        }
        other => matches(other, row),
    }
}

/// The canonical keys a row renders: the include list (`"*"` = every
/// field the row has), or the domain's defaults.
fn rendered_keys(sp: &Spec, q: &Query, row: &Row) -> Result<Vec<String>, String> {
    let Some(inc) = &q.domain_include else {
        return Ok(sp
            .defaults
            .iter()
            .map(|f| format!("{}.{f}", sp.prefix))
            .collect());
    };
    let mut out: Vec<String> = Vec::new();
    for f in inc {
        let keys = if f == "*" {
            row.fields.keys().cloned().collect()
        } else {
            vec![sp.canonical(f)?]
        };
        for k in keys {
            if !out.contains(&k) {
                out.push(k);
            }
        }
    }
    Ok(out)
}

fn render(sp: &Spec, keys: &[String], row: &Row) -> Value {
    let mut m = Map::new();
    for k in keys {
        // A multi-valued field (`dependency.scope`) renders as one
        // comma-joined string, as on the original (REQ-AF-BUILDS-015).
        let v = match row.fields.get(k) {
            Some(Value::Array(_)) => Value::String(row.texts(k).join(",")),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        m.insert(sp.display(k), v);
    }
    Value::Object(m)
}

fn sort_cmp(a: &Row, b: &Row, keys: &[String]) -> Ordering {
    for k in keys {
        let (x, y) = (a.texts(k).join(","), b.texts(k).join(","));
        let o = match (x.parse::<f64>(), y.parse::<f64>()) {
            (Ok(x), Ok(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
            _ => x.cmp(&y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

/// Filter, order, page and render the rows of `q`'s domain: the
/// `{results, range}` answer, like [`super::eval::run`] for `items`.
/// Include and sort fields are checked even when no row matches.
pub fn run(q: &Query, criteria: &Criteria, rows: Vec<Row>) -> Result<Value, String> {
    let sp = spec(q.domain);
    if let Some(inc) = &q.domain_include {
        for f in inc.iter().filter(|f| *f != "*") {
            sp.canonical(f)?;
        }
    }
    let sort: Option<(bool, Vec<String>)> = match &q.domain_sort {
        Some((desc, fields)) => Some((
            *desc,
            fields
                .iter()
                .map(|f| sp.canonical(f))
                .collect::<Result<_, _>>()?,
        )),
        None => None,
    };
    let mut hits: Vec<Row> = rows.into_iter().filter(|r| matches(criteria, r)).collect();
    if let Some((desc, keys)) = &sort {
        hits.sort_by(|a, b| {
            let o = sort_cmp(a, b, keys);
            if *desc {
                o.reverse()
            } else {
                o
            }
        });
    }
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).min(DEFAULT_LIMIT);
    let mut results = Vec::new();
    for row in hits.iter().skip(q.offset as usize).take(limit as usize) {
        let keys = rendered_keys(&sp, q, row)?;
        results.push(render(&sp, &keys, row));
    }
    let n = results.len() as u64;
    Ok(json!({
        "results": results,
        "range": {
            "start_pos": q.offset,
            "end_pos": q.offset + n,
            "total": n,
            "limit": limit,
        }
    }))
}

/// The top-level `$eq` / `$match` operands on canonical `key` (to narrow
/// the SQL load; never drops a row [`run`] would keep).
pub fn pushed(c: &Criteria, key: &str) -> Vec<String> {
    fn top(c: &Criteria) -> Vec<&Criteria> {
        match c {
            Criteria::And(all) => all.iter().flat_map(top).collect(),
            other => vec![other],
        }
    }
    top(c)
        .into_iter()
        .filter_map(|c| match c {
            Criteria::Cmp(Subject::Related(k), op, want) if k == key => {
                super::eval::like_of(*op, want)
            }
            _ => None,
        })
        .collect()
}

/// The criteria as `items` criteria on the row's item, for repository
/// pruning: `<item prefix><field>` becomes the item field; everything else
/// stays a relation, which pruning reads as unknown.
pub fn item_view(sp: &Spec, c: &Criteria) -> Criteria {
    let prefix = sp.item_prefix();
    match c {
        Criteria::And(all) => Criteria::And(all.iter().map(|c| item_view(sp, c)).collect()),
        Criteria::Or(any) => Criteria::Or(any.iter().map(|c| item_view(sp, c)).collect()),
        Criteria::Msp(all) => Criteria::Msp(all.iter().map(|c| item_view(sp, c)).collect()),
        Criteria::Cmp(Subject::Related(k), op, want) => {
            match k
                .strip_prefix(&prefix)
                .and_then(super::parser::Field::parse)
            {
                Some(f) => Criteria::Cmp(Subject::Field(f), *op, want.clone()),
                None => c.clone(),
            }
        }
        other => other.clone(),
    }
}

/// Whether the criteria name `op` at all (`$eq` on a field), for tests.
#[cfg(test)]
fn first_cmp(c: &Criteria) -> Option<(&Subject, super::parser::Op, &str)> {
    match c {
        Criteria::Cmp(s, op, w) => Some((s, *op, w)),
        Criteria::And(all) | Criteria::Or(all) | Criteria::Msp(all) => {
            all.iter().find_map(first_cmp)
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::super::parser::{parse, Field, Op};
    use super::*;

    fn q(text: &str) -> (Query, Criteria) {
        let q = parse(text).unwrap();
        let c = criteria(q.domain, q.domain_criteria.as_ref()).unwrap();
        (q, c)
    }

    fn build_row(name: &str, number: &str, prop: (&str, &str)) -> Row {
        let sp = spec(Domain::Builds);
        let mut r = Row::default();
        r.put(&sp, "name", name).put(&sp, "number", number).put(
            &sp,
            "repo",
            "artifactory-build-info",
        );
        r.props.push((prop.0.into(), prop.1.into()));
        r
    }

    #[test]
    fn keys_resolve_to_the_domain_prefix() {
        let sp = spec(Domain::Builds);
        assert_eq!(sp.canonical("name").unwrap(), "build.name");
        assert_eq!(sp.canonical("build.name").unwrap(), "build.name");
        assert_eq!(
            sp.canonical("module.artifact.name").unwrap(),
            "build.module.artifact.name"
        );
        assert!(sp.canonical("Name").is_err());
        assert!(sp.canonical("build.foo").is_err());
        assert!(sp.canonical("archive.entry.name").is_err());
        let a = spec(Domain::Artifacts);
        assert_eq!(
            a.canonical("module.build.name").unwrap(),
            "artifact.module.build.name"
        );
        let bp = spec(Domain::BuildProperties);
        assert_eq!(
            bp.canonical("build.name").unwrap(),
            "build.property.build.name"
        );
        assert_eq!(bp.display("build.property.key"), "build.property.key");
        assert_eq!(bp.display("build.property.build.name"), "build.name");
        let p = spec(Domain::Properties);
        assert_eq!(p.display("property.value"), "value");
        assert_eq!(p.canonical("item.repo").unwrap(), "property.item.repo");
    }

    #[test]
    fn every_documented_field_parses() {
        for text in [
            r#"artifacts.find({"name":"x","type":"jar","md5":"x","sha1":"x"})"#,
            r#"dependencies.find({"name":"x","scope":"compile","type":"jar","md5":"x","sha1":"x"})"#,
            r#"releases.find({"name":"x","version":"1","status":"x","type":"x","storing_repo":"x","signature":"x","source_service_id":"x","created":{"$gt":"2020"},"keep":0})"#,
            r#"release_artifacts.find({"path":"x"})"#,
            r#"stats.find({"item.repo":"x"})"#,
            r#"item.infos.find({"item.repo":"x"})"#,
        ] {
            q(text);
        }
        let p = parse(r#"builds.find({"nmae":"x"})"#).unwrap();
        assert!(criteria(p.domain, p.domain_criteria.as_ref()).is_err());
    }

    #[test]
    fn build_rows_filter_by_fields_and_properties() {
        let rows = vec![
            build_row("a", "1", ("env", "v1")),
            build_row("b", "2", ("env", "v2")),
        ];
        let (query, c) = q(r#"builds.find({"name":"a","@env":"v1"})"#);
        let out = run(&query, &c, rows.clone()).unwrap();
        assert_eq!(out["range"]["total"], 1);
        assert_eq!(out["results"][0]["build.name"], "a");
        assert_eq!(out["results"][0]["build.repo"], "artifactory-build-info");
        let (query, c) = q(r#"builds.find({"@env":"other"})"#);
        assert_eq!(run(&query, &c, rows.clone()).unwrap()["range"]["total"], 0);
        let (query, c) =
            q(r#"builds.find({"number":{"$gt":"0"}}).include("name").sort({"$desc":["name"]})"#);
        let out = run(&query, &c, rows).unwrap();
        assert_eq!(
            out["results"],
            json!([{"build.name":"b"},{"build.name":"a"}])
        );
    }

    #[test]
    fn absent_fields_fail_positive_and_pass_negative_operators() {
        let rows = vec![build_row("a", "1", ("k", "v"))];
        let (query, c) = q(r#"builds.find({"url":"x"})"#);
        assert_eq!(run(&query, &c, rows.clone()).unwrap()["range"]["total"], 0);
        let (query, c) = q(r#"builds.find({"url":{"$ne":"x"}})"#);
        assert_eq!(run(&query, &c, rows).unwrap()["range"]["total"], 1);
    }

    #[test]
    fn properties_render_bare_and_multi_values_compare_one_by_one() {
        let sp = spec(Domain::Properties);
        let mut r = Row::default();
        r.put(&sp, "key", "color")
            .put(&sp, "value", "blue")
            .put(&sp, "item.repo", "r");
        let mut d = Row::default();
        let dsp = spec(Domain::Dependencies);
        d.put(&dsp, "name", "dep")
            .put(&dsp, "scope", json!(["compile", "runtime"]));
        let (query, c) =
            q(r#"properties.find({"item.repo":"r","key":"color","value":{"$match":"b*"}})"#);
        let out = run(&query, &c, vec![r]).unwrap();
        assert_eq!(out["results"], json!([{"key":"color","value":"blue"}]));
        let (query, c) = q(r#"dependencies.find({"scope":"runtime"})"#);
        assert_eq!(run(&query, &c, vec![d]).unwrap()["range"]["total"], 1);
        let (query, c) = q(r#"builds.find({}).include("nope")"#);
        assert!(run(&query, &c, vec![]).is_err());
    }

    #[test]
    fn pushdown_and_item_view() {
        let (_, c) = q(r#"builds.find({"name":"n*x","number":"1"})"#);
        assert_eq!(pushed(&c, "build.name"), vec!["n*x"]);
        let (_, c) = q(r#"builds.find({"name":{"$match":"n*"}})"#);
        assert_eq!(pushed(&c, "build.name"), vec!["n%"]);
        let (_, c) = q(r#"builds.find({"$or":[{"name":"a"}]})"#);
        assert!(pushed(&c, "build.name").is_empty());
        let sp = spec(Domain::Properties);
        let (_, c) = q(r#"properties.find({"item.repo":"r","key":"k"})"#);
        let v = item_view(&sp, &c);
        assert_eq!(
            first_cmp(&v),
            Some((&Subject::Field(Field::Repo), Op::Eq, "r"))
        );
        assert_eq!(
            super::super::eval::named_repos(&v).unwrap().len(),
            1,
            "the repo bounds the load"
        );
    }
}
