//! Loaders of the AQL domains other than `items` (PLAN-core 4.1.5,
//! REQ-AF-SEARCH-009, 010, 011, 035; REQ-AF-BUILDS-015).
//!
//! - `builds`, `build.properties`, `build.promotions`, `modules`,
//!   `module.properties`, `artifacts`, `dependencies`: one or more rows per
//!   published run of `compat_build_info` the caller may read (R33), from
//!   the stored build-info body. `build.repo` is the run's build-info
//!   repository (`artifactory-build-info`).
//! - `properties`, `item.infos`, `stats`: rows of the readable items, loaded
//!   by the shared [`crate::compat::items::load`] (the `items` permission
//!   rule, REQ-AF-SEARCH-016).
//! - `releases`, `release_artifacts`: the fork keeps no release bundles, so
//!   no rows.
//!
//! The rows are evaluated by [`super::domain_rows`].

use axum::{
    http::{header, HeaderMap},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use md5::{Digest, Md5};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::access_tokens::presented_secret;
use crate::compat::auth::CompatAuthState;
use crate::compat::builds::BuildViewer;
use crate::compat::error::ArtifactoryError;

use super::domain_rows::{self, spec, Row, Spec};
use super::eval::{self, iso, Item};
use super::parser::{Domain, Field, Query, ALL_FIELDS};

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Visible build runs one query reads (R26, R36): more refuse the query.
const RUN_CAP: i64 = 20_000;

/// Answer a query of a non-`items` domain.
pub async fn search(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    headers: &HeaderMap,
    q: &Query,
) -> ApiResult<Response> {
    let criteria = domain_rows::criteria(q.domain, q.domain_criteria.as_ref())
        .map_err(ArtifactoryError::bad_request)?;
    let sp = spec(q.domain);
    let rows = match q.domain {
        Domain::Releases | Domain::ReleaseArtifacts => Vec::new(),
        Domain::Properties | Domain::ItemInfos | Domain::Stats => {
            let view = domain_rows::item_view(&sp, &criteria);
            let scope = super::item_scope(state, auth, user, headers, &view).await?;
            let mut items = super::load_items(state, &scope, &eval::Pushdown::default()).await?;
            if q.domain == Domain::Stats {
                super::load_stats(state, &scope, &mut items).await?;
            }
            item_rows(q.domain, &items)
        }
        _ => {
            let viewer =
                match crate::compat::builds::viewer(state, auth, user, presented_secret(headers))
                    .await
                {
                    Ok(v) => v,
                    Err(refusal) => return Ok(refusal),
                };
            let name_key = build_name_key(q.domain);
            let mut runs =
                load_runs(state, &domain_rows::pushed(&criteria, &name_key), &viewer).await?;
            if matches!(q.domain, Domain::Artifacts | Domain::Dependencies) {
                // R37 (M4 of the wave-core review): artifacts of repositories
                // the caller cannot read are absent, as on every build read.
                let bodies = runs.iter_mut().map(|r| std::mem::take(&mut r.body));
                let bodies = match crate::compat::builds::confined_all(
                    state,
                    user,
                    bodies.collect(),
                )
                .await
                {
                    Ok(b) => b,
                    Err(refusal) => return Ok(refusal),
                };
                for (run, body) in runs.iter_mut().zip(bodies) {
                    run.body = body;
                }
            }
            runs.iter().flat_map(|r| build_rows(q.domain, r)).collect()
        }
    };
    let permit = super::acquire_slot(&super::AQL_PERMITS, super::AQL_WAIT).await?;
    let q = q.clone();
    let out = super::evaluate(permit, move || {
        domain_rows::run(&q, &criteria, rows).map(|v| eval::body(&v))
    })
    .await?
    .map_err(ArtifactoryError::bad_request)?;
    Ok(([(header::CONTENT_TYPE, "application/json")], out).into_response())
}

// ------------------------------------------------------------- builds ----

/// One published run with what its rows show.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub name: String,
    pub number: String,
    pub started: DateTime<Utc>,
    pub body: Value,
    pub created_at: DateTime<Utc>,
    pub repo: String,
    pub created_by: Option<String>,
}

type RunRow = (
    String,
    String,
    DateTime<Utc>,
    Value,
    DateTime<Utc>,
    String,
    Option<Uuid>,
    Option<String>,
);

/// The canonical key of the build name in `d`'s rows (to narrow the load).
fn build_name_key(d: Domain) -> String {
    let base = build_base(d);
    format!("{}.{base}name", spec(d).prefix)
}

/// Where a domain's rows keep their build's fields, below the prefix.
fn build_base(d: Domain) -> &'static str {
    match d {
        Domain::Builds => "",
        Domain::BuildProperties | Domain::BuildPromotions => "build.",
        Domain::Modules => "build.",
        Domain::ModuleProperties => "module.build.",
        Domain::Artifacts | Domain::Dependencies => "module.build.",
        _ => "build.",
    }
}

/// Every run the viewer may read whose name matches every `like` pattern,
/// oldest first. Hidden runs never count against the cap (R44, B5).
async fn load_runs(
    state: &SharedState,
    like: &[String],
    viewer: &BuildViewer,
) -> ApiResult<Vec<Run>> {
    use futures::TryStreamExt;
    let sql = format!(
        "SELECT c.name, c.number, c.started, c.body, c.created_at, c.repo, c.created_by, \
                u.username \
         FROM compat_build_info c LEFT JOIN users u ON u.id = c.created_by \
         WHERE {} ORDER BY c.name, c.started, c.number",
        super::all_like("c.name", 1)
    );
    let mut rows = arsenal_store::query_as::<_, RunRow>(arsenal_store::AssertSqlSafe(sql))
        .bind(like)
        .fetch(&state.db);
    let mut out = Vec::new();
    while let Some(row) = rows.try_next().await.map_err(super::db_err)? {
        let (name, number, started, body, created_at, repo, owner, created_by) = row;
        if !viewer.sees(&name, &number, owner) {
            continue;
        }
        out.push(Run {
            name,
            number,
            started,
            body,
            created_at,
            repo,
            created_by,
        });
        if super::exceeds(out.len() as i64, RUN_CAP) {
            return Err(super::too_broad(RUN_CAP, "build runs"));
        }
    }
    Ok(out)
}

fn text(v: &Value) -> Value {
    match v {
        Value::Null | Value::String(_) => v.clone(),
        other => Value::String(other.to_string()),
    }
}

/// `(key, value)` of a JSON object of properties.
fn props_of(v: &Value) -> Vec<(String, String)> {
    v.as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    (k.clone(), v)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn put_build(row: &mut Row, sp: &Spec, base: &str, run: &Run) {
    let started = run
        .body
        .get("started")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| iso(run.started));
    let f = |rel: &str| format!("{base}{rel}");
    row.put(sp, &f("name"), run.name.clone())
        .put(sp, &f("number"), run.number.clone())
        .put(sp, &f("repo"), run.repo.clone())
        .put(sp, &f("started"), started)
        .put(
            sp,
            &f("url"),
            text(run.body.get("url").unwrap_or(&Value::Null)),
        )
        .put(sp, &f("created"), iso(run.created_at))
        .put(sp, &f("created_by"), json!(run.created_by))
        .put(sp, &f("modified"), iso(run.created_at))
        .put(sp, &f("modified_by"), json!(run.created_by));
}

fn put_module(row: &mut Row, sp: &Spec, base: &str, m: &Value) {
    row.put(
        sp,
        &format!("{base}name"),
        text(m.get("id").unwrap_or(&Value::Null)),
    )
    .put(
        sp,
        &format!("{base}type"),
        text(m.get("type").unwrap_or(&Value::Null)),
    );
}

/// The name of a build artifact: its `name`, else the last segment of its
/// `path`, else its `id`.
fn artifact_name(a: &Value) -> Value {
    if let Some(n) = a.get("name").and_then(Value::as_str) {
        return json!(n);
    }
    if let Some(p) = a.get("path").and_then(Value::as_str) {
        return json!(p.rsplit('/').next().unwrap_or(p));
    }
    text(a.get("id").unwrap_or(&Value::Null))
}

fn put_checksums(row: &mut Row, sp: &Spec, a: &Value) {
    for k in ["md5", "sha1", "sha256"] {
        row.put(sp, k, text(a.get(k).unwrap_or(&Value::Null)));
    }
    row.put(sp, "type", text(a.get("type").unwrap_or(&Value::Null)));
}

/// The rows of one run in a build domain.
pub fn build_rows(d: Domain, run: &Run) -> Vec<Row> {
    let sp = spec(d);
    let base = build_base(d);
    let new = || {
        let mut r = Row::default();
        put_build(&mut r, &sp, base, run);
        r
    };
    let build_props = props_of(run.body.get("properties").unwrap_or(&Value::Null));
    let modules = array(&run.body, "modules");
    let mut out = Vec::new();
    match d {
        Domain::Builds => {
            let mut r = new();
            r.props = build_props;
            out.push(r);
        }
        Domain::BuildProperties => {
            for (k, v) in build_props {
                let mut r = new();
                r.put(&sp, "key", k).put(&sp, "value", v);
                out.push(r);
            }
        }
        Domain::BuildPromotions => {
            for s in array(&run.body, "statuses") {
                let mut r = new();
                let g = |k: &str| text(s.get(k).unwrap_or(&Value::Null));
                r.put(&sp, "status", g("status"))
                    .put(&sp, "comment", g("comment"))
                    .put(&sp, "repo", g("repository"))
                    .put(&sp, "created", g("timestamp"))
                    .put(&sp, "created_by", g("ciUser"))
                    .put(&sp, "user", g("user"));
                out.push(r);
            }
        }
        Domain::Modules => {
            for m in modules {
                let mut r = new();
                put_module(&mut r, &sp, "", m);
                r.props = props_of(m.get("properties").unwrap_or(&Value::Null));
                out.push(r);
            }
        }
        Domain::ModuleProperties => {
            for m in modules {
                for (k, v) in props_of(m.get("properties").unwrap_or(&Value::Null)) {
                    let mut r = new();
                    put_module(&mut r, &sp, "module.", m);
                    r.put(&sp, "key", k).put(&sp, "value", v);
                    out.push(r);
                }
            }
        }
        Domain::Artifacts | Domain::Dependencies => {
            let list = if d == Domain::Artifacts {
                "artifacts"
            } else {
                "dependencies"
            };
            for m in modules {
                for a in array(m, list) {
                    let mut r = new();
                    put_module(&mut r, &sp, "module.", m);
                    put_checksums(&mut r, &sp, a);
                    if d == Domain::Artifacts {
                        r.put(&sp, "name", artifact_name(a));
                    } else {
                        r.put(&sp, "name", text(a.get("id").unwrap_or(&Value::Null)))
                            .put(
                                &sp,
                                "scope",
                                a.get("scopes").cloned().unwrap_or(Value::Null),
                            );
                    }
                    out.push(r);
                }
            }
        }
        _ => {}
    }
    out
}

// -------------------------------------------------------------- items ----

/// The MD5 of an item's property set: the sorted `key=value` lines.
pub fn props_md5(props: &[(String, String)]) -> String {
    let mut lines: Vec<String> = props.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    lines.sort();
    hex::encode(Md5::digest(lines.concat().as_bytes()))
}

fn put_item(row: &mut Row, sp: &Spec, item: &Item) {
    let base = if sp.prefix == "item" { "" } else { "item." };
    for f in ALL_FIELDS {
        let v = match f {
            Field::Size | Field::Depth => json!(eval::field_value(item, f).parse::<i64>().ok()),
            _ => json!(eval::field_value(item, f)),
        };
        row.put(sp, &format!("{base}{}", f.key()), v);
    }
}

/// The rows of the loaded items in an item-based domain: one per property
/// value (`properties`, files and folders), one per file (`item.infos`,
/// `stats`).
pub fn item_rows(d: Domain, items: &[Item]) -> Vec<Row> {
    let sp = spec(d);
    let mut out = Vec::new();
    for item in items {
        let new = || {
            let mut r = Row::default();
            put_item(&mut r, &sp, item);
            r.props = item.properties.clone();
            r
        };
        match d {
            Domain::Properties => {
                for (k, v) in &item.properties {
                    let mut r = new();
                    r.put(&sp, "key", k.clone()).put(&sp, "value", v.clone());
                    out.push(r);
                }
            }
            Domain::ItemInfos if !item.folder => {
                let mut r = new();
                r.put(&sp, "props_md5", props_md5(&item.properties))
                    .put(&sp, "props_modified", iso(item.modified))
                    .put(&sp, "props_modofied_by", json!(item.ext.modified_by));
                out.push(r);
            }
            Domain::Stats if !item.folder => {
                let mut r = new();
                let s = item.ext.stats.clone().unwrap_or_default();
                r.put(&sp, "downloads", s.downloads)
                    .put(&sp, "downloaded", json!(s.last_downloaded.map(iso)))
                    .put(&sp, "downloaded_by", json!(s.last_downloaded_by))
                    .put(&sp, "remote_downloads", s.remote_downloads)
                    .put(
                        &sp,
                        "remote_downloaded",
                        json!(s.remote_last_downloaded.map(iso)),
                    )
                    .put(
                        &sp,
                        "remote_downloaded_by",
                        json!(s.remote_last_downloaded_by),
                    )
                    .put(&sp, "remote_origin", Value::Null)
                    .put(&sp, "remote_path", Value::Null);
                out.push(r);
            }
            _ => {}
        }
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::super::parser::parse;
    use super::*;

    fn run() -> Run {
        Run {
            name: "b".into(),
            number: "1".into(),
            started: Utc::now(),
            body: json!({
                "name": "b", "number": "1", "started": "2026-01-01T00:00:00.000+0000",
                "url": "http://ci/x",
                "properties": {"buildInfo.env.K": "v1"},
                "statuses": [{"status": "released", "repository": "r", "timestamp": "t", "user": "u"}],
                "modules": [{
                    "id": "m1", "type": "generic", "properties": {"mk": "mv"},
                    "artifacts": [{"name": "a.txt", "type": "txt", "sha1": "s1", "md5": "m5"},
                                  {"path": "x/b.txt"}],
                    "dependencies": [{"id": "dep", "scopes": ["runtime"], "sha1": "s1"}]
                }]
            }),
            created_at: Utc::now(),
            repo: "artifactory-build-info".into(),
            created_by: Some("admin".into()),
        }
    }

    fn answer(text: &str, rows: Vec<Row>) -> Value {
        let q = parse(text).unwrap();
        let c = domain_rows::criteria(q.domain, q.domain_criteria.as_ref()).unwrap();
        domain_rows::run(&q, &c, rows).unwrap()
    }

    #[test]
    fn a_run_explodes_into_each_build_domain() {
        let r = run();
        let b = answer(
            r#"builds.find({"name":"b","@buildInfo.env.K":"v1"})"#,
            build_rows(Domain::Builds, &r),
        );
        assert_eq!(b["range"]["total"], 1);
        assert_eq!(b["results"][0]["build.url"], "http://ci/x");
        assert_eq!(b["results"][0]["build.created_by"], "admin");
        assert_eq!(
            b["results"][0]["build.started"],
            "2026-01-01T00:00:00.000+0000"
        );
        let a = answer(
            r#"artifacts.find({"module.build.name":"b"})"#,
            build_rows(Domain::Artifacts, &r),
        );
        assert_eq!(a["results"][0]["artifact.name"], "a.txt");
        assert_eq!(a["results"][1]["artifact.name"], "b.txt");
        let d = answer(
            r#"dependencies.find({"module.build.name":"b"})"#,
            build_rows(Domain::Dependencies, &r),
        );
        assert_eq!(d["results"][0]["dependency.name"], "dep");
        assert_eq!(d["results"][0]["dependency.scope"], "runtime");
        let m = answer(
            r#"modules.find({"build.name":"b"})"#,
            build_rows(Domain::Modules, &r),
        );
        assert_eq!(m["results"], json!([{"module.name":"m1"}]));
        let p = answer(
            r#"build.properties.find({"build.name":"b"})"#,
            build_rows(Domain::BuildProperties, &r),
        );
        assert_eq!(
            p["results"],
            json!([{"build.property.key":"buildInfo.env.K","build.property.value":"v1"}])
        );
        let mp = answer(
            r#"module.properties.find({"module.name":"m1"})"#,
            build_rows(Domain::ModuleProperties, &r),
        );
        assert_eq!(mp["range"]["total"], 1);
        let pr = answer(
            r#"build.promotions.find({"status":"released"})"#,
            build_rows(Domain::BuildPromotions, &r),
        );
        assert_eq!(pr["results"][0]["build.promotion.repo"], "r");
        let none = answer(
            r#"modules.find({"build.name":"other"})"#,
            build_rows(Domain::Modules, &r),
        );
        assert_eq!(none["range"]["total"], 0);
    }

    #[test]
    fn the_build_name_key_is_where_the_rows_keep_it() {
        let r = run();
        for d in [
            Domain::Builds,
            Domain::BuildProperties,
            Domain::BuildPromotions,
            Domain::Modules,
            Domain::ModuleProperties,
            Domain::Artifacts,
            Domain::Dependencies,
        ] {
            let key = build_name_key(d);
            for row in build_rows(d, &r) {
                assert_eq!(row.fields.get(&key), Some(&json!("b")), "{d:?} {key}");
            }
        }
    }

    fn item(name: &str, folder: bool, props: &[(&str, &str)]) -> Item {
        Item {
            repo: "r".into(),
            path: "dir".into(),
            name: name.into(),
            folder,
            size: 6,
            created: Utc::now(),
            modified: Utc::now(),
            md5: None,
            sha1: None,
            sha256: None,
            properties: props
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ext: Default::default(),
        }
    }

    #[test]
    fn items_explode_into_properties_infos_and_stats() {
        let items = vec![
            item("a.txt", false, &[("color", "red"), ("size", "s")]),
            item("b.jar", false, &[("color", "blue")]),
            item("sub", true, &[]),
        ];
        let p = answer(
            r#"properties.find({"item.repo":"r"})"#,
            item_rows(Domain::Properties, &items),
        );
        assert_eq!(p["range"]["total"], 3);
        let p = answer(
            r#"properties.find({"item.repo":"r","key":"color","value":{"$match":"b*"}})"#,
            item_rows(Domain::Properties, &items),
        );
        assert_eq!(p["results"], json!([{"key":"color","value":"blue"}]));
        let i = answer(
            r#"item.infos.find({"item.repo":"r"})"#,
            item_rows(Domain::ItemInfos, &items),
        );
        assert_eq!(i["range"]["total"], 2, "files only");
        assert_eq!(
            i["results"][0]["item.props_md5"].as_str().unwrap().len(),
            32
        );
        let s = answer(
            r#"stats.find({"item.name":"a.txt"})"#,
            item_rows(Domain::Stats, &items),
        );
        assert_eq!(s["results"][0]["stat.downloads"], 0);
        let none = answer(
            r#"stats.find({"item.repo":"other"})"#,
            item_rows(Domain::Stats, &items),
        );
        assert_eq!(none["range"]["total"], 0);
    }

    #[test]
    fn props_md5_ignores_order() {
        let a = props_md5(&[("b".into(), "2".into()), ("a".into(), "1".into())]);
        let b = props_md5(&[("a".into(), "1".into()), ("b".into(), "2".into())]);
        assert_eq!(a, b);
        assert_ne!(a, props_md5(&[]));
    }
}
