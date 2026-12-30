//! `artifact_property` events raised by the storage API's property
//! changes (REQ-INTEGRATIONS-009): `added` per item and key set by
//! `PUT ?properties=`, `deleted` per item and key a `DELETE ?properties=`
//! actually removed.
//!
//! `data` is the item (`repo_key`, `path`, `name`, plus `sha256`/`size` for a
//! hosted file) with `property_key` and `property_values`.

use serde_json::{json, Value};

use super::artifact::{item_data, user_context};
use super::{emit, CompatEvent};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::content::deploy::find_item;

/// One property change of one item: `(path, key, values)`.
pub type Change = (String, String, Vec<String>);

/// The changes of setting `props` on every path of `paths`.
pub fn set_changes(paths: &[String], props: &[(String, Vec<String>)]) -> Vec<Change> {
    paths
        .iter()
        .flat_map(|p| {
            props
                .iter()
                .map(move |(k, v)| (p.clone(), k.clone(), v.clone()))
        })
        .collect()
}

/// `data` of a property event about `path` of `repo`; `item` is the hosted
/// file at that path, if any (folders and cache entries have none).
pub fn property_data(
    repo: &str,
    path: &str,
    item: Option<&crate::compat::content::deploy::Item>,
    key: &str,
    values: &[String],
) -> Value {
    let mut data = match item {
        Some(item) => item_data(repo, item),
        None => {
            let path = path.trim_start_matches('/');
            let name = path.rsplit('/').next().unwrap_or(path);
            json!({"repo_key": repo, "path": path, "name": name})
        }
    };
    data["property_key"] = json!(key);
    data["property_values"] = json!(values);
    data
}

/// Raise `artifact_property.<event_type>` for each change on repository
/// `repo` (`base` is the request's `<origin>/artifactory`). One indexed
/// query when nobody subscribes.
pub async fn changed(
    state: &SharedState,
    caller: &AuthExtension,
    base: &str,
    repo: &str,
    event_type: &str,
    changes: Vec<Change>,
) {
    if changes.is_empty() || !super::emit::wanted(&state.db, "artifact_property", event_type).await
    {
        return;
    }
    let origin = base.strip_suffix("/artifactory").unwrap_or(base);
    let mut last: Option<(String, Option<crate::compat::content::deploy::Item>)> = None;
    for (path, key, values) in changes {
        if last.as_ref().map(|(p, _)| p.as_str()) != Some(path.as_str()) {
            let item = find_item(state, repo, &path).await;
            last = Some((path.clone(), item));
        }
        let item = last.as_ref().and_then(|(_, i)| i.as_ref());
        let data = property_data(repo, &path, item, &key, &values);
        let mut ev = CompatEvent::new("artifact_property", event_type, data)
            .repo(repo)
            .origin(origin);
        if let Some(actor) = user_context(Some(caller), None) {
            ev = ev.actor(actor);
        }
        emit(state, ev).await;
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::content::deploy::Item;

    #[test]
    fn set_changes_cross_paths_and_keys() {
        let c = set_changes(
            &["a".into(), "a/b".into()],
            &[
                ("k".into(), vec!["v1".into(), "v2".into()]),
                ("j".into(), vec![]),
            ],
        );
        assert_eq!(c.len(), 4);
        assert_eq!(
            c[0],
            ("a".into(), "k".into(), vec!["v1".into(), "v2".into()])
        );
        assert_eq!(c[1].1, "j");
        assert_eq!(c[2].0, "a/b");
    }

    #[test]
    fn property_data_of_a_folder_names_the_path() {
        let d = property_data("r", "/p/q", None, "k", &["v".into()]);
        assert_eq!(d["repo_key"], "r");
        assert_eq!(d["path"], "p/q");
        assert_eq!(d["name"], "q");
        assert_eq!(d["property_key"], "k");
        assert_eq!(d["property_values"], json!(["v"]));
        assert!(d.get("sha256").is_none());
    }

    #[test]
    fn property_data_of_a_file_carries_the_item() {
        let item = Item {
            path: "p/p.txt".into(),
            size: 3,
            sha1: None,
            md5: None,
            sha256: "abc".into(),
            mime_type: "text/plain".into(),
            created: chrono::Utc::now(),
            created_by: None,
        };
        let d = property_data(
            "r",
            "p/p.txt",
            Some(&item),
            "igkey",
            &["v1".into(), "v2".into()],
        );
        assert_eq!(d["name"], "p.txt");
        assert_eq!(d["sha256"], "abc");
        assert_eq!(d["size"], 3);
        assert_eq!(d["property_values"], json!(["v1", "v2"]));
    }
}
