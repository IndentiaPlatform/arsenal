//! Container repositories in AQL (REQ-JF-CLI-018).
//!
//! The registry stores one `artifacts` row per manifest at
//! `v2/<image>/manifests/<ref>`, but Artifactory clients find an image
//! through its folder tree: `jf rt podman-push --build-name` and
//! `jf rt build-docker-create` search `items.find({"repo":r,"path":"<image>/<tag>",...})`
//! for `manifest.json` and the `sha256__<hex>` layers. For every container
//! repository among the candidates this module swaps the native `v2/...`
//! rows for the synthetic layout of [`crate::compat::oci_storage`].
//!
//! Hook: one call to [`with_container_layout`] in `aql::search`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use uuid::Uuid;

use super::eval::{self, FolderProps, Item};
use super::parser::{Criteria, Field, Op, Subject};
use crate::api::SharedState;
use crate::compat::content::deploy::Item as StoredItem;
use crate::compat::error::ArtifactoryError;
use crate::compat::oci_storage;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Property rows read for the container repositories of one query.
const PROP_CAP: i64 = 500_000;

/// The parent folders every match of `c` must lie in, when `c` pins them
/// with `path` `$eq` criteria (`None`: any folder). Lets a lookup of one tag
/// folder read only that tag's manifest.
pub fn folder_hint(c: &Criteria) -> Option<BTreeSet<String>> {
    match c {
        Criteria::Cmp(Subject::Field(Field::Path), Op::Eq, v) => {
            Some(BTreeSet::from([v.trim_matches('/').to_string()]))
        }
        Criteria::Cmp(..) => None,
        // Every operand must hold (`$msp` too): the narrowest pinned set wins.
        Criteria::And(all) | Criteria::Msp(all) => {
            all.iter().filter_map(folder_hint).min_by_key(BTreeSet::len)
        }
        // One operand holds: only bounded when each operand is.
        Criteria::Or(any) => {
            let mut out = BTreeSet::new();
            for c in any {
                out.extend(folder_hint(c)?);
            }
            Some(out)
        }
    }
}

/// Whether a repository path belongs to the registry's own `v2/` tree, which
/// Artifactory does not show.
pub fn is_registry_path(path: &str, name: &str) -> bool {
    let full = if path == "." {
        name.to_string()
    } else {
        format!("{path}/{name}")
    };
    full == "v2" || full.starts_with("v2/")
}

/// An AQL item for a file of the synthetic tree.
pub fn to_item(repo: &str, f: &StoredItem, properties: Vec<(String, String)>) -> Item {
    let full = f.path.trim_matches('/');
    let (path, name) = eval::split_path(full);
    Item {
        repo: repo.to_string(),
        path,
        name,
        folder: false,
        size: f.size,
        created: f.created,
        modified: f.created,
        md5: f.md5.clone(),
        sha1: f.sha1.clone(),
        sha256: Some(f.sha256.clone()),
        properties,
        ext: super::fields_ext::ItemExt {
            created_by: f.created_by.clone(),
            modified_by: f.created_by.clone(),
            ..Default::default()
        },
    }
}

/// `items` with the `v2/` rows of `containers` replaced by `synthetic`
/// (files and their folders). A folder already present (the root) is kept
/// once.
pub fn splice(
    items: Vec<Item>,
    containers: &BTreeSet<String>,
    synthetic: Vec<Item>,
    folder_props: &FolderProps,
) -> Vec<Item> {
    let mut out: Vec<Item> = items
        .into_iter()
        .filter(|i| !(containers.contains(&i.repo) && is_registry_path(&i.path, &i.name)))
        .collect();
    let seen: BTreeSet<(String, String, String)> = out
        .iter()
        .filter(|i| i.folder)
        .map(|i| (i.repo.clone(), i.path.clone(), i.name.clone()))
        .collect();
    for i in eval::with_folders(synthetic, folder_props) {
        if i.folder && seen.contains(&(i.repo.clone(), i.path.clone(), i.name.clone())) {
            continue;
        }
        out.push(i);
    }
    out
}

/// The container repositories among `keys`.
async fn containers(
    state: &SharedState,
    keys: &HashMap<Uuid, String>,
) -> ApiResult<Vec<(Uuid, String)>> {
    let ids: Vec<Uuid> = keys.keys().copied().collect();
    let rows: Vec<(Uuid, String)> =
        arsenal_store::query_as("SELECT id, format::text FROM repositories WHERE id = ANY($1)")
            .bind(&ids)
            .fetch_all(&state.db)
            .await
            .map_err(|e| ArtifactoryError::from(crate::error::AppError::Database(e.to_string())))?;
    Ok(rows
        .into_iter()
        .filter(|(_, format)| oci_storage::is_container_format(format))
        .filter_map(|(id, _)| keys.get(&id).map(|k| (id, k.clone())))
        .collect())
}

/// `items` (as loaded for `keys`) with the Artifactory layout of the
/// container repositories among them.
pub async fn with_container_layout(
    state: &SharedState,
    keys: &HashMap<Uuid, String>,
    criteria: &Criteria,
    items: Vec<Item>,
) -> ApiResult<Vec<Item>> {
    if keys.is_empty() {
        return Ok(items);
    }
    let repos = containers(state, keys).await?;
    if repos.is_empty() {
        return Ok(items);
    }
    let ids: Vec<Uuid> = repos.iter().map(|(id, _)| *id).collect();
    let prop_rows: Vec<(Uuid, String, String, String)> = arsenal_store::query_as(
        "SELECT repository_id, path, key, value FROM compat_properties \
         WHERE repository_id = ANY($1) ORDER BY repository_id, path, key, value LIMIT $2",
    )
    .bind(&ids)
    .bind(PROP_CAP + 1)
    .fetch_all(&state.db)
    .await
    .map_err(|e| ArtifactoryError::from(crate::error::AppError::Database(e.to_string())))?;
    if prop_rows.len() as i64 > PROP_CAP {
        return Err(ArtifactoryError::bad_request(format!(
            "AQL query too broad: more than {PROP_CAP} property rows, narrow it by repository or path"
        )));
    }
    let mut props: FolderProps = BTreeMap::new();
    for (id, path, k, v) in prop_rows {
        if let Some((_, repo)) = repos.iter().find(|(rid, _)| *rid == id) {
            props
                .entry((repo.clone(), path.trim_matches('/').to_string()))
                .or_default()
                .push((k, v));
        }
    }
    let folders: Vec<String> = match folder_hint(&eval::effective(criteria)) {
        Some(set) => set.into_iter().collect(),
        None => vec![String::new()],
    };
    let mut synthetic = Vec::new();
    for (id, repo) in &repos {
        let mut files: BTreeMap<String, StoredItem> = BTreeMap::new();
        for folder in &folders {
            files.extend(oci_storage::files(state, *id, folder).await);
        }
        for (path, f) in files {
            let own = props
                .remove(&(repo.clone(), path.trim_matches('/').to_string()))
                .unwrap_or_default();
            synthetic.push(to_item(repo, &f, own));
        }
    }
    let names: BTreeSet<String> = repos.into_iter().map(|(_, k)| k).collect();
    Ok(splice(items, &names, synthetic, &props))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::super::parser::parse;
    use super::*;
    use chrono::{TimeZone, Utc};

    fn hint(q: &str) -> Option<Vec<String>> {
        let q = parse(q).unwrap();
        folder_hint(&eval::effective(&q.criteria)).map(|s| s.into_iter().collect())
    }

    #[test]
    fn the_jf_tag_lookup_pins_one_folder() {
        // Verbatim from `jf rt podman-push --build-name` (2.133.0).
        let q = r#"items.find({"path":{"$ne":"."},"$or":[{"$and":[{"repo":"r","path":"epimg/1","name":{"$match":"*"}}]}]}).include("name","repo","path","actual_md5","actual_sha1","sha256","size","type","modified","created","property")"#;
        assert_eq!(hint(q), Some(vec!["epimg/1".to_string()]));
    }

    #[test]
    fn hints_union_under_or_and_vanish_when_unbounded() {
        let both = r#"items.find({"$or":[{"path":"a/1"},{"path":"/b/2/"}]})"#;
        assert_eq!(hint(both), Some(vec!["a/1".into(), "b/2".into()]));
        let open = r#"items.find({"$or":[{"path":"a/1"},{"name":"x"}]})"#;
        assert_eq!(hint(open), None);
        assert_eq!(hint(r#"items.find({"path":{"$match":"a/*"}})"#), None);
        assert_eq!(hint(r#"items.find({"sha256":"abc"})"#), None);
    }

    #[test]
    fn registry_paths_are_the_v2_tree() {
        assert!(is_registry_path(".", "v2"));
        assert!(is_registry_path("v2/img/manifests", "1"));
        assert!(!is_registry_path(".", "v2x"));
        assert!(!is_registry_path("img/1", "manifest.json"));
    }

    fn at(s: i64) -> chrono::DateTime<Utc> {
        Utc.timestamp_opt(s, 0).unwrap()
    }

    fn stored(path: &str) -> StoredItem {
        StoredItem {
            path: path.into(),
            size: 7,
            sha1: Some("s1".into()),
            md5: None,
            sha256: "abc".into(),
            mime_type: "application/octet-stream".into(),
            created: at(5),
            created_by: None,
        }
    }

    fn native(repo: &str, full: &str) -> Item {
        let (path, name) = eval::split_path(full);
        Item {
            repo: repo.into(),
            path,
            name,
            folder: false,
            size: 1,
            created: at(1),
            modified: at(1),
            md5: None,
            sha1: None,
            sha256: Some("n".into()),
            properties: vec![],
            ext: Default::default(),
        }
    }

    #[test]
    fn splice_swaps_the_registry_tree_for_the_artifactory_layout() {
        let loaded = eval::with_folders(
            vec![
                native("d", "v2/img/manifests/1"),
                native("g", "v2/kept.txt"),
            ],
            &FolderProps::new(),
        );
        let containers = BTreeSet::from(["d".to_string()]);
        let synthetic = vec![
            to_item(
                "d",
                &stored("img/1/manifest.json"),
                vec![("build.name".into(), "b".into())],
            ),
            to_item("d", &stored("img/1/sha256__abc"), vec![]),
        ];
        let mut props = FolderProps::new();
        props.insert(("d".into(), "img".into()), vec![("k".into(), "v".into())]);
        let out = splice(loaded, &containers, synthetic, &props);
        let mut seen: Vec<String> = out
            .iter()
            .map(|i| format!("{}:{}/{}:{}", i.repo, i.path, i.name, i.folder))
            .collect();
        seen.sort();
        assert_eq!(
            seen,
            vec![
                "d:./.:true",
                "d:./img:true",
                "d:img/1/manifest.json:false",
                "d:img/1/sha256__abc:false",
                "d:img/1:true",
                "g:./.:true",
                "g:./v2:true",
                "g:v2/kept.txt:false",
            ]
        );
        let m = out.iter().find(|i| i.name == "manifest.json").unwrap();
        assert_eq!(m.properties, vec![("build.name".into(), "b".into())]);
        assert_eq!(m.sha1.as_deref(), Some("s1"));
        let img = out.iter().find(|i| i.folder && i.name == "img").unwrap();
        assert_eq!(img.properties, vec![("k".into(), "v".into())]);
    }
}
