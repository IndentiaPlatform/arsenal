//! `GET api/v1/storage/tree`: files and bytes per repository and per folder,
//! for the repository overview and the artifact browser's tree. Every
//! signed-in caller gets the repositories it may read (an unscoped admin all
//! of them); `repo` + `path` answer one folder, for a tree that loads its
//! levels as they are opened.
//!
//! The figures come from the live `artifacts` rows, aggregated in the backend
//! and kept in memory. A request is answered at once from the last rollup; a
//! rollup older than [`FRESH`] starts one rebuild in the background and the
//! caller still gets the previous one (stale while revalidate), with its age.
//! `?refresh=true` waits for a rebuild instead.
//!
//! The rows are read in keyset pages of [`PAGE`], so no statement holds the
//! registry store for long. The materialized `repository_path_storage_stats`
//! rebuild is one statement over every row, which on the IndentiaDB store
//! runs for many minutes with every other request queued behind it.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};

use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::models::repository::RepositoryVisibility;

use super::super::auth::{is_unscoped_admin, readable_repo_ids, CompatUser};
use super::super::error::ArtifactoryError;
use super::super::storage::db_err;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Rows read per statement.
const PAGE: i64 = 5_000;
/// Age after which a request starts a background rebuild.
const FRESH: Duration = Duration::from_secs(300);
/// Folder levels kept below a repository.
pub const MAX_DEPTH: usize = 8;
/// Defaults and ceilings of the `depth` and `limit` parameters.
const DEFAULT_DEPTH: usize = 2;
const DEFAULT_LIMIT: usize = 25;
const MAX_LIMIT: usize = 500;

pub fn routes() -> Router<SharedState> {
    Router::new().route("/artifactory/api/v1/storage/tree", get(tree))
}

// ------------------------------------------------------------------ model --

/// One folder (or repository root) with everything below it.
#[derive(Debug, Default)]
struct Folder {
    files: i64,
    bytes: i64,
    /// Bytes of the distinct stored objects below this folder: a file stored
    /// under several paths counts once.
    stored: i64,
    /// Latest change below this folder, epoch milliseconds (0: none).
    modified: i64,
    keys: std::collections::HashSet<u64>,
    children: HashMap<String, Folder>,
}

impl Folder {
    fn add(&mut self, segments: &[&str], size: i64, key: u64, modified: i64) {
        self.files += 1;
        self.bytes += size;
        self.modified = self.modified.max(modified);
        if self.keys.insert(key) {
            self.stored += size;
        }
        // The last segment is the file itself, which is not a folder.
        if let [first, rest @ ..] = segments {
            if !rest.is_empty() {
                self.children
                    .entry((*first).to_string())
                    .or_default()
                    .add(rest, size, key, modified);
            }
        }
    }

    /// The finished node: children largest first, the key sets dropped.
    fn finish(self, name: String) -> Node {
        let mut children: Vec<Node> = self
            .children
            .into_iter()
            .map(|(name, f)| f.finish(name))
            .collect();
        children.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        Node {
            name,
            files: self.files,
            bytes: self.bytes,
            stored: self.stored,
            modified: DateTime::from_timestamp_millis(self.modified).filter(|_| self.modified > 0),
            children,
            more: 0,
        }
    }
}

/// A folder of the response.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Node {
    pub name: String,
    pub files: i64,
    pub bytes: i64,
    pub stored: i64,
    /// Latest change of a file below it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
    /// Children left out by `limit`.
    #[serde(skip_serializing_if = "is_zero")]
    pub more: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Node {
    /// This node with `depth` folder levels below it, at most `limit`
    /// children per folder.
    pub fn trimmed(&self, depth: usize, limit: usize) -> Node {
        self.window(depth, limit, 0)
    }

    /// [`Self::trimmed`], its own children starting at `offset` (the levels
    /// below always start at the first). `more` counts the children after
    /// the window.
    pub fn window(&self, depth: usize, limit: usize, offset: usize) -> Node {
        let (children, more) = match depth.checked_sub(1) {
            None => (vec![], 0),
            Some(below) => {
                let start = offset.min(self.children.len());
                let end = start.saturating_add(limit).min(self.children.len());
                let kept = self.children[start..end]
                    .iter()
                    .map(|c| c.trimmed(below, limit))
                    .collect();
                (kept, self.children.len() - end)
            }
        };
        Node {
            name: self.name.clone(),
            files: self.files,
            bytes: self.bytes,
            stored: self.stored,
            modified: self.modified,
            children,
            more,
        }
    }

    /// The folder at `path` (`/`-separated, relative to this node).
    pub fn at(&self, path: &str) -> Option<&Node> {
        path.split('/')
            .filter(|s| !s.is_empty())
            .try_fold(self, |n, seg| n.children.iter().find(|c| c.name == seg))
    }
}

/// The folders of a stored path. An OCI manifest row
/// (`v2/<image>/manifests/<reference>`) is shown as `<image>/<reference>`,
/// so the tree groups images by namespace and counts tags.
pub fn segments(path: &str) -> Vec<&str> {
    let path = path.trim_matches('/');
    let path = match path
        .strip_prefix("v2/")
        .and_then(|rest| rest.rsplit_once("/manifests/"))
    {
        Some((image, reference)) if !image.is_empty() && !reference.contains('/') => {
            // A tag is a folder holding its manifest, as the Artifactory
            // layout of the registry lists it (`<image>/<tag>/manifest.json`),
            // so the browser finds files and bytes per tag. A manifest known
            // only by digest (a platform image of a list) stays a file of the
            // image: the layout has no folder for it.
            let folders = image.split('/').chain([reference]);
            return if reference.contains(':') {
                folders.collect()
            } else {
                folders
                    .chain([crate::compat::oci_storage::MANIFEST_FILE])
                    .collect()
            };
        }
        _ => path,
    };
    path.split('/').filter(|s| !s.is_empty()).collect()
}

fn key_hash(key: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

/// Rows folded into per-repository trees.
#[derive(Default)]
pub struct Rollup {
    repos: HashMap<Uuid, Folder>,
}

impl Rollup {
    pub fn add(
        &mut self,
        repo: Uuid,
        path: &str,
        size: i64,
        storage_key: &str,
        modified: DateTime<Utc>,
    ) {
        let segments = segments(path);
        let segments = &segments[..segments.len().min(MAX_DEPTH + 1)];
        self.repos.entry(repo).or_default().add(
            segments,
            size,
            key_hash(storage_key),
            modified.timestamp_millis(),
        );
    }

    /// One finished tree per repository in `keys`, largest first. A
    /// repository without files is listed with zeros; rows of a repository
    /// that is not in `keys` are dropped.
    pub fn finish(mut self, keys: &HashMap<Uuid, String>) -> Vec<Node> {
        let mut out: Vec<Node> = keys
            .iter()
            .map(|(id, key)| {
                self.repos
                    .remove(id)
                    .unwrap_or_default()
                    .finish(key.clone())
            })
            .collect();
        out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        out
    }
}

/// One finished rollup.
pub struct Built {
    repos: Vec<Node>,
    at: DateTime<Utc>,
    started: Instant,
    elapsed: Duration,
    rows: usize,
}

// ---------------------------------------------------------------- loading --

async fn load(state: &SharedState) -> ApiResult<Built> {
    let started = Instant::now();
    let at = Utc::now();
    let keys: HashMap<Uuid, String> =
        arsenal_store::query_as::<_, (Uuid, String)>("SELECT id, key FROM repositories")
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?
            .into_iter()
            .collect();
    let mut rollup = Rollup::default();
    let mut after = Uuid::nil();
    let mut rows = 0;
    loop {
        let page: Vec<(Uuid, Uuid, String, i64, String, DateTime<Utc>)> = arsenal_store::query_as(
            "SELECT id, repository_id, path, size_bytes, storage_key, updated_at FROM artifacts \
             WHERE is_deleted = false AND id > $1 ORDER BY id LIMIT $2",
        )
        .bind(after)
        .bind(PAGE)
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
        rows += page.len();
        let Some(last) = page.last().map(|r| r.0) else {
            break;
        };
        for (_, repo, path, size, key, modified) in &page {
            rollup.add(*repo, path, *size, key, *modified);
        }
        if (page.len() as i64) < PAGE {
            break;
        }
        after = last;
    }
    Ok(Built {
        repos: rollup.finish(&keys),
        at,
        started,
        elapsed: started.elapsed(),
        rows,
    })
}

static BUILT: LazyLock<RwLock<Option<Arc<Built>>>> = LazyLock::new(|| RwLock::new(None));
/// Held while a rollup is built, so concurrent callers share one build.
static BUILDING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

fn cached() -> Option<Arc<Built>> {
    BUILT.read().ok()?.clone()
}

/// Build a rollup unless one started after `asked` already exists.
async fn rebuild(state: &SharedState, asked: Instant) -> ApiResult<Arc<Built>> {
    let _building = BUILDING.lock().await;
    if let Some(b) = cached().filter(|b| b.started >= asked) {
        return Ok(b);
    }
    let built = Arc::new(load(state).await?);
    tracing::info!(
        rows = built.rows,
        elapsed_ms = built.elapsed.as_millis() as u64,
        "storage tree rollup rebuilt"
    );
    if let Ok(mut slot) = BUILT.write() {
        *slot = Some(built.clone());
    }
    Ok(built)
}

/// The rollup to answer with, and whether a rebuild is running.
async fn current(state: &SharedState, refresh: bool) -> ApiResult<(Arc<Built>, bool)> {
    let now = Instant::now();
    match cached() {
        Some(b) if !refresh && b.started.elapsed() < FRESH => Ok((b, false)),
        Some(b) if !refresh => {
            let state = state.clone();
            tokio::spawn(async move {
                if let Err(e) = rebuild(&state, now).await {
                    tracing::warn!("storage tree rollup failed: {e:?}");
                }
            });
            Ok((b, true))
        }
        _ => Ok((rebuild(state, now).await?, false)),
    }
}

// --------------------------------------------------------------- handler --

#[derive(Debug, Default, Deserialize)]
pub struct TreeQuery {
    pub depth: Option<usize>,
    pub limit: Option<usize>,
    /// Only this repository.
    pub repo: Option<String>,
    /// With `repo`: answer this folder of it (`node`) instead of the
    /// repository list.
    pub path: Option<String>,
    /// The first child of the answered folder (paging its children).
    pub offset: Option<usize>,
    #[serde(default)]
    pub refresh: bool,
}

/// The response body for `built`, trimmed as `q` asks. `readable` keeps the
/// repositories the caller may read (`None`: every one).
pub fn body(repos: &[Node], q: &TreeQuery, readable: Option<&HashSet<String>>) -> Vec<Node> {
    let depth = q.depth.unwrap_or(DEFAULT_DEPTH).min(MAX_DEPTH);
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    repos
        .iter()
        .filter(|r| q.repo.as_deref().is_none_or(|k| k == r.name))
        .filter(|r| readable.is_none_or(|keys| keys.contains(&r.name)))
        .map(|r| r.trimmed(depth, limit))
        .collect()
}

/// The folder `q.path` of repository `q.repo`, its children windowed by
/// `offset` and `limit`; `None` when the caller may not read the
/// repository or the folder holds no file.
pub fn folder(repos: &[Node], q: &TreeQuery, readable: Option<&HashSet<String>>) -> Option<Node> {
    let key = q.repo.as_deref()?;
    let depth = q.depth.unwrap_or(1).min(MAX_DEPTH);
    let limit = q.limit.unwrap_or(MAX_LIMIT).clamp(1, MAX_LIMIT);
    repos
        .iter()
        .find(|r| r.name == key && readable.is_none_or(|keys| keys.contains(key)))?
        .at(q.path.as_deref().unwrap_or_default())
        .map(|n| n.window(depth, limit, q.offset.unwrap_or(0)))
}

/// The keys of the repositories `user` may read (the storage API's own
/// visibility rule, R15); `None` for an unscoped admin, who reads all.
async fn readable_keys(
    state: &SharedState,
    user: &AuthExtension,
) -> ApiResult<Option<HashSet<String>>> {
    if is_unscoped_admin(user) {
        return Ok(None);
    }
    let rows: Vec<(Uuid, String, RepositoryVisibility)> = arsenal_store::query_as(
        "SELECT id, key, visibility FROM repositories WHERE key NOT LIKE '~deleting~%'",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let candidates: Vec<(Uuid, RepositoryVisibility)> =
        rows.iter().map(|(id, _, v)| (*id, *v)).collect();
    let keep: HashSet<Uuid> = readable_repo_ids(state, Some(user), &candidates)
        .await
        .map_err(ArtifactoryError::from)?
        .into_iter()
        .collect();
    Ok(Some(
        rows.into_iter()
            .filter(|(id, _, _)| keep.contains(id))
            .map(|(_, key, _)| key)
            .collect(),
    ))
}

async fn tree(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Query(q): Query<TreeQuery>,
) -> ApiResult<Json<Value>> {
    let readable = readable_keys(&state, &user).await?;
    // Only an admin may make every caller wait for a rebuild.
    let refresh = q.refresh && readable.is_none();
    let (built, refreshing) = current(&state, refresh).await?;
    let mut out = json!({
        "computedAt": built.at,
        "ageSeconds": built.started.elapsed().as_secs(),
        "refreshing": refreshing,
        "elapsedMs": built.elapsed.as_millis() as u64,
    });
    if q.path.is_some() && q.repo.is_some() {
        out["node"] = json!(folder(&built.repos, &q, readable.as_ref()));
    } else {
        out["repositories"] = json!(body(&built.repos, &q, readable.as_ref()));
    }
    if readable.is_none() {
        out["rows"] = json!(built.rows);
    }
    Ok(Json(out))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oci_manifests_show_as_image_and_tag() {
        assert_eq!(
            segments("v2/lvmit/app/manifests/1.0"),
            ["lvmit", "app", "1.0", "manifest.json"]
        );
        assert_eq!(
            segments("/v2/app/manifests/sha256:abc"),
            ["app", "sha256:abc"]
        );
        // Anything else keeps its own path.
        assert_eq!(
            segments("org/lib/1.0/lib.jar"),
            ["org", "lib", "1.0", "lib.jar"]
        );
        assert_eq!(segments("v2/app/blobs/x"), ["v2", "app", "blobs", "x"]);
        assert_eq!(segments("v2//manifests/x"), ["v2", "manifests", "x"]);
        assert_eq!(segments("a//b/"), ["a", "b"]);
    }

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(s, 0).unwrap()
    }

    fn sample() -> Vec<Node> {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut r = Rollup::default();
        r.add(a, "org/lib/1.0/lib.jar", 100, "k1", at(1));
        r.add(a, "org/lib/1.1/lib.jar", 100, "k1", at(1)); // the same stored object
        r.add(a, "org/app/1.0/app.jar", 50, "k2", at(2));
        r.add(a, "top.txt", 7, "k3", at(3));
        r.add(b, "v2/lvmit/x/manifests/1", 1000, "m1", at(4));
        r.add(b, "v2/lvmit/x/manifests/2", 1000, "m2", at(5));
        r.add(Uuid::from_u128(3), "orphan", 1, "k9", at(9)); // no such repository
        let keys = HashMap::from([
            (a, "libs".to_string()),
            (b, "docker".to_string()),
            (Uuid::from_u128(4), "empty".to_string()),
        ]);
        r.finish(&keys)
    }

    #[test]
    fn a_rollup_counts_files_bytes_and_stored_objects_per_folder() {
        let repos = sample();
        // Largest first; a repository without files is listed with zeros and
        // the orphan row is not.
        assert_eq!(
            repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["docker", "libs", "empty"]
        );
        let empty = &repos[2];
        assert_eq!((empty.files, empty.bytes, empty.stored), (0, 0, 0));
        assert!(empty.children.is_empty());
        let libs = &repos[1];
        assert_eq!((libs.files, libs.bytes, libs.stored), (4, 257, 157));
        let org = &libs.children[0];
        assert_eq!(
            (org.name.as_str(), org.files, org.bytes, org.stored),
            ("org", 3, 250, 150)
        );
        // Largest first; the file at the root is not a folder.
        assert_eq!(
            org.children
                .iter()
                .map(|c| (c.name.as_str(), c.bytes))
                .collect::<Vec<_>>(),
            [("lib", 200), ("app", 50)]
        );
        assert_eq!(libs.children.len(), 1);
        let docker = &repos[0];
        let image = &docker.children[0].children[0];
        assert_eq!(
            (image.name.as_str(), image.files, image.stored),
            ("x", 2, 2000)
        );
        // Every tag is a folder with its manifest, the way the layout lists it.
        assert_eq!(
            image
                .children
                .iter()
                .map(|t| (t.name.as_str(), t.files, t.bytes))
                .collect::<Vec<_>>(),
            [("1", 1, 1000), ("2", 1, 1000)]
        );
    }

    #[test]
    fn the_response_is_cut_to_depth_and_limit() {
        let repos = sample();
        let q = |depth, limit, repo: Option<&str>| TreeQuery {
            depth: Some(depth),
            limit: Some(limit),
            repo: repo.map(String::from),
            path: None,
            offset: None,
            refresh: false,
        };
        let flat = body(&repos, &q(0, 5, None), None);
        assert!(flat.iter().all(|r| r.children.is_empty() && r.more == 0));
        let one = body(&repos, &q(2, 1, Some("libs")), None);
        assert_eq!(one.len(), 1);
        let org = &one[0].children[0];
        assert_eq!(org.children.len(), 1);
        assert_eq!(org.more, 1);
        assert!(org.children[0].children.is_empty(), "depth 2 stops here");
        assert_eq!(org.children[0].more, 0);
        // Out-of-range parameters are clamped, not refused.
        let deep = body(&repos, &q(99, 0, Some("libs")), None);
        assert_eq!(deep[0].children[0].children.len(), 1);
        let json = serde_json::to_value(&one[0]).unwrap();
        assert!(json.get("more").is_none(), "zero is left out");
        assert_eq!(json["children"][0]["more"], 1);
    }

    #[test]
    fn a_folder_carries_the_latest_change_below_it() {
        let repos = sample();
        let libs = repos.iter().find(|r| r.name == "libs").unwrap();
        assert_eq!(libs.modified, Some(at(3)));
        assert_eq!(libs.at("org").unwrap().modified, Some(at(2)));
        assert_eq!(libs.at("org/lib").unwrap().modified, Some(at(1)));
        let empty = repos.iter().find(|r| r.name == "empty").unwrap();
        assert_eq!(empty.modified, None);
        let json = serde_json::to_value(empty).unwrap();
        assert!(json.get("modified").is_none());
    }

    #[test]
    fn readers_see_only_the_repositories_they_may_read() {
        let repos = sample();
        let q = TreeQuery::default();
        let readable: HashSet<String> = ["libs".to_string()].into();
        let shown = body(&repos, &q, Some(&readable));
        assert_eq!(
            shown.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["libs"]
        );
        let folder_q = TreeQuery {
            repo: Some("docker".into()),
            path: Some("lvmit".into()),
            ..Default::default()
        };
        assert!(folder(&repos, &folder_q, Some(&readable)).is_none());
        assert!(folder(&repos, &folder_q, None).is_some());
    }

    #[test]
    fn one_folder_is_answered_with_a_window_of_its_children() {
        let repos = sample();
        let q = |path: &str, limit, offset| TreeQuery {
            repo: Some("libs".into()),
            path: Some(path.into()),
            limit: Some(limit),
            offset: Some(offset),
            ..Default::default()
        };
        let org = folder(&repos, &q("org", 1, 0), None).unwrap();
        assert_eq!((org.name.as_str(), org.files), ("org", 3));
        assert_eq!(org.children.len(), 1);
        assert_eq!((org.children[0].name.as_str(), org.more), ("lib", 1));
        assert!(org.children[0].children.is_empty(), "one level by default");
        let next = folder(&repos, &q("/org/", 1, 1), None).unwrap();
        assert_eq!((next.children[0].name.as_str(), next.more), ("app", 0));
        let past = folder(&repos, &q("org", 5, 9), None).unwrap();
        assert!(past.children.is_empty());
        // The root is the repository itself; a missing folder is none.
        assert_eq!(folder(&repos, &q("", 5, 0), None).unwrap().name, "libs");
        assert!(folder(&repos, &q("org/nope", 5, 0), None).is_none());
        let no_repo = TreeQuery {
            path: Some("org".into()),
            ..Default::default()
        };
        assert!(folder(&repos, &no_repo, None).is_none());
    }
}
