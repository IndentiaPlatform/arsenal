//! Derived indexes on the committed registry projection. Row ids point into
//! the projection, so build bodies and artifact metadata are not duplicated.
use super::{CAT, Cell, Decode, Result, Snapshot, invalid};
use crate::StorePool;
use chrono::{DateTime, Utc};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use uuid::Uuid;

type Timeline = BTreeSet<(Reverse<DateTime<Utc>>, i64)>;
type BuildOrder = (Reverse<DateTime<Utc>>, String, Reverse<DateTime<Utc>>, i64);
type Properties = BTreeMap<String, Vec<String>>;

#[derive(Default, Debug, Clone)]
pub struct StorageTotals {
    pub computed_at: DateTime<Utc>,
    /// Live files, distinct parent folders and logical bytes.
    pub repositories: HashMap<Uuid, (i64, i64, i64)>,
    pub artifacts_count: i64,
    pub artifacts_bytes: i64,
    pub binaries_bytes: i64,
    pub binaries_count: i64,
}

#[derive(Default)]
pub(crate) struct Overview {
    pub(crate) totals: StorageTotals,
    folders: HashMap<(Uuid, String), u64>,
    checksums: HashMap<String, (u64, i64)>,
    files: HashMap<Uuid, Timeline>,
    tags: HashMap<Uuid, Timeline>,
    properties: HashMap<(Uuid, String), BTreeSet<i64>>,
    builds: HashMap<Option<String>, BTreeSet<BuildOrder>>,
}

fn field<T: Decode>(table: &str, row: &[Cell], key: &str) -> Result<T> {
    let pos = CAT.tables[table]
        .fields
        .iter()
        .position(|k| k == key)
        .ok_or_else(|| invalid(format!("missing {table}.{key}")))?;
    T::decode(
        row.get(pos)
            .ok_or_else(|| invalid("missing overview field"))?,
    )
}

const TABLES: [&str; 5] = [
    "artifacts",
    "oci_tags",
    "compat_properties",
    "compat_build_info",
    "compat_lt_project_builds",
];

impl Overview {
    pub(crate) fn rebuild(state: &Snapshot) -> Result<Self> {
        let mut index = Self::default();
        for table in TABLES {
            for (&id, row) in state.rows(table)? {
                index.change(table, id, row, true)?;
            }
        }
        index.totals.computed_at = Utc::now();
        Ok(index)
    }

    pub(crate) fn update(&mut self, before: &Snapshot, after: &Snapshot) -> Result<()> {
        let mut storage_changed = false;
        for (table, id) in &after.dirty {
            if !TABLES.contains(&table.as_str()) {
                continue;
            }
            storage_changed |= table == "artifacts";
            if let Some(row) = before.rows(table)?.get(id) {
                self.change(table, *id, row, false)?;
            }
            if let Some(row) = after.rows(table)?.get(id) {
                self.change(table, *id, row, true)?;
            }
        }
        if storage_changed {
            self.totals.computed_at = Utc::now();
        }
        Ok(())
    }

    fn change(&mut self, table: &str, id: i64, row: &[Cell], add: bool) -> Result<()> {
        match table {
            "artifacts" | "oci_tags" => {
                let repo = field(table, row, "repository_id")?;
                let timelines = if table == "artifacts" {
                    if field::<bool>(table, row, "is_deleted")? {
                        return Ok(());
                    }
                    self.count_artifact(repo, row, add)?;
                    &mut self.files
                } else {
                    &mut self.tags
                };
                let updated = field(table, row, "updated_at")?;
                maintain(timelines, repo, (Reverse(updated), id), add);
            }
            "compat_properties" => {
                let key: String = field(table, row, "key")?;
                if !key.ends_with(".name") && !key.ends_with(".version") && !key.ends_with(".id") {
                    return Ok(());
                }
                let repo = field(table, row, "repository_id")?;
                let path: String = field(table, row, "path")?;
                maintain(
                    &mut self.properties,
                    (repo, path.trim_matches('/').to_owned()),
                    id,
                    add,
                );
            }
            "compat_build_info" | "compat_lt_project_builds" => {
                let project = if table == "compat_build_info" {
                    None
                } else {
                    Some(field(table, row, "project")?)
                };
                let key = (
                    Reverse(field(table, row, "started")?),
                    field(table, row, "name")?,
                    Reverse(field(table, row, "created_at")?),
                    id,
                );
                maintain(&mut self.builds, project, key, add);
            }
            _ => {}
        }
        Ok(())
    }

    fn count_artifact(&mut self, repo: Uuid, row: &[Cell], add: bool) -> Result<()> {
        let size: i64 = field("artifacts", row, "size_bytes")?;
        let path: String = field("artifacts", row, "path")?;
        let checksum: String = field("artifacts", row, "checksum_sha256")?;
        let delta = if add { 1 } else { -1 };
        let totals = &mut self.totals;
        let usage = totals.repositories.entry(repo).or_default();
        usage.0 += delta;
        usage.2 += delta * size;
        totals.artifacts_count += delta;
        totals.artifacts_bytes += delta * size;
        if let Some((parent, _)) = path.rsplit_once('/') {
            let folder = (repo, parent.to_owned());
            if add {
                let refs = self.folders.entry(folder).or_default();
                if *refs == 0 {
                    usage.1 += 1;
                }
                *refs += 1;
            } else {
                let refs = self
                    .folders
                    .get_mut(&folder)
                    .ok_or_else(|| invalid("missing folder"))?;
                *refs -= 1;
                if *refs == 0 {
                    self.folders.remove(&folder);
                    usage.1 -= 1;
                }
            }
        }
        if usage.0 == 0 {
            totals.repositories.remove(&repo);
        }
        if add {
            let entry = self.checksums.entry(checksum).or_insert((0, size));
            if entry.0 == 0 {
                totals.binaries_bytes += size;
            }
            entry.0 += 1;
        } else {
            let (refs, bytes) = self
                .checksums
                .get_mut(&checksum)
                .ok_or_else(|| invalid("missing checksum"))?;
            *refs -= 1;
            if *refs == 0 {
                totals.binaries_bytes -= *bytes;
                self.checksums.remove(&checksum);
            }
        }
        totals.binaries_count = self.checksums.len() as i64;
        Ok(())
    }

    fn props(&self, state: &Snapshot, repo: Uuid, path: &str) -> Result<Properties> {
        let mut props = Properties::new();
        if self.properties.is_empty() {
            return Ok(props);
        }
        if let Some(ids) = self.properties.get(&(repo, path.to_owned())) {
            let rows = state.rows("compat_properties")?;
            for id in ids {
                let row = &rows[id];
                let key = field("compat_properties", row, "key")?;
                let value = field("compat_properties", row, "value")?;
                props.entry(key).or_default().push(value);
            }
            for values in props.values_mut() {
                values.sort();
            }
        }
        Ok(props)
    }
}

fn maintain<K: Eq + std::hash::Hash, V: Ord>(
    map: &mut HashMap<K, BTreeSet<V>>,
    key: K,
    value: V,
    add: bool,
) {
    if add {
        map.entry(key).or_default().insert(value);
    } else if let Some(set) = map.get_mut(&key) {
        set.remove(&value);
        if set.is_empty() {
            map.remove(&key);
        }
    }
}

pub enum Publication {
    File { path: String, props: Properties },
    Image { name: String, tag: String },
}

impl StorePool {
    pub async fn storage_totals(&self) -> Result<StorageTotals> {
        let mut view = self.snapshot().await?;
        Ok(view.overview()?.0.totals.clone())
    }

    /// Merge only the requested repository timelines, newest first. The
    /// visitor applies path permissions and grouping before setting a cutoff.
    /// Always exhaust equal timestamps to preserve deterministic tie breaking.
    pub async fn visit_publications(
        &self,
        files: &[Uuid],
        images: &[Uuid],
        mut visit: impl FnMut(Uuid, DateTime<Utc>, Publication) -> bool,
    ) -> Result<()> {
        let mut view = self.snapshot().await?;
        let (index, state) = view.overview()?;
        index.visit(state, files, false, &mut visit)?;
        index.visit(state, images, true, &mut visit)
    }
}

impl Overview {
    fn visit(
        &self,
        state: &Snapshot,
        repositories: &[Uuid],
        images: bool,
        visit: &mut impl FnMut(Uuid, DateTime<Utc>, Publication) -> bool,
    ) -> Result<()> {
        let (map, table) = if images {
            (&self.tags, "oci_tags")
        } else {
            (&self.files, "artifacts")
        };
        let rows = state.rows(table)?;
        let mut streams = Vec::new();
        let mut heap = BinaryHeap::new();
        for &repo in repositories {
            if let Some(timeline) = map.get(&repo) {
                let mut stream = timeline.iter();
                if let Some(&(Reverse(time), id)) = stream.next() {
                    heap.push((time, id, streams.len()));
                    streams.push((repo, stream));
                }
            }
        }
        let mut cutoff = None;
        while let Some((time, id, i)) = heap.pop() {
            if cutoff.is_some_and(|t| time < t) {
                break;
            }
            let (repo, stream) = &mut streams[i];
            let row = &rows[&id];
            let item = if images {
                Publication::Image {
                    name: field(table, row, "name")?,
                    tag: field(table, row, "tag")?,
                }
            } else {
                let path: String = field(table, row, "path")?;
                let path = path.trim_matches('/').to_owned();
                let props = self.props(state, *repo, &path)?;
                Publication::File { path, props }
            };
            if visit(*repo, time, item) {
                cutoff = Some(time);
            }
            if let Some(&(Reverse(time), id)) = stream.next() {
                heap.push((time, id, i));
            }
        }
        Ok(())
    }
}

impl StorePool {
    /// Project and default build histories have independent ordered indexes.
    /// No build body is needed for a recent-build summary.
    pub async fn recent_builds(
        &self,
        project: Option<&str>,
        limit: usize,
        visible: impl Fn(&str, &str, Option<Uuid>) -> bool,
    ) -> Result<Vec<(String, DateTime<Utc>)>> {
        let mut view = self.snapshot().await?;
        let (index, state) = view.overview()?;
        index.latest_builds(state, project, limit, visible)
    }
}

impl Overview {
    fn latest_builds(
        &self,
        state: &Snapshot,
        project: Option<&str>,
        limit: usize,
        visible: impl Fn(&str, &str, Option<Uuid>) -> bool,
    ) -> Result<Vec<(String, DateTime<Utc>)>> {
        let table = if project.is_some() {
            "compat_lt_project_builds"
        } else {
            "compat_build_info"
        };
        let rows = state.rows(table)?;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        if let Some(runs) = self.builds.get(&project.map(str::to_owned)) {
            for (Reverse(started), name, _, id) in runs {
                if out.len() == limit {
                    break;
                }
                if seen.contains(name) {
                    continue;
                }
                let row = &rows[id];
                let number: String = field(table, row, "number")?;
                if visible(name, &number, field(table, row, "created_by")?) {
                    seen.insert(name.clone());
                    out.push((name.clone(), *started));
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod scale;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Encode, Row, view::View};

    fn repository(view: &mut View, key: &str) -> Uuid {
        view.run(
            "INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility)
            VALUES ($1,$1,'local','generic','/data','private') RETURNING id",
            vec![key.encode()],
        )
        .unwrap()
        .rows[0]
            .get(0)
    }

    fn file(view: &mut View, repo: Uuid, path: &str, day: u32) {
        view.run(
            "INSERT INTO artifacts (repository_id,path,name,size_bytes,checksum_sha256,storage_key,content_type,updated_at)
             VALUES($1,$2,'test',100,$3,'key','application/octet-stream',$4)",
            vec![
                repo.encode(), path.encode(), "a".repeat(64).encode(),
                format!("2026-03-{day:02}T00:00:00Z").encode(),
            ],
        ).unwrap();
    }

    #[test]
    fn totals_follow_commits_deduplication_deletes_and_rollback() {
        let mut v = View::new().unwrap();
        v.db.begin();
        let a = repository(&mut v, "a");
        let b = repository(&mut v, "b");
        file(&mut v, a, "folder/one", 1);
        file(&mut v, a, "folder/two", 2);
        file(&mut v, b, "root", 3);
        v.finish_revision().unwrap();
        let totals = &v.overview().unwrap().0.totals;
        assert_eq!(totals.repositories[&a], (2, 1, 200));
        assert_eq!(totals.repositories[&b], (1, 0, 100));
        assert_eq!(
            (
                totals.binaries_count,
                totals.binaries_bytes,
                totals.artifacts_bytes
            ),
            (1, 100, 300)
        );

        v.db.begin();
        v.run(
            "UPDATE artifacts SET is_deleted=true WHERE repository_id=$1",
            vec![a.encode()],
        )
        .unwrap();
        v.abort();
        assert_eq!(v.overview().unwrap().0.totals.artifacts_count, 3);

        v.db.begin();
        v.run(
            "UPDATE artifacts SET is_deleted=true WHERE repository_id=$1",
            vec![a.encode()],
        )
        .unwrap();
        v.finish_revision().unwrap();
        let totals = &v.overview().unwrap().0.totals;
        assert!(!totals.repositories.contains_key(&a));
        assert_eq!((totals.artifacts_count, totals.binaries_bytes), (1, 100));
        v.db.begin();
        v.run(
            "DELETE FROM artifacts WHERE repository_id=$1",
            vec![b.encode()],
        )
        .unwrap();
        v.finish_revision().unwrap();
        let totals = &v.overview().unwrap().0.totals;
        assert_eq!(
            (
                totals.artifacts_count,
                totals.binaries_count,
                totals.binaries_bytes
            ),
            (0, 0, 0)
        );
    }

    #[test]
    fn merges_allowed_timelines_resolves_properties_and_stops_after_ties() {
        let mut v = View::new().unwrap();
        v.db.begin();
        let a = repository(&mut v, "a");
        let b = repository(&mut v, "b");
        let hidden = repository(&mut v, "hidden");
        file(&mut v, hidden, "hidden", 6);
        file(&mut v, a, "skip", 5);
        file(&mut v, b, "second", 4);
        file(&mut v, a, "third", 4);
        file(&mut v, b, "old", 1);
        v.run(
            "INSERT INTO compat_properties(repository_id,path,key,value)
             VALUES($1,'/second','npm.name','demo')",
            vec![b.encode()],
        )
        .unwrap();
        v.finish_revision().unwrap();
        let (index, state) = v.overview().unwrap();
        let mut paths = Vec::new();
        index
            .visit(state, &[a, b], false, &mut |_, _, item| {
                let Publication::File { path, props } = item else {
                    panic!()
                };
                if path == "second" {
                    assert_eq!(props["npm.name"], ["demo"]);
                }
                let accepted = path != "skip";
                paths.push(path);
                accepted
            })
            .unwrap();
        assert_eq!(paths[0], "skip");
        paths.sort();
        assert_eq!(paths, ["second", "skip", "third"]);
    }

    #[test]
    fn moving_and_removing_a_tag_updates_the_ordered_index() {
        let mut v = View::new().unwrap();
        v.db.begin();
        let repo = repository(&mut v, "docker");
        for (tag, day) in [("latest", 1), ("v2", 2)] {
            v.run(
                "INSERT INTO oci_tags(repository_id,name,tag,manifest_digest,updated_at)
                   VALUES($1,'demo',$2,'sha256:example',$3)",
                vec![
                    repo.encode(),
                    tag.encode(),
                    format!("2026-03-0{day}T00:00:00Z").encode(),
                ],
            )
            .unwrap();
        }
        v.finish_revision().unwrap();
        let names = |v: &mut View| {
            let (index, state) = v.overview().unwrap();
            let mut tags = vec![];
            index
                .visit(state, &[repo], true, &mut |_, _, item| {
                    if let Publication::Image { tag, .. } = item {
                        tags.push(tag);
                    }
                    false
                })
                .unwrap();
            tags
        };
        assert_eq!(names(&mut v), ["v2", "latest"]);
        v.db.begin();
        v.run(
            "UPDATE oci_tags SET updated_at='2026-03-03T00:00:00Z' WHERE tag='latest'",
            vec![],
        )
        .unwrap();
        v.finish_revision().unwrap();
        assert_eq!(names(&mut v), ["latest", "v2"]);
        v.db.begin();
        v.run("DELETE FROM oci_tags WHERE tag='latest'", vec![])
            .unwrap();
        v.finish_revision().unwrap();
        assert_eq!(names(&mut v), ["v2"]);
    }

    #[test]
    fn builds_filter_before_limiting_and_keep_projects_separate() {
        let mut v = View::new().unwrap();
        v.db.begin();
        for (name, number) in [
            ("private", 5),
            ("demo", 4),
            ("demo", 3),
            ("older", 2),
            ("last", 1),
        ] {
            v.run(
                "INSERT INTO compat_build_info(name,number,started,body) VALUES($1,$2,$3,'{}')",
                vec![
                    name.encode(),
                    number.to_string().encode(),
                    format!("2026-03-0{number}T00:00:00Z").encode(),
                ],
            )
            .unwrap();
        }
        v.run(
            "INSERT INTO compat_lt_project_builds(project,name,number,started,body,path)
                  VALUES('alpha','scoped','1','2026-03-04T00:00:00Z','{}','scoped/1')",
            vec![],
        )
        .unwrap();
        v.finish_revision().unwrap();
        let (index, state) = v.overview().unwrap();
        let rows = index
            .latest_builds(state, None, 2, |name, number, _| {
                name != "private" && number != "4"
            })
            .unwrap();
        assert_eq!(rows[0].0, "demo");
        assert_eq!(
            rows[0].1,
            "2026-03-03T00:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(rows[1].0, "older");
        assert_eq!(rows.len(), 2);
        let scoped = index
            .latest_builds(state, Some("alpha"), 5, |_, _, _| true)
            .unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].0, "scoped");
    }
}
