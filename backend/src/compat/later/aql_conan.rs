//! Conan folders in AQL `path` criteria (part of hook **H5**, PLAN-rest 4.5).
//!
//! Artifactory lays a Conan v2 revision out as
//! `<user>/<name>/<version>/<channel>/<rrev>/export/<file>` (recipe) and
//! `.../<rrev>/package/<pid>/<prev>/<file>` (package). The native handler
//! stores the same files below its v2 URL space,
//! `<name>/<version>/<user>/<channel>/revisions/<rrev>/files/<file>` and
//! `.../revisions/<rrev>/packages/<pid>/revisions/<prev>/files/<file>`.
//!
//! `jf conan upload` collects the uploaded recipe and package files with
//! `items.find({"repo":"<r>","path":"<artifactory folder>"})`, records them
//! as build-info artifacts and stamps the build properties on the rows it
//! got back (REQ-JF-CLI-LATER-024). On a Conan repository each such `path`
//! criterion is rewritten to the `$or` of the Artifactory folder (where the
//! generated `.timestamp` lives) and the native folder, so the rows are the
//! stored files and the property stamp lands on them.
//!
//! The rewrite runs on the query text, before the base parser, like the
//! virtual-key rewrite of [`super::aql_repos`].

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::aql_ext::chain;
use crate::api::SharedState;
use crate::compat::aql::parser;
use crate::models::repository::RepositoryFormat;
use crate::services::repository_service::RepositoryService;

// ------------------------------------------------------------ pure parts ----

/// The native folder of an Artifactory Conan v2 folder (recipe `export` or
/// package revision), `None` for any other path.
pub fn native_folder(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        [u, n, v, c, rr, "export"] => Some(format!("{n}/{v}/{u}/{c}/revisions/{rr}/files")),
        [u, n, v, c, rr, "package", pid, pr] => Some(format!(
            "{n}/{v}/{u}/{c}/revisions/{rr}/packages/{pid}/revisions/{pr}/files"
        )),
        _ => None,
    }
}

/// The folder a `path` criterion compares with `$eq`: a plain string or
/// `{"$eq": "<path>"}`.
fn eq_path(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s),
        Value::Object(o) if o.len() == 1 => o.get("$eq").and_then(Value::as_str),
        _ => None,
    }
}

/// `v` with every `"path": <Artifactory Conan folder>` replaced by the `$or`
/// of that folder and its native one. Other criteria of the same object are
/// `$and`ed, so nothing clashes with an existing `$or`.
pub fn rewrite_value(v: Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.into_iter().map(rewrite_value).collect()),
        Value::Object(o) => {
            let target = o
                .get("path")
                .and_then(eq_path)
                .and_then(|p| native_folder(p).map(|n| (p.to_string(), n)));
            let mut rest: Map<String, Value> =
                o.into_iter().map(|(k, v)| (k, rewrite_value(v))).collect();
            let Some((layout, native)) = target else {
                return Value::Object(rest);
            };
            rest.remove("path");
            let or = serde_json::json!({ "$or": [{ "path": layout }, { "path": native }] });
            if rest.is_empty() {
                or
            } else {
                serde_json::json!({ "$and": [or, Value::Object(rest)] })
            }
        }
        other => other,
    }
}

/// `text` with the `find` criteria of an items query rewritten by
/// [`rewrite_value`]; `None` when nothing changes.
pub fn rewrite_find(text: &str) -> Option<String> {
    let ch = chain(text)?;
    if ch.domain != "items" {
        return None;
    }
    let find = ch.calls.iter().find(|c| c.name == "find")?;
    let args: Value = serde_json::from_str(find.args.trim()).ok()?;
    let rewritten = rewrite_value(args.clone());
    if rewritten == args {
        return None;
    }
    Some(format!(
        "{}.find({}){}",
        &text[..find.span.0],
        rewritten,
        &text[find.span.1..]
    ))
}

// ---------------------------------------------------------------- wiring ----

/// Whether any of `keys` is a Conan repository.
async fn names_conan(state: &SharedState, keys: &BTreeSet<String>) -> bool {
    let service = RepositoryService::new(state.db.clone());
    for key in keys {
        if let Ok(repo) = service.get_by_key(key).await {
            if repo.format == RepositoryFormat::Conan {
                return true;
            }
        }
    }
    false
}

/// The query text with Conan folders mapped onto the native layout when the
/// query names a Conan repository; otherwise (or unparseable) unchanged.
pub async fn rewrite(state: &SharedState, text: String) -> String {
    let Some(candidate) = rewrite_find(&text) else {
        return text;
    };
    let Ok(q) = parser::parse(&text) else {
        return text;
    };
    if parser::parse(&candidate).is_err() {
        return text;
    }
    if names_conan(state, &super::aql_repos::repo_eq_keys(&q.criteria)).await {
        candidate
    } else {
        text
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recipe_and_package_folders_map_to_the_native_layout() {
        assert_eq!(
            native_folder("_/zlib/1.0/_/r1/export").as_deref(),
            Some("zlib/1.0/_/_/revisions/r1/files")
        );
        assert_eq!(
            native_folder("u/zlib/1.0/c/r1/package/p/p1").as_deref(),
            Some("zlib/1.0/u/c/revisions/r1/packages/p/revisions/p1/files")
        );
        assert_eq!(native_folder("_/zlib/1.0/_/r1"), None);
        assert_eq!(native_folder("_/zlib/1.0/_/r1/package/p"), None);
        assert_eq!(native_folder("a/b/c/d/e/other"), None);
    }

    #[test]
    fn a_path_criterion_becomes_the_or_of_both_folders() {
        let out = rewrite_value(json!({"repo": "c", "path": "_/z/1/_/r/export"}));
        assert_eq!(
            out,
            json!({"$and": [
                {"$or": [{"path": "_/z/1/_/r/export"}, {"path": "z/1/_/_/revisions/r/files"}]},
                {"repo": "c"}
            ]})
        );
        let eq = rewrite_value(json!({"path": {"$eq": "_/z/1/_/r/package/p/q"}}));
        assert_eq!(
            eq,
            json!({"$or": [
                {"path": "_/z/1/_/r/package/p/q"},
                {"path": "z/1/_/_/revisions/r/packages/p/revisions/q/files"}
            ]})
        );
    }

    #[test]
    fn other_paths_and_operators_stay() {
        let v = json!({"repo": "c", "path": {"$match": "_/z/*"}});
        assert_eq!(rewrite_value(v.clone()), v);
        let v = json!({"$or": [{"path": "a/b"}]});
        assert_eq!(rewrite_value(v.clone()), v);
    }

    #[test]
    fn the_cli_query_is_rewritten_and_the_chain_kept() {
        let text =
            r#"items.find({"repo": "c", "path": "_/z/1.0/_/r/export"}).include("name","property")"#;
        let out = rewrite_find(text).unwrap();
        assert!(out.starts_with("items.find({\"$and\""));
        assert!(out.contains("z/1.0/_/_/revisions/r/files"));
        assert!(out.ends_with(r#".include("name","property")"#));
        assert!(parser::parse(&out).is_ok());
        assert_eq!(rewrite_find(r#"items.find({"repo":"c"})"#), None);
        assert_eq!(
            rewrite_find(r#"builds.find({"path":"_/z/1/_/r/export"})"#),
            None
        );
    }
}
