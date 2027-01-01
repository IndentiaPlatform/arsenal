//! Remote-cache items (REQ-XRAY-DATA-095): Xray indexes what an indexed
//! remote repository has cached, addressed as `<remote>-cache/<path>` (or
//! `<remote>/<path>`), and nothing it has not.
//!
//! The native proxy keeps cached files in `proxy_cache_artifacts`, not in
//! `artifacts`, so the per-artifact scan state of [`crate::compat::scan::state`]
//! never sees them. A cached package is instead scanned by its component id
//! (read from the path, e.g. `lodash/-/lodash-4.17.15.tgz` is
//! `npm://lodash:4.17.15`) through the graph-scan job
//! ([`crate::compat::scan::graph`]): the first `artifact/status` of an item
//! starts one, kept in `compat_xr_graph_scans` with the item named in its
//! request ([`ITEM_KEY`]). `artifact/status` answers that job's state and the
//! summary renders its outcome. Watches are not evaluated on cached items,
//! so their `violations` status is `NOT_SCANNED`.

use arsenal_store::StorePool;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::compat::scan::graph::{self, ScanRow};
use crate::compat::scan::state::{stored_key, Status};
use crate::compat::scan::view::{ComponentView, IssueView};

/// The request key that names the cached item (`<remote>/<path>`) a graph
/// scan belongs to.
pub const ITEM_KEY: &str = "x_remote_cache_item";
/// `created_by` of the graph scans started for cached items.
pub const CREATOR: &str = "xray:remote-cache";

/// One cached file of an indexed remote repository.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct Cached {
    pub repository_id: Uuid,
    /// The remote's own key.
    pub remote_key: String,
    pub path: String,
    pub sha256: String,
    pub format: String,
    pub cached_at: DateTime<Utc>,
}

impl Cached {
    /// `<remote>/<path>`, the item's name in its graph scan.
    pub fn item(&self) -> String {
        format!("{}/{}", self.remote_key, self.path)
    }

    /// The scanned component, when the path names a package.
    pub fn component(&self) -> Option<String> {
        component_of(&self.format, &self.path)
    }
}

/// The component id a cached file's path names: an npm tarball
/// (`<name>/-/<base>-<version>.tgz`, scoped `@s/<name>/-/...`) or a Maven
/// binary (`<group path>/<artifact>/<version>/<artifact>-<version>[-c].jar`).
pub fn component_of(format: &str, path: &str) -> Option<String> {
    let path = path.trim_matches('/');
    match format {
        "npm" => {
            let (name, file) = path.split_once("/-/")?;
            let base = name.rsplit('/').next()?;
            let version = file.strip_suffix(".tgz")?.strip_prefix(base)?;
            let version = version.strip_prefix('-')?;
            (!name.is_empty() && !version.is_empty() && !file.contains('/'))
                .then(|| format!("npm://{name}:{version}"))
        }
        "maven" | "gradle" => {
            let parts: Vec<&str> = path.split('/').collect();
            let [group @ .., artifact, version, file] = parts.as_slice() else {
                return None;
            };
            if group.is_empty() {
                return None;
            }
            let stem = file
                .strip_suffix(".jar")
                .or_else(|| file.strip_suffix(".war"))?;
            stem.strip_prefix(&format!("{artifact}-{version}"))
                .filter(|rest| rest.is_empty() || rest.starts_with('-'))?;
            Some(format!("gav://{}:{artifact}:{version}", group.join(".")))
        }
        _ => None,
    }
}

/// The cached item `repo`/`path` names, when `repo` (or the remote behind a
/// `<remote>-cache` key) is an Xray-indexed remote that has it cached.
pub async fn find(db: &StorePool, repo: &str, path: &str) -> arsenal_store::Result<Option<Cached>> {
    let mut keys = vec![repo];
    keys.extend(stored_key(repo));
    arsenal_store::query_as(
        "SELECT r.id AS repository_id, r.key AS remote_key, p.path, \
         COALESCE(p.checksum_sha256, '') AS sha256, r.format::text AS format, p.cached_at \
         FROM proxy_cache_artifacts p JOIN repositories r ON r.id = p.repository_id \
         JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = ANY($1) AND r.repo_type::text = 'remote' AND p.path = $2 \
         AND COALESCE((c.config->>'xrayIndex')::boolean, false) \
         ORDER BY array_position($1, r.key::text) LIMIT 1",
    )
    .bind(&keys)
    .bind(path.trim_matches('/'))
    .fetch_optional(db)
    .await
}

/// The latest graph scan of `c` started after it was cached.
pub async fn latest(db: &StorePool, c: &Cached) -> arsenal_store::Result<Option<ScanRow>> {
    let id: Option<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM compat_xr_graph_scans WHERE created_by = $1 \
         AND request->>$2 = $3 AND created_at >= $4 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(CREATOR)
    .bind(ITEM_KEY)
    .bind(c.item())
    .bind(c.cached_at)
    .fetch_optional(db)
    .await?;
    match id {
        Some(id) => graph::get(db, id).await,
        None => Ok(None),
    }
}

/// The SCA status of a cached item from its latest scan.
pub fn status_of(row: Option<&ScanRow>) -> Status {
    match row.map(|r| r.status.as_str()) {
        None => Status::Pending,
        Some("completed") => Status::Done,
        Some("failed") => Status::Failed,
        Some(_) => Status::Scanning,
    }
}

/// The scan of `c` (`None`: its path names no package), started, restarted
/// when stale and retried after a failure.
pub async fn ensure(db: &StorePool, c: &Cached) -> arsenal_store::Result<Option<ScanRow>> {
    let Some(root) = c.component() else {
        return Ok(None);
    };
    let row = latest(db, c).await?;
    match &row {
        Some(r) if r.stale => {
            graph::restart(db, r.id).await?;
            Ok(row)
        }
        Some(r) if r.status != "failed" => Ok(row),
        _ => {
            let request = json!({ "component_id": root, ITEM_KEY: c.item() });
            let id = graph::create(db, &request, &[], None, CREATOR).await?;
            graph::get(db, id).await
        }
    }
}

/// The `artifact/status` document of a cached item: its SCA status, and
/// `violations` not scanned (no watch is evaluated on cached items).
pub fn status_doc(sca: Status, time: DateTime<Utc>) -> Value {
    let time = time.to_rfc3339_opts(SecondsFormat::Secs, true);
    json!({
        "overall": { "status": sca.as_str(), "time": time },
        "details": {
            "sca": { "status": sca.as_str(), "time": time },
            "contextual_analysis": { "status": Status::NotSupported.as_str(), "time": time },
            "exposures": { "status": Status::NotScanned.as_str(), "time": time },
            "violations": { "status": Status::NotScanned.as_str(), "time": time },
        },
    })
}

/// The `artifact/status` document of `c` (`None`: nothing scans it).
pub async fn status(db: &StorePool, c: &Cached) -> arsenal_store::Result<Option<Value>> {
    let Some(row) = ensure(db, c).await? else {
        return Ok(None);
    };
    let s = status_of(Some(&row));
    let time = if s == Status::Done {
        row.created_at
    } else {
        Utc::now()
    };
    Ok(Some(status_doc(s, time)))
}

/// The issues and components of a completed scan of `c` (`None` before).
pub async fn findings(
    db: &StorePool,
    c: &Cached,
) -> arsenal_store::Result<Option<(Vec<IssueView>, Vec<ComponentView>)>> {
    let Some(row) = latest(db, c).await? else {
        return Ok(None);
    };
    if status_of(Some(&row)) != Status::Done {
        return Ok(None);
    }
    let outcome: graph::Outcome = row
        .outcome
        .clone()
        .and_then(|o| serde_json::from_value(o).ok())
        .unwrap_or_default();
    let ids: Vec<String> = outcome.hits.iter().map(|h| h.issue_id.clone()).collect();
    let rows = graph::issue_rows(db, &ids).await?;
    Ok(Some((
        graph::issue_views(&outcome, &rows),
        graph::component_views(&outcome, &row.root),
    )))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn npm_tarballs_name_their_package() {
        assert_eq!(
            component_of("npm", "lodash/-/lodash-4.17.15.tgz").as_deref(),
            Some("npm://lodash:4.17.15")
        );
        assert_eq!(
            component_of("npm", "/@types/node/-/node-20.1.0.tgz").as_deref(),
            Some("npm://@types/node:20.1.0")
        );
        assert_eq!(component_of("npm", "lodash"), None);
        assert_eq!(component_of("npm", "lodash/-/other-1.0.0.tgz"), None);
        assert_eq!(component_of("npm", "lodash/-/lodash-.tgz"), None);
    }

    #[test]
    fn maven_binaries_name_their_gav() {
        assert_eq!(
            component_of(
                "maven",
                "org/apache/commons/commons-text/1.9/commons-text-1.9.jar"
            )
            .as_deref(),
            Some("gav://org.apache.commons:commons-text:1.9")
        );
        assert_eq!(
            component_of("maven", "g/a/1.0/a-1.0-sources.jar").as_deref(),
            Some("gav://g:a:1.0")
        );
        assert_eq!(component_of("maven", "g/a/1.0/a-1.0.pom"), None);
        assert_eq!(component_of("maven", "a/1.0/a-1.0.jar"), None);
        assert_eq!(component_of("pypi", "x/y-1.0.tar.gz"), None);
    }

    #[test]
    fn statuses_follow_the_scan() {
        assert_eq!(status_of(None), Status::Pending);
        let doc = status_doc(Status::Done, DateTime::<Utc>::UNIX_EPOCH);
        assert_eq!(doc["overall"]["status"], "DONE");
        assert_eq!(doc["details"]["sca"]["status"], "DONE");
        assert_eq!(doc["details"]["violations"]["status"], "NOT_SCANNED");
        assert_eq!(doc["overall"]["time"], "1970-01-01T00:00:00Z");
    }

    #[test]
    fn items_are_named_by_remote_and_path() {
        let c = Cached {
            repository_id: Uuid::nil(),
            remote_key: "rem".into(),
            path: "lodash/-/lodash-4.17.15.tgz".into(),
            sha256: String::new(),
            format: "npm".into(),
            cached_at: Utc::now(),
        };
        assert_eq!(c.item(), "rem/lodash/-/lodash-4.17.15.tgz");
        assert_eq!(c.component().as_deref(), Some("npm://lodash:4.17.15"));
    }
}
