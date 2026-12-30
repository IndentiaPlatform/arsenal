//! AQL mutations (PLAN-core 4.1.7).
//!
//! - `items.delete(...)` over the REST endpoint answers the matches and
//!   deletes nothing (REQ-AF-SEARCH-018): it is evaluated like a find by
//!   [`super::search`], so nothing here.
//! - `properties.update(<criteria>).keys(k...).newValue(v)`
//!   (REQ-AF-BUILDS-027): the property rows of the readable items that
//!   match the criteria and carry one of the named keys are answered with
//!   their value *before* the update (one row per property value,
//!   `{items:[{repo,path,name}], key, value}`), then every named key that
//!   matched on an item is rewritten to the single value `v`. Other keys
//!   are untouched; criteria matching nothing change nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use axum::{
    http::{header, HeaderMap},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAuthState;
use crate::compat::error::ArtifactoryError;

use super::domain_load::item_rows;
use super::domain_rows::{self, spec};
use super::eval::{self, Item};
use super::parser::{Action, Criteria, Domain, Query};

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// The rows a `properties.update` answers and the writes it makes.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UpdatePlan {
    /// `{items:[{repo,path,name}], key, value}` with the old value.
    pub rows: Vec<Value>,
    /// Per repository key: repository-relative path -> the named keys to
    /// rewrite there.
    pub writes: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}

/// Which property rows of `items` the update touches (pure).
pub fn plan(items: &[Item], criteria: &Criteria, keys: &[String]) -> UpdatePlan {
    let mut out = UpdatePlan::default();
    for item in items {
        let rows = item_rows(Domain::Properties, std::slice::from_ref(item));
        // `item_rows` yields one row per property, in `item.properties` order.
        for ((k, v), row) in item.properties.iter().zip(rows) {
            if !keys.contains(k) || !domain_rows::matches(criteria, &row) {
                continue;
            }
            out.rows.push(json!({
                "items": [{"repo": item.repo, "path": item.path, "name": item.name}],
                "key": k,
                "value": v,
            }));
            out.writes
                .entry(item.repo.clone())
                .or_default()
                .entry(crate::compat::items::full_path(item))
                .or_default()
                .insert(k.clone());
        }
    }
    out
}

/// The `{results, range}` answer of an update.
pub fn body(rows: Vec<Value>) -> Value {
    let n = rows.len();
    json!({
        "results": rows,
        "range": {"start_pos": 0, "end_pos": n, "total": n},
    })
}

/// Answer and apply `properties.update` (REQ-AF-BUILDS-027).
pub async fn update(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    headers: &HeaderMap,
    q: &Query,
) -> ApiResult<Response> {
    let Action::Update { keys, new_value } = &q.action else {
        return Err(ArtifactoryError::bad_request("not a properties.update"));
    };
    // REQ-AF-STORAGE (3.7): the same key-length rule as the storage API.
    let props: Vec<(String, Vec<String>)> = keys
        .iter()
        .map(|k| (k.clone(), vec![new_value.clone()]))
        .collect();
    crate::compat::storage_ext::metadata::validate_keys(&props)?;
    let criteria = domain_rows::criteria(Domain::Properties, q.domain_criteria.as_ref())
        .map_err(ArtifactoryError::bad_request)?;
    let view = domain_rows::item_view(&spec(Domain::Properties), &criteria);
    let scope = super::item_scope(state, auth, user, headers, &view).await?;
    let items = super::load_items(state, &scope, &eval::Pushdown::default()).await?;
    let plan = plan(&items, &criteria, keys);
    let ids: HashMap<&str, Uuid> = scope
        .repos
        .iter()
        .map(|(id, (key, _))| (key.as_str(), *id))
        .collect();
    // Every touched repository must allow the change before any is made.
    let mut targets = Vec::new();
    for (repo, paths) in &plan.writes {
        let Some(id) = ids.get(repo.as_str()).copied() else {
            continue;
        };
        require_annotate(state, user, id, repo).await?;
        targets.push((id, paths));
    }
    for (id, paths) in targets {
        // Group the paths by their key set: one write per group.
        let mut groups: BTreeMap<&BTreeSet<String>, Vec<String>> = BTreeMap::new();
        for (path, ks) in paths {
            groups.entry(ks).or_default().push(path.clone());
        }
        for (ks, paths) in groups {
            let set: Vec<(String, Vec<String>)> = ks
                .iter()
                .map(|k| (k.clone(), vec![new_value.clone()]))
                .collect();
            crate::compat::storage::set_properties(state, id, &paths, &set).await?;
        }
    }
    let out = body(plan.rows).to_string();
    Ok(([(header::CONTENT_TYPE, "application/json")], out).into_response())
}

/// The storage API's property rule (REQ-SECURITY-030): token scope
/// `write:artifacts`, then the `annotate` permission.
async fn require_annotate(
    state: &SharedState,
    user: &AuthExtension,
    repo_id: Uuid,
    key: &str,
) -> ApiResult<()> {
    let allowed = crate::compat::auth::token_allows(user, "write:artifacts", Some(repo_id))
        && crate::compat::auth::may_access_repo(state, user, repo_id, "annotate").await?;
    if allowed {
        Ok(())
    } else {
        Err(ArtifactoryError::forbidden(format!(
            "You do not have permission to annotate items of repository '{key}'"
        )))
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::aql::parser::parse;
    use chrono::Utc;

    fn item(name: &str, props: &[(&str, &str)]) -> Item {
        Item {
            repo: "r".into(),
            path: "a".into(),
            name: name.into(),
            folder: false,
            size: 1,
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

    fn criteria(text: &str) -> (Criteria, Vec<String>) {
        let q = parse(text).unwrap();
        let Action::Update { keys, .. } = q.action.clone() else {
            panic!("not an update");
        };
        let c = domain_rows::criteria(Domain::Properties, q.domain_criteria.as_ref()).unwrap();
        (c, keys)
    }

    #[test]
    fn update_answers_old_values_of_named_keys_only() {
        let items = vec![
            item("f.txt", &[("k1", "v1"), ("k2", "x"), ("k3", "y")]),
            item("g.txt", &[("k1", "other")]),
        ];
        let (c, keys) = criteria(
            r#"properties.update({"item.repo":"r","item.name":"f.txt"}).keys("k1","k2").newValue("nv")"#,
        );
        let p = plan(&items, &c, &keys);
        let kv: Vec<String> = p
            .rows
            .iter()
            .map(|r| {
                format!(
                    "{}={}",
                    r["key"].as_str().unwrap(),
                    r["value"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(kv, ["k1=v1", "k2=x"]);
        assert_eq!(
            p.rows[0]["items"][0],
            json!({"repo":"r","path":"a","name":"f.txt"})
        );
        let keys: Vec<&String> = p.writes["r"]["a/f.txt"].iter().collect();
        assert_eq!(keys, ["k1", "k2"]);
        assert_eq!(p.writes["r"].len(), 1);
        let b = body(p.rows);
        assert_eq!(b["range"]["total"], 2);
    }

    #[test]
    fn update_matching_nothing_writes_nothing() {
        let items = vec![item("f.txt", &[("k1", "v1")])];
        let (c, keys) =
            criteria(r#"properties.update({"item.repo":"none"}).keys("k1").newValue("q")"#);
        assert_eq!(plan(&items, &c, &keys), UpdatePlan::default());
        assert_eq!(body(Vec::new())["range"]["total"], 0);
    }
}
