//! Database reads of release bundle versions (task 2.4): the live versions of
//! a bundle, one version with its files, and the per-name groups of a bundle
//! repository.

use arsenal_store::{driver::Record, FromRow, Row, StorePool};
use uuid::Uuid;

use crate::error::{AppError, Result};

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// One live bundle version as the read endpoints show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRow {
    pub id: Uuid,
    pub repository_key: String,
    pub project_key: Option<String>,
    pub name: String,
    pub version: String,
    pub status: String,
    pub release_status: String,
    pub current_stage: Option<String>,
    pub draft: bool,
    pub tag: Option<String>,
    pub created_by: String,
    pub created_millis: i64,
}

impl FromRow<'_, Record> for VersionRow {
    fn from_row(row: &Record) -> arsenal_store::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            repository_key: row.try_get("repository_key")?,
            project_key: row.try_get("project_key")?,
            name: row.try_get("name")?,
            version: row.try_get("version")?,
            status: row.try_get("status")?,
            release_status: row.try_get("release_status")?,
            current_stage: row.try_get("current_stage")?,
            draft: row.try_get("draft")?,
            tag: row.try_get("tag")?,
            created_by: row.try_get("created_by")?,
            created_millis: row.try_get("created_millis")?,
        })
    }
}

/// `SELECT <version columns> FROM compat_lc_bundles <rest>` as a static string.
macro_rules! select_versions {
    ($rest:literal) => {
        concat!(
            "SELECT id, repository_key, project_key, name, version, status, release_status, \
             current_stage, draft, tag, created_by, created_millis FROM compat_lc_bundles ",
            $rest
        )
    };
}

/// One file of a version, as recorded at creation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub source_repository_key: String,
    pub source_path: String,
    pub sha256: String,
    pub size: i64,
    pub package_type: String,
    pub package_name: Option<String>,
    pub package_version: Option<String>,
}

impl FromRow<'_, Record> for FileRow {
    fn from_row(row: &Record) -> arsenal_store::Result<Self> {
        Ok(Self {
            source_repository_key: row.try_get("source_repository_key")?,
            source_path: row.try_get("source_path")?,
            sha256: row.try_get("sha256")?,
            size: row.try_get("size_bytes")?,
            package_type: row.try_get("package_type")?,
            package_name: row.try_get("package_name")?,
            package_version: row.try_get("package_version")?,
        })
    }
}

/// The live versions of bundle `name` in `repo_key`, newest first.
pub async fn versions(db: &StorePool, repo_key: &str, name: &str) -> Result<Vec<VersionRow>> {
    arsenal_store::query_as(select_versions!(
        "WHERE repository_key = $1 AND name = $2 AND deleted_at IS NULL \
         ORDER BY created_millis DESC, version DESC"
    ))
    .bind(repo_key)
    .bind(name)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The live version `(repo_key, name, version)`.
pub async fn version(
    db: &StorePool,
    repo_key: &str,
    name: &str,
    version: &str,
) -> Result<Option<VersionRow>> {
    arsenal_store::query_as(select_versions!(
        "WHERE repository_key = $1 AND name = $2 AND version = $3 AND deleted_at IS NULL"
    ))
    .bind(repo_key)
    .bind(name)
    .bind(version)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// The most recently deleted version `(repo_key, name, version)`: what a
/// restore brings back.
pub async fn deleted_version(
    db: &StorePool,
    repo_key: &str,
    name: &str,
    version: &str,
) -> Result<Option<VersionRow>> {
    arsenal_store::query_as(select_versions!(
        "WHERE repository_key = $1 AND name = $2 AND version = $3 AND deleted_at IS NOT NULL \
         ORDER BY deleted_at DESC LIMIT 1"
    ))
    .bind(repo_key)
    .bind(name)
    .bind(version)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// The live versions among `ids`.
pub async fn versions_by_ids(db: &StorePool, ids: &[Uuid]) -> Result<Vec<VersionRow>> {
    arsenal_store::query_as(select_versions!(
        "WHERE id = ANY($1) AND deleted_at IS NULL"
    ))
    .bind(ids)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The live versions holding a file with `sha256` or at source path
/// `source_path`, newest first, in `repo_key` when given.
pub async fn versions_with_file(
    db: &StorePool,
    sha256: Option<&str>,
    source_path: Option<&str>,
    repo_key: Option<&str>,
) -> Result<Vec<VersionRow>> {
    arsenal_store::query_as(select_versions!(
        "WHERE deleted_at IS NULL \
           AND id IN (SELECT bundle_id FROM compat_lc_bundle_artifacts \
                      WHERE sha256 = $1 OR source_path = $2) \
           AND ($3::text IS NULL OR repository_key = $3) \
         ORDER BY created_millis DESC, name, version"
    ))
    .bind(sha256)
    .bind(source_path)
    .bind(repo_key)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The files of version `bundle_id` in creation order.
pub async fn files(db: &StorePool, bundle_id: Uuid) -> Result<Vec<FileRow>> {
    arsenal_store::query_as(
        "SELECT source_repository_key, source_path, sha256, size_bytes, package_type, \
         package_name, package_version FROM compat_lc_bundle_artifacts \
         WHERE bundle_id = $1 ORDER BY position, source_repository_key, source_path",
    )
    .bind(bundle_id)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// Every live version of bundle repository `repo_key`, newest first within a
/// name: the input of the `names` and `groups` views.
pub async fn all_versions(db: &StorePool, repo_key: &str) -> Result<Vec<VersionRow>> {
    arsenal_store::query_as(select_versions!(
        "WHERE repository_key = $1 AND deleted_at IS NULL \
         ORDER BY name, created_millis DESC, version DESC"
    ))
    .bind(repo_key)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn versions_files_and_groups_read_live_rows() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let repo = format!("lcq-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let mut ids = Vec::new();
        for (version, millis, deleted) in [("1", 1_i64, false), ("2", 2, false), ("3", 3, true)] {
            let id: Uuid = arsenal_store::query_scalar(
                "INSERT INTO compat_lc_bundles (repository_key, name, version, created_by, \
                 created_millis, deleted_at) \
                 VALUES ($1, 'rb', $2, 'admin', $3, CASE WHEN $4 THEN now() END) RETURNING id",
            )
            .bind(&repo)
            .bind(version)
            .bind(millis)
            .bind(deleted)
            .fetch_one(&db)
            .await
            .unwrap();
            ids.push(id);
        }
        arsenal_store::query(
            "INSERT INTO compat_lc_bundle_artifacts (bundle_id, position, source_repository_key, \
             source_path, sha256, size_bytes, storage_key) \
             VALUES ($1, 1, 's', 'b.txt', 'x', 2, 'k'), ($1, 0, 's', 'a.txt', 'y', 1, 'k')",
        )
        .bind(ids[0])
        .execute(&db)
        .await
        .unwrap();

        let live = versions(&db, &repo, "rb").await.unwrap();
        let listed: Vec<&str> = live.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(listed, ["2", "1"]);
        assert_eq!(live[0].status, "COMPLETED");
        assert_eq!(live[0].release_status, "PRE_RELEASE");
        assert!(!live[0].draft);
        assert!(version(&db, &repo, "rb", "3").await.unwrap().is_none());
        let gone = deleted_version(&db, &repo, "rb", "3")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(gone.id, ids[2]);
        assert!(deleted_version(&db, &repo, "rb", "1")
            .await
            .unwrap()
            .is_none());
        let one = version(&db, &repo, "rb", "1").await.unwrap().unwrap();
        assert_eq!(one.id, ids[0]);
        let paths: Vec<String> = files(&db, one.id)
            .await
            .unwrap()
            .into_iter()
            .map(|f| f.source_path)
            .collect();
        assert_eq!(paths, ["a.txt", "b.txt"]);
        assert_eq!(all_versions(&db, &repo).await.unwrap().len(), 2);
        assert!(versions(&db, "lcq-none", "rb").await.unwrap().is_empty());

        arsenal_store::query("DELETE FROM compat_lc_bundles WHERE repository_key = $1")
            .bind(&repo)
            .execute(&db)
            .await
            .unwrap();
    }
}
