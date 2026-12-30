//! Item fields beyond the CLI subset (PLAN-core 4.1.4, REQ-AF-SEARCH-006,
//! 007, 008, 017): the audit and checksum extras the shared item loader
//! ([`crate::compat::items`]) already reads, the `stat.*` download counters
//! (plan 1.4) and virtual repository keys in `repo` criteria.

use std::collections::BTreeSet;

use arsenal_store::StorePool;
use serde_json::{json, Map, Value};

use super::eval::{iso, Item};
use super::parser::{Criteria, Field, Op, Subject};
use crate::compat::content::policy;
use crate::compat::storage_ext::stats::DownloadStats;

/// A `stat.*` field of the statistics domain, nested per item under
/// `"stats"` (REQ-AF-SEARCH-007).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatField {
    Downloads,
    Downloaded,
    DownloadedBy,
    RemoteDownloads,
    RemoteDownloaded,
    RemoteDownloadedBy,
    RemoteOrigin,
    RemotePath,
}

/// Every stat field, in output order (`.include("stat")`).
pub const ALL_STATS: [StatField; 8] = [
    StatField::Downloads,
    StatField::Downloaded,
    StatField::DownloadedBy,
    StatField::RemoteDownloads,
    StatField::RemoteDownloaded,
    StatField::RemoteDownloadedBy,
    StatField::RemoteOrigin,
    StatField::RemotePath,
];

impl StatField {
    /// The field after `stat.`; `None` for an unknown name.
    pub fn parse(s: &str) -> Option<Self> {
        ALL_STATS.into_iter().find(|f| f.key() == s)
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Downloads => "downloads",
            Self::Downloaded => "downloaded",
            Self::DownloadedBy => "downloaded_by",
            Self::RemoteDownloads => "remote_downloads",
            Self::RemoteDownloaded => "remote_downloaded",
            Self::RemoteDownloadedBy => "remote_downloaded_by",
            Self::RemoteOrigin => "remote_origin",
            Self::RemotePath => "remote_path",
        }
    }

    /// The value criteria compare: an item never downloaded has no counter,
    /// so `{"$eq":null}` (an empty operand) matches it, `0` does not
    /// (REQ-AF-SEARCH-008).
    fn criterion_value(self, s: &DownloadStats) -> String {
        match self {
            Self::Downloads if s.downloads > 0 => s.downloads.to_string(),
            Self::RemoteDownloads if s.remote_downloads > 0 => s.remote_downloads.to_string(),
            Self::Downloaded => s.last_downloaded.map(iso).unwrap_or_default(),
            Self::DownloadedBy => s.last_downloaded_by.clone().unwrap_or_default(),
            Self::RemoteDownloaded => s.remote_last_downloaded.map(iso).unwrap_or_default(),
            Self::RemoteDownloadedBy => s.remote_last_downloaded_by.clone().unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// The rendered value: counters are numbers (`0` when never
    /// downloaded, as the original shows them), the rest strings or null.
    fn render(self, s: &DownloadStats) -> Value {
        match self {
            Self::Downloads => json!(s.downloads),
            Self::RemoteDownloads => json!(s.remote_downloads),
            Self::Downloaded => json!(s.last_downloaded.map(iso)),
            Self::DownloadedBy => json!(s.last_downloaded_by),
            Self::RemoteDownloaded => json!(s.remote_last_downloaded.map(iso)),
            Self::RemoteDownloadedBy => json!(s.remote_last_downloaded_by),
            Self::RemoteOrigin | Self::RemotePath => Value::Null,
        }
    }
}

/// What an item carries besides the CLI fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemExt {
    pub created_by: Option<String>,
    pub modified_by: Option<String>,
    /// Checksums the client sent with the deploy.
    pub original_md5: Option<String>,
    pub original_sha1: Option<String>,
    /// Keys of the virtual repositories containing the item's repository.
    pub virtual_repos: Vec<String>,
    /// Download counters; `None` when the query did not need them (read as
    /// never downloaded).
    pub stats: Option<DownloadStats>,
}

/// Root folder `0`, `dir/sub/a.txt` `3` (REQ-AF-SEARCH-006).
pub fn depth(item: &Item) -> usize {
    crate::compat::items::depth_of(&item.path, &item.name)
}

fn stats_of(item: &Item) -> DownloadStats {
    item.ext.stats.clone().unwrap_or_default()
}

/// The text criteria compare for an extended field; `None` for the CLI
/// fields [`super::eval`] reads itself.
pub fn value(item: &Item, f: Field) -> Option<String> {
    let e = &item.ext;
    Some(match f {
        Field::Depth => depth(item).to_string(),
        Field::CreatedBy => e.created_by.clone().unwrap_or_default(),
        Field::ModifiedBy => e.modified_by.clone().unwrap_or_default(),
        Field::Updated => iso(item.modified),
        Field::OriginalMd5 => e.original_md5.clone().unwrap_or_default(),
        Field::OriginalSha1 => e.original_sha1.clone().unwrap_or_default(),
        Field::VirtualRepos => e.virtual_repos.join(","),
        Field::Stat(s) => s.criterion_value(&stats_of(item)),
        _ => return None,
    })
}

/// The values a multi-valued field holds (`virtual_repos`), compared one
/// by one like property values.
pub fn values(item: &Item, f: Field) -> Option<&[String]> {
    (f == Field::VirtualRepos).then_some(item.ext.virtual_repos.as_slice())
}

/// The rendered value of an extended top-level field (`None`: not one).
pub fn render(item: &Item, f: Field) -> Option<Value> {
    let e = &item.ext;
    Some(match f {
        Field::Depth => json!(depth(item)),
        Field::CreatedBy => json!(e.created_by),
        Field::ModifiedBy => json!(e.modified_by),
        Field::OriginalMd5 => json!(e.original_md5),
        Field::OriginalSha1 => json!(e.original_sha1),
        Field::VirtualRepos => json!(e.virtual_repos),
        _ => return None,
    })
}

/// `"stats":[{...}]` for the included stat fields, nested per item
/// (REQ-AF-SEARCH-007); `None` when no stat field is included.
pub fn render_stats(item: &Item, fields: &[Field]) -> Option<Value> {
    let s = stats_of(item);
    let mut m = Map::new();
    for f in fields {
        if let Field::Stat(sf) = f {
            m.insert(sf.key().to_string(), sf.render(&s));
        }
    }
    (!m.is_empty()).then(|| json!([Value::Object(m)]))
}

/// Whether the query reads download counters (criteria or include), so
/// they must be loaded.
pub fn needs_stats(c: &Criteria, include: &[Field]) -> bool {
    fn in_criteria(c: &Criteria) -> bool {
        match c {
            Criteria::And(all) | Criteria::Or(all) | Criteria::Msp(all) => {
                all.iter().any(in_criteria)
            }
            Criteria::Cmp(s, ..) => matches!(s, Subject::Field(Field::Stat(_))),
        }
    }
    in_criteria(c) || include.iter().any(|f| matches!(f, Field::Stat(_)))
}

/// The `repo` `$eq` operands of `c`.
fn repo_eq_keys(c: &Criteria, out: &mut BTreeSet<String>) {
    match c {
        Criteria::And(all) | Criteria::Or(all) | Criteria::Msp(all) => {
            all.iter().for_each(|c| repo_eq_keys(c, out))
        }
        Criteria::Cmp(Subject::Field(Field::Repo), Op::Eq, k) => {
            out.insert(k.clone());
        }
        Criteria::Cmp(..) => {}
    }
}

/// `c` with every `"repo": <virtual>` replaced by the `$or` of its
/// non-virtual members (`members(key)`; `None` for a key that is no
/// virtual). Items keep their member's key (REQ-AF-SEARCH-017).
pub fn rewrite_virtuals(c: Criteria, members: &impl Fn(&str) -> Option<Vec<String>>) -> Criteria {
    match c {
        Criteria::And(all) => Criteria::And(
            all.into_iter()
                .map(|c| rewrite_virtuals(c, members))
                .collect(),
        ),
        Criteria::Or(all) => Criteria::Or(
            all.into_iter()
                .map(|c| rewrite_virtuals(c, members))
                .collect(),
        ),
        Criteria::Msp(all) => Criteria::Msp(
            all.into_iter()
                .map(|c| rewrite_virtuals(c, members))
                .collect(),
        ),
        Criteria::Cmp(Subject::Field(Field::Repo), Op::Eq, k) => match members(&k) {
            Some(keys) => Criteria::Or(
                keys.into_iter()
                    .map(|m| Criteria::Cmp(Subject::Field(Field::Repo), Op::Eq, m))
                    .collect(),
            ),
            None => Criteria::Cmp(Subject::Field(Field::Repo), Op::Eq, k),
        },
        other => other,
    }
}

/// [`rewrite_virtuals`] with the members read through the virtual walk of
/// [`policy::virtual_walk`] (nested virtuals expanded, cycles cut).
pub async fn expand_virtuals(db: &StorePool, c: Criteria) -> Criteria {
    let mut keys = BTreeSet::new();
    repo_eq_keys(&c, &mut keys);
    let mut resolved: std::collections::HashMap<String, Vec<String>> = Default::default();
    for key in keys {
        let Some(p) = policy::load(db, &key).await else {
            continue;
        };
        if p.is_virtual() {
            let walk = policy::virtual_walk(db, &p, "").await;
            resolved.insert(key, walk.leaves.into_iter().map(|l| l.key).collect());
        }
    }
    if resolved.is_empty() {
        return c;
    }
    rewrite_virtuals(c, &|k| resolved.get(k).cloned())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn item(path: &str, name: &str) -> Item {
        Item {
            repo: "r".into(),
            path: path.into(),
            name: name.into(),
            folder: false,
            size: 1,
            created: Utc::now(),
            modified: Utc::now(),
            md5: None,
            sha1: None,
            sha256: None,
            properties: vec![],
            ext: ItemExt::default(),
        }
    }

    #[test]
    fn stat_fields_parse_by_name() {
        assert_eq!(StatField::parse("downloads"), Some(StatField::Downloads));
        assert_eq!(
            StatField::parse("remote_downloaded_by"),
            Some(StatField::RemoteDownloadedBy)
        );
        assert_eq!(StatField::parse("remote_bogus_field"), None);
    }

    #[test]
    fn never_downloaded_is_null_in_criteria_but_zero_when_rendered() {
        let mut i = item("dir", "b.jar");
        let f = Field::Stat(StatField::Downloads);
        assert_eq!(value(&i, f).unwrap(), "");
        let out = render_stats(&i, &[f]).unwrap();
        assert_eq!(out, json!([{"downloads": 0}]));
        i.ext.stats = Some(DownloadStats {
            downloads: 1,
            last_downloaded: Some(Utc::now()),
            last_downloaded_by: Some("admin".into()),
            ..Default::default()
        });
        assert_eq!(value(&i, f).unwrap(), "1");
        let out = render_stats(
            &i,
            &[
                f,
                Field::Stat(StatField::DownloadedBy),
                Field::Name,
                Field::Stat(StatField::Downloaded),
            ],
        )
        .unwrap();
        assert_eq!(out[0]["downloads"], 1);
        assert_eq!(out[0]["downloaded_by"], "admin");
        assert!(out[0]["downloaded"].as_str().unwrap().ends_with('Z'));
        assert!(render_stats(&i, &[Field::Name]).is_none());
    }

    #[test]
    fn extended_values_and_rendering() {
        let mut i = item("dir/sub", "a.txt");
        i.ext.created_by = Some("admin".into());
        i.ext.virtual_repos = vec!["v1".into(), "v2".into()];
        assert_eq!(value(&i, Field::Depth).unwrap(), "3");
        assert_eq!(render(&i, Field::Depth).unwrap(), json!(3));
        assert_eq!(value(&i, Field::CreatedBy).unwrap(), "admin");
        assert_eq!(value(&i, Field::OriginalMd5).unwrap(), "");
        assert_eq!(render(&i, Field::OriginalMd5).unwrap(), Value::Null);
        assert_eq!(
            render(&i, Field::VirtualRepos).unwrap(),
            json!(["v1", "v2"])
        );
        assert_eq!(values(&i, Field::VirtualRepos).unwrap().len(), 2);
        assert!(values(&i, Field::Name).is_none());
        assert!(value(&i, Field::Name).is_none());
        assert!(render(&i, Field::Name).is_none());
        assert_eq!(depth(&item(".", ".")), 0);
    }

    #[test]
    fn stats_are_loaded_only_when_named() {
        let q = super::super::parser::parse(
            r#"items.find({"stat.downloads":{"$gt":0}}).include("name")"#,
        )
        .unwrap();
        assert!(needs_stats(&q.criteria, &[]));
        let plain = super::super::parser::parse(r#"items.find({"name":"x"})"#).unwrap();
        assert!(!needs_stats(&plain.criteria, &[Field::Name]));
        assert!(needs_stats(
            &plain.criteria,
            &[Field::Stat(StatField::Downloads)]
        ));
    }

    #[test]
    fn a_virtual_repo_criterion_becomes_its_members() {
        let q = super::super::parser::parse(
            r#"items.find({"$and":[{"repo":"v"},{"$or":[{"repo":"l"},{"name":"x"}]}]})"#,
        )
        .unwrap();
        let mut keys = BTreeSet::new();
        repo_eq_keys(&q.criteria, &mut keys);
        assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["l", "v"]);
        let members = |k: &str| (k == "v").then(|| vec!["a".to_string(), "b".to_string()]);
        let out = rewrite_virtuals(q.criteria, &members);
        let repo = |k: &str| Criteria::Cmp(Subject::Field(Field::Repo), Op::Eq, k.into());
        let Criteria::And(parts) = out else {
            panic!("and")
        };
        assert_eq!(parts[0], Criteria::Or(vec![repo("a"), repo("b")]));
        assert!(matches!(&parts[1], Criteria::Or(v) if v[0] == repo("l")));
        let empty = rewrite_virtuals(repo("v"), &|_| Some(vec![]));
        assert_eq!(
            empty,
            Criteria::Or(vec![]),
            "a memberless virtual matches nothing"
        );
    }
}
