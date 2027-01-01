//! Download statistics of stored items (plan 1.4).
//!
//! The fork already records every body it serves: a hosted read writes a
//! `download_statistics` row through `artifact_service::record_download`
//! (bounded dispatcher, user attributed, HEAD excluded), a remote-cache serve
//! a `proxy_download_statistics` row keyed by `(repository_id, path)`. The
//! compat content route forwards reads to those native handlers, so plain and
//! virtual GETs are counted without any compat hook (one row per served
//! body; a second compat-side insert would double count).
//!
//! This module adds the two things compat needs on top:
//! - [`load`]: one batched read of the counters per `(repository, path)`, in
//!   Artifactory's terms (`downloadCount`, `lastDownloaded(By)`), shared by
//!   the storage `?stats` view, the AQL `stat` domain and the usage search.
//!   A serve from a remote's cache is a download of that cache item, so both
//!   tables feed `downloadCount`; the `remote*` fields are the smart-remote
//!   counters a statistics push reports (REQ-AF-STORAGE-023/043) and stay
//!   zero until that push lands;
//! - [`record`]: the recorder for bodies compat serves itself instead of a
//!   native handler (matrix-parameter GET, self-upstream reads), routed
//!   through the same native dispatcher.

use std::collections::HashMap;

use arsenal_store::StorePool;
use axum::{extract::FromRequestParts, http::request::Parts};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::download_telemetry::DownloadContext;
use crate::api::SharedState;

/// The download counters of one item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadStats {
    pub downloads: i64,
    pub last_downloaded: Option<DateTime<Utc>>,
    pub last_downloaded_by: Option<String>,
    pub remote_downloads: i64,
    pub remote_last_downloaded: Option<DateTime<Utc>>,
    pub remote_last_downloaded_by: Option<String>,
}

/// An item: its repository id and its path as stored (no leading `/`).
pub type ItemKey = (Uuid, String);

fn millis(t: Option<DateTime<Utc>>) -> i64 {
    t.map(|t| t.timestamp_millis()).unwrap_or(0)
}

/// A stored path in the form the `artifacts` and proxy tables use.
pub fn stored_path(path: &str) -> String {
    path.trim_start_matches('/').to_string()
}

impl DownloadStats {
    /// True when nothing was ever served (AQL `stat.downloads` is then null).
    pub fn never_downloaded(&self) -> bool {
        self.downloads == 0 && self.remote_downloads == 0
    }

    /// `GET api/storage/<repo>/<path>?stats`.
    pub fn storage_json(&self, uri: &str) -> Value {
        let mut out = json!({
            "uri": uri,
            "downloadCount": self.downloads,
            "lastDownloaded": millis(self.last_downloaded),
            "remoteDownloadCount": self.remote_downloads,
            "remoteLastDownloaded": millis(self.remote_last_downloaded),
        });
        if let Some(by) = &self.last_downloaded_by {
            out["lastDownloadedBy"] = json!(by);
        }
        if let Some(by) = &self.remote_last_downloaded_by {
            out["remoteLastDownloadedBy"] = json!(by);
        }
        out
    }
}

/// Pairs of parallel arrays for an `UNNEST` over item keys.
fn unnest_args(keys: &[ItemKey]) -> (Vec<Uuid>, Vec<String>) {
    keys.iter()
        .map(|(repo, path)| (*repo, stored_path(path)))
        .unzip()
}

/// The counters of every item in `keys`; items never served map to the
/// default (all zero). Keys are normalised with [`stored_path`].
pub async fn load(
    db: &StorePool,
    keys: &[ItemKey],
) -> arsenal_store::Result<HashMap<ItemKey, DownloadStats>> {
    let mut out: HashMap<ItemKey, DownloadStats> = keys
        .iter()
        .map(|(r, p)| ((*r, stored_path(p)), DownloadStats::default()))
        .collect();
    if keys.is_empty() {
        return Ok(out);
    }
    let (repos, paths) = unnest_args(keys);
    type Row = (Uuid, String, i64, Option<DateTime<Utc>>, Option<String>);
    // One statement for both sources; the latest row of each names the user.
    let rows: Vec<Row> = arsenal_store::query_as(
        r#"
        WITH k AS (
            SELECT DISTINCT * FROM UNNEST($1::uuid[], $2::text[]) AS t(repository_id, path)
        ),
        local AS (
            SELECT k.repository_id, k.path, d.downloaded_at, d.user_id
            FROM k
            JOIN artifacts a ON a.repository_id = k.repository_id AND a.path = k.path
                            AND a.is_deleted = false
            JOIN download_statistics d ON d.artifact_id = a.id
        ),
        remote AS (
            SELECT k.repository_id, k.path, p.downloaded_at, p.user_id
            FROM k
            JOIN proxy_download_statistics p
              ON p.repository_id = k.repository_id AND p.path = k.path
        ),
        both_ AS (
            SELECT * FROM local
            UNION ALL
            SELECT * FROM remote
        )
        SELECT s.repository_id, s.path, s.n, s.last, u.username
        FROM (
            SELECT repository_id, path, COUNT(*)::int8 AS n,
                   MAX(downloaded_at) AS last,
                   (ARRAY_AGG(user_id ORDER BY downloaded_at DESC))[1] AS last_user
            FROM both_
            GROUP BY repository_id, path
        ) s
        LEFT JOIN users u ON u.id = s.last_user
        "#,
    )
    .bind(repos)
    .bind(paths)
    .fetch_all(db)
    .await?;
    for (repo, path, n, last, by) in rows {
        let entry = out.entry((repo, path)).or_default();
        entry.downloads = n;
        entry.last_downloaded = last;
        entry.last_downloaded_by = by;
    }
    apply_remote_counters(db, &mut out, keys).await?;
    Ok(out)
}

/// The `remote*` counters: downloads a downstream smart remote pushed for
/// these items (`compat_download_stats`, filled by the formats wave's
/// statistics receiver, REQ-AF-STORAGE-043 / REQ-AF-FORMATS-JVM-023).
async fn apply_remote_counters(
    db: &StorePool,
    out: &mut HashMap<ItemKey, DownloadStats>,
    keys: &[ItemKey],
) -> arsenal_store::Result<()> {
    let (repos, paths) = unnest_args(keys);
    type Row = (Uuid, String, i64, i64, Option<String>);
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT s.repository_id, s.path, s.remote_download_count, s.remote_last_downloaded, \
                s.remote_last_downloaded_by \
         FROM compat_download_stats s \
         JOIN UNNEST($1::uuid[], $2::text[]) AS k(repository_id, path) \
           ON k.repository_id = s.repository_id AND k.path = s.path \
         WHERE s.remote_download_count > 0",
    )
    .bind(repos)
    .bind(paths)
    .fetch_all(db)
    .await?;
    for (repo, path, n, last_ms, by) in rows {
        let entry = out.entry((repo, path)).or_default();
        entry.remote_downloads = n;
        entry.remote_last_downloaded = DateTime::<Utc>::from_timestamp_millis(last_ms);
        entry.remote_last_downloaded_by = by;
    }
    Ok(())
}

/// The counters of one item.
pub async fn load_one(
    db: &StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<DownloadStats> {
    let key = (repository_id, stored_path(path));
    let mut all = load(db, std::slice::from_ref(&key)).await?;
    Ok(all.remove(&key).unwrap_or_default())
}

/// Record one body compat served itself (not through a native handler,
/// which records on its own). HEAD and synthesized requests without a body
/// are skipped by the native recorder. Never blocks or fails the response.
pub async fn record(state: &SharedState, parts: &mut Parts, artifact_id: Uuid) {
    let ctx = match DownloadContext::from_request_parts(parts, state).await {
        Ok(ctx) => ctx,
        Err(never) => match never {},
    };
    crate::services::artifact_service::record_download(&state.db, artifact_id, &ctx).await;
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_never_downloaded_item_reports_zeroes_and_no_user() {
        let s = DownloadStats::default();
        assert!(s.never_downloaded());
        let v = s.storage_json("http://h/artifactory/api/storage/r/a.txt");
        assert_eq!(v["downloadCount"], 0);
        assert_eq!(v["lastDownloaded"], 0);
        assert_eq!(v["remoteDownloadCount"], 0);
        assert_eq!(v["remoteLastDownloaded"], 0);
        assert!(v.get("lastDownloadedBy").is_none());
        assert_eq!(v["uri"], "http://h/artifactory/api/storage/r/a.txt");
    }

    #[test]
    fn a_downloaded_item_reports_millis_and_user() {
        let at = DateTime::from_timestamp_millis(1_700_000_000_123).unwrap();
        let s = DownloadStats {
            downloads: 2,
            last_downloaded: Some(at),
            last_downloaded_by: Some("admin".into()),
            ..Default::default()
        };
        assert!(!s.never_downloaded());
        let v = s.storage_json("u");
        assert_eq!(v["downloadCount"], 2);
        assert_eq!(v["lastDownloaded"], 1_700_000_000_123i64);
        assert_eq!(v["lastDownloadedBy"], "admin");
        assert!(v.get("remoteLastDownloadedBy").is_none());
    }

    #[test]
    fn paths_are_keyed_without_a_leading_slash() {
        assert_eq!(stored_path("/a/b.txt"), "a/b.txt");
        assert_eq!(stored_path("a/b.txt"), "a/b.txt");
        let r = Uuid::new_v4();
        let (repos, paths) = unnest_args(&[(r, "/x".into()), (r, "y".into())]);
        assert_eq!(repos, vec![r, r]);
        assert_eq!(paths, vec!["x".to_string(), "y".to_string()]);
    }

    /// Hosted and remote-cache serves are counted per item, the latest row
    /// names the user, an unknown item is all zero.
    #[tokio::test]
    async fn counters_are_read_per_item_from_both_tables() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let key = format!("dlstats-{}", Uuid::new_v4());
        let repo: Uuid = arsenal_store::query_scalar(
            "INSERT INTO repositories (key, name, format, repo_type, storage_backend, storage_path) \
             VALUES ($1, $1, 'generic', 'local', 'filesystem', '/tmp') RETURNING id",
        )
        .bind(&key)
        .fetch_one(&db)
        .await
        .unwrap();
        let art: Uuid = arsenal_store::query_scalar(
            "INSERT INTO artifacts (repository_id, path, name, size_bytes, checksum_sha256, \
             content_type, storage_key) VALUES ($1, 'd/a.txt', 'a.txt', 1, $2, 'text/plain', $3) \
             RETURNING id",
        )
        .bind(repo)
        .bind(format!("{:064x}", 1))
        .bind(format!("k/{key}"))
        .fetch_one(&db)
        .await
        .unwrap();
        let admin: Option<(Uuid, String)> =
            arsenal_store::query_as("SELECT id, username FROM users ORDER BY created_at LIMIT 1")
                .fetch_optional(&db)
                .await
                .unwrap();
        let (uid, uname) = match admin {
            Some((id, name)) => (Some(id), Some(name)),
            None => (None, None),
        };
        arsenal_store::query(
            "INSERT INTO download_statistics (artifact_id, user_id, downloaded_at) VALUES \
             ($1, NULL, now() - interval '1 hour'), ($1, $2, now())",
        )
        .bind(art)
        .bind(uid)
        .execute(&db)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO proxy_download_statistics (repository_id, path) VALUES ($1, 'd/r.bin')",
        )
        .bind(repo)
        .execute(&db)
        .await
        .unwrap();

        let got = load(
            &db,
            &[
                (repo, "/d/a.txt".into()),
                (repo, "d/r.bin".into()),
                (repo, "d/none".into()),
            ],
        )
        .await
        .unwrap();
        let a = &got[&(repo, "d/a.txt".to_string())];
        assert_eq!(a.downloads, 2);
        assert!(a.last_downloaded.is_some());
        assert_eq!(a.last_downloaded_by, uname);
        assert_eq!(a.remote_downloads, 0);
        let r = &got[&(repo, "d/r.bin".to_string())];
        assert_eq!((r.downloads, r.remote_downloads), (1, 0));
        assert!(r.last_downloaded.is_some());
        assert!(got[&(repo, "d/none".to_string())].never_downloaded());
        assert_eq!(load_one(&db, repo, "d/a.txt").await.unwrap().downloads, 2);
        assert!(load(&db, &[]).await.unwrap().is_empty());

        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(repo)
            .execute(&db)
            .await
            .unwrap();
    }
}
