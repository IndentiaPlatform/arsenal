//! Derived indexes on the committed registry projection. Row ids point into
//! the projection, so build bodies and artifact metadata are not duplicated.
use super::{CAT, Cell, Decode, Result, Snapshot, invalid};
use crate::StorePool;
use chrono::{DateTime, Utc};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use uuid::Uuid;

mod downloads;
pub(super) use downloads::Downloads;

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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Section {
    Storage,
    Publications,
    Builds,
}

impl Section {
    fn tables(self) -> &'static [&'static str] {
        match self {
            Self::Storage => &["artifacts"],
            Self::Publications => &["artifacts", "oci_tags", "compat_properties"],
            Self::Builds => &["compat_build_info", "compat_lt_project_builds"],
        }
    }
}

impl Overview {
    pub(crate) fn rebuild(state: &Snapshot, kind: Section) -> Result<Self> {
        let mut index = Self::default();
        for &table in kind.tables() {
            for (&id, row) in state.rows(table)?.iter() {
                index.change(kind, table, id, row, true)?;
            }
        }
        index.totals.computed_at = Utc::now();
        Ok(index)
    }

    pub(crate) fn update(
        &mut self,
        kind: Section,
        before: &Snapshot,
        after: &Snapshot,
    ) -> Result<()> {
        for (table, id) in &after.dirty {
            if kind.tables().contains(&table.as_str()) {
                self.replace(kind, table, *id, before, after)?;
            }
        }
        Ok(())
    }

    fn replace(
        &mut self,
        kind: Section,
        table: &str,
        id: i64,
        before: &Snapshot,
        after: &Snapshot,
    ) -> Result<()> {
        if let Some(row) = before.rows(table)?.get(&id) {
            self.change(kind, table, id, row, false)?;
        }
        if let Some(row) = after.rows(table)?.get(&id) {
            self.change(kind, table, id, row, true)?;
        }
        if kind == Section::Storage {
            self.totals.computed_at = Utc::now();
        }
        Ok(())
    }

    // Only changed pages can contain edits made while a cold build ran.
    fn catch_up(&mut self, kind: Section, before: &Snapshot, after: &Snapshot) -> Result<()> {
        for &table in kind.tables() {
            let old = &before.tables[table];
            let new = &after.tables[table];
            if std::sync::Arc::ptr_eq(old, new) {
                continue;
            }
            for (key, page) in &old.pages {
                if new
                    .pages
                    .get(key)
                    .is_some_and(|p| std::sync::Arc::ptr_eq(p, page))
                {
                    continue;
                }
                for (&id, row) in &page.data {
                    if !new.get(&id).is_some_and(|r| std::sync::Arc::ptr_eq(row, r)) {
                        self.replace(kind, table, id, before, after)?;
                    }
                }
            }
            for (key, page) in &new.pages {
                if old
                    .pages
                    .get(key)
                    .is_some_and(|p| std::sync::Arc::ptr_eq(p, page))
                {
                    continue;
                }
                for &id in page.data.keys() {
                    if old.get(&id).is_none() {
                        self.replace(kind, table, id, before, after)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn change(
        &mut self,
        kind: Section,
        table: &str,
        id: i64,
        row: &[Cell],
        add: bool,
    ) -> Result<()> {
        match table {
            "artifacts" | "oci_tags" => {
                let repo = field(table, row, "repository_id")?;
                let timelines = if table == "artifacts" {
                    if field::<bool>(table, row, "is_deleted")? {
                        return Ok(());
                    }
                    if kind == Section::Storage {
                        return self.count_artifact(repo, row, add);
                    }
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

/// Read a consistent catalog without a global row cap or holding the
/// projection while parsing package coordinates. Keep only the three tables.
pub struct PackageCatalog {
    files: std::sync::Arc<super::Rows>,
    props: std::sync::Arc<super::Rows>,
    tags: std::sync::Arc<super::Rows>,
}

pub enum PackageRecord {
    File {
        path: String,
        size: i64,
        modified: DateTime<Utc>,
        properties: Properties,
    },
    Tag {
        name: String,
        tag: String,
        digest: String,
        content_type: String,
        updated: DateTime<Utc>,
    },
}

impl super::Rows {
    fn visit_repos(
        &self,
        table: &str,
        wanted: &HashSet<Uuid>,
        mut visit: impl FnMut(Uuid, &[Cell]) -> Result<()>,
    ) -> Result<()> {
        if wanted.is_empty() {
            return Ok(());
        }
        for page in self.pages.values() {
            let repos = page
                .repos
                .get_or_init(|| {
                    let mut repos = HashMap::<Uuid, Vec<i64>>::new();
                    for (&id, row) in &page.data {
                        repos
                            .entry(field(table, row, "repository_id")?)
                            .or_default()
                            .push(id);
                    }
                    Ok(repos)
                })
                .as_ref()
                .map_err(invalid)?;
            for (&repo, ids) in repos {
                if wanted.contains(&repo) {
                    for id in ids {
                        visit(repo, &page.data[id])?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl PackageCatalog {
    pub fn visit(
        &self,
        files: &HashSet<Uuid>,
        images: &HashSet<Uuid>,
        keys: &HashSet<String>,
        mut accept: impl FnMut(Uuid, PackageRecord),
    ) -> Result<()> {
        let mut props = HashMap::<(Uuid, String), Properties>::new();
        self.props
            .visit_repos("compat_properties", files, |repo, row| {
                let key: String = field("compat_properties", row, "key")?;
                if keys.contains(&key) {
                    let path: String = field("compat_properties", row, "path")?;
                    props
                        .entry((repo, path.trim_matches('/').to_owned()))
                        .or_default()
                        .entry(key)
                        .or_default()
                        .push(field("compat_properties", row, "value")?);
                }
                Ok(())
            })?;
        self.files.visit_repos("artifacts", files, |repo, row| {
            if field::<bool>("artifacts", row, "is_deleted")? {
                return Ok(());
            }
            let path: String = field("artifacts", row, "path")?;
            let mut properties = if props.is_empty() {
                Properties::new()
            } else {
                props
                    .remove(&(repo, path.trim_matches('/').to_owned()))
                    .unwrap_or_default()
            };
            properties.values_mut().for_each(|v| v.sort());
            accept(
                repo,
                PackageRecord::File {
                    path,
                    size: field("artifacts", row, "size_bytes")?,
                    modified: field("artifacts", row, "updated_at")?,
                    properties,
                },
            );
            Ok(())
        })?;
        self.tags.visit_repos("oci_tags", images, |repo, row| {
            accept(
                repo,
                PackageRecord::Tag {
                    name: field("oci_tags", row, "name")?,
                    tag: field("oci_tags", row, "tag")?,
                    digest: field("oci_tags", row, "manifest_digest")?,
                    content_type: field("oci_tags", row, "manifest_content_type")?,
                    updated: field("oci_tags", row, "updated_at")?,
                },
            );
            Ok(())
        })
    }
}

impl StorePool {
    pub async fn package_catalog(&self) -> Result<PackageCatalog> {
        let view = self.snapshot().await?;
        let tables = &view.db.state.tables;
        Ok(PackageCatalog {
            files: tables["artifacts"].clone(),
            props: tables["compat_properties"].clone(),
            tags: tables["oci_tags"].clone(),
        })
    }

    async fn indexed(&self, kind: Section) -> Result<crate::pool::Projection> {
        let view = self.snapshot().await?;
        if view.indexes.contains_key(&kind) {
            return Ok(view);
        }
        let building = view.building.clone();
        drop(view);
        let _guard = building.lock().await;
        let view = self.snapshot().await?;
        if view.indexes.contains_key(&kind) {
            return Ok(view);
        }
        let state = view.db.state.clone();
        drop(view);
        let (initial, mut index) = tokio::task::spawn_blocking(move || {
            let index = Overview::rebuild(&state, kind)?;
            Ok::<_, crate::Error>((state, index))
        })
        .await
        .map_err(|_| crate::Error::WorkerCrashed)??;
        let mut view = self.snapshot().await?;
        index.catch_up(kind, &initial, &view.db.state)?;
        view.indexes.insert(kind, index);
        Ok(view)
    }

    pub async fn storage_totals(&self) -> Result<StorageTotals> {
        let view = self.indexed(Section::Storage).await?;
        Ok(view.indexes[&Section::Storage].totals.clone())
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
        let view = self.indexed(Section::Publications).await?;
        let (index, state) = (&view.indexes[&Section::Publications], &view.db.state);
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
        let view = self.indexed(Section::Builds).await?;
        let (index, state) = (&view.indexes[&Section::Builds], &view.db.state);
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
    fn a_cold_index_catches_up_to_commits_before_installation() {
        let mut v = View::new().unwrap();
        v.db.begin();
        let repo = repository(&mut v, "a");
        file(&mut v, repo, "old/a", 1);
        file(&mut v, repo, "old/b", 2);
        v.finish_revision().unwrap();
        assert!(v.indexes.is_empty());
        let cold = v.db.state.clone();
        let mut index = Overview::rebuild(&cold, Section::Storage).unwrap();
        v.db.begin();
        v.run(
            "UPDATE artifacts SET path = 'new/a' WHERE path = 'old/a'",
            vec![],
        )
        .unwrap();
        v.run("DELETE FROM artifacts WHERE path = 'old/b'", vec![])
            .unwrap();
        file(&mut v, repo, "new/c", 3);
        v.finish_revision().unwrap();
        assert!(v.indexes.is_empty());
        index
            .catch_up(Section::Storage, &cold, &v.db.state)
            .unwrap();
        let fresh = &v.overview(Section::Storage).unwrap().0;
        assert_eq!(index.totals.repositories[&repo], (2, 1, 200));
        assert_eq!(index.folders, fresh.folders);
        assert_eq!(index.checksums, fresh.checksums);
        assert_eq!(v.indexes.len(), 1);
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
        let totals = &v.overview(Section::Storage).unwrap().0.totals;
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
        assert_eq!(
            v.overview(Section::Storage)
                .unwrap()
                .0
                .totals
                .artifacts_count,
            3
        );

        v.db.begin();
        v.run(
            "UPDATE artifacts SET is_deleted=true WHERE repository_id=$1",
            vec![a.encode()],
        )
        .unwrap();
        v.finish_revision().unwrap();
        let totals = &v.overview(Section::Storage).unwrap().0.totals;
        assert!(!totals.repositories.contains_key(&a));
        assert_eq!((totals.artifacts_count, totals.binaries_bytes), (1, 100));
        v.db.begin();
        v.run(
            "DELETE FROM artifacts WHERE repository_id=$1",
            vec![b.encode()],
        )
        .unwrap();
        v.finish_revision().unwrap();
        let totals = &v.overview(Section::Storage).unwrap().0.totals;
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
        let (index, state) = v.overview(Section::Publications).unwrap();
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
            let (index, state) = v.overview(Section::Publications).unwrap();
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
        let (index, state) = v.overview(Section::Builds).unwrap();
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
