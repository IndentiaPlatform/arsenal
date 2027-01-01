//! Database side of release bundle versions (task 2.2): source file lookup,
//! the duplicate check and the transactional insert of a new version.
//!
//! A version is one `compat_lc_bundles` row, one `compat_lc_bundle_artifacts`
//! row per file, and native `artifacts` rows in the bundle repository: one per
//! file at `<n>/<v>/artifacts/<type>/<path>` and the manifest at
//! `<n>/<v>/release-bundle.json.evd`.

use arsenal_store::{Row, StorePool};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{AppError, Result};
use crate::storage::StorageLocation;

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// A live source file of a bundle, with what its repository says about it.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceFile {
    pub repository_id: Uuid,
    pub repository_key: String,
    pub repo_type: String,
    pub visibility: String,
    pub storage: StorageLocation,
    pub package_type: String,
    pub artifact_id: Uuid,
    pub path: String,
    pub name: String,
    pub version: Option<String>,
    pub sha256: String,
    pub sha1: Option<String>,
    pub md5: Option<String>,
    pub size: i64,
    pub content_type: String,
    pub storage_key: String,
}

/// The live file `path` of repository `repo_key`, if there is one.
pub async fn source_file(db: &StorePool, repo_key: &str, path: &str) -> Result<Option<SourceFile>> {
    let row = arsenal_store::query(
        "SELECT r.id AS repository_id, r.key, r.repo_type::text AS repo_type, \
                r.visibility::text AS visibility, r.storage_backend, r.storage_path, \
                COALESCE(c.package_type, r.format::text) AS package_type, \
                a.id AS artifact_id, a.path, a.name, a.version, a.checksum_sha256, \
                a.checksum_sha1, a.checksum_md5, a.size_bytes, a.content_type, a.storage_key \
         FROM repositories r \
         JOIN artifacts a ON a.repository_id = r.id \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND a.path = $2 AND a.is_deleted = false",
    )
    .bind(repo_key)
    .bind(path)
    .fetch_optional(db)
    .await
    .map_err(db_err)?;
    let Some(row) = row else { return Ok(None) };
    let text = |c: &str| row.try_get::<String, _>(c).map_err(db_err);
    let opt = |c: &str| row.try_get::<Option<String>, _>(c).map_err(db_err);
    Ok(Some(SourceFile {
        repository_id: row.try_get("repository_id").map_err(db_err)?,
        repository_key: text("key")?,
        repo_type: text("repo_type")?,
        visibility: text("visibility")?,
        storage: StorageLocation {
            backend: text("storage_backend")?,
            path: text("storage_path")?,
        },
        package_type: text("package_type")?,
        artifact_id: row.try_get("artifact_id").map_err(db_err)?,
        path: text("path")?,
        name: text("name")?,
        version: opt("version")?,
        sha256: text("checksum_sha256")?.trim().to_string(),
        sha1: opt("checksum_sha1")?.map(|s| s.trim().to_string()),
        md5: opt("checksum_md5")?.map(|s| s.trim().to_string()),
        size: row.try_get("size_bytes").map_err(db_err)?,
        content_type: text("content_type")?,
        storage_key: text("storage_key")?,
    }))
}

/// Whether a live version `(repository_key, name, version)` exists.
pub async fn version_exists(
    db: &StorePool,
    repo_key: &str,
    name: &str,
    version: &str,
) -> Result<bool> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_lc_bundles WHERE repository_key = $1 \
         AND name = $2 AND version = $3 AND deleted_at IS NULL)",
    )
    .bind(repo_key)
    .bind(name)
    .bind(version)
    .fetch_one(db)
    .await
    .map_err(db_err)
}

/// One file of a new version, as stored in the bundle repository.
#[derive(Debug, Clone, PartialEq)]
pub struct NewFile {
    pub source: SourceFile,
    /// Path of the copy in the bundle repository.
    pub bundle_path: String,
    /// Storage key of the copy in the bundle repository.
    pub bundle_storage_key: String,
    /// The builds that brought the file (`[]` outside build sources).
    pub build_refs: Value,
}

/// The stored manifest of a new version.
#[derive(Debug, Clone, PartialEq)]
pub struct NewManifest {
    pub path: String,
    pub storage_key: String,
    pub sha256: String,
    pub sha1: String,
    pub md5: String,
    pub size: i64,
    /// The manifest document (the signed statement's predicate).
    pub document: Value,
    /// The DSSE envelope stored as the manifest file; its sha256 is
    /// [`Self::sha256`].
    pub dsse: Value,
    pub signing_key_name: String,
}

/// A new bundle version to insert.
#[derive(Debug, Clone, PartialEq)]
pub struct NewVersion {
    pub id: Uuid,
    pub repository_id: Uuid,
    pub repository_key: String,
    pub project_key: Option<String>,
    pub name: String,
    pub version: String,
    pub tag: Option<String>,
    /// A draft has no manifest until it is finalized.
    pub draft: bool,
    pub source_type: String,
    pub sources: Value,
    pub created_by: String,
    pub created_by_id: Uuid,
    pub created_millis: i64,
    pub files: Vec<NewFile>,
    /// The signed manifest; `None` for a draft.
    pub manifest: Option<NewManifest>,
}

/// Outcome of [`insert_version`].
#[derive(Debug, PartialEq, Eq)]
pub enum Inserted {
    Created,
    /// A concurrent create won the `(repository, name, version)` key.
    Duplicate,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::compat::lifecycle) async fn insert_artifact_row(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    repository_id: Uuid,
    path: &str,
    sha256: &str,
    sha1: Option<&str>,
    md5: Option<&str>,
    size: i64,
    content_type: &str,
    storage_key: &str,
    uploaded_by: Uuid,
) -> Result<Uuid> {
    let name = path.rsplit('/').next().unwrap_or(path);
    arsenal_store::query_scalar(
        "INSERT INTO artifacts (repository_id, path, name, size_bytes, checksum_sha256, \
         checksum_sha1, checksum_md5, content_type, storage_key, uploaded_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
    )
    .bind(repository_id)
    .bind(path)
    .bind(name)
    .bind(size)
    .bind(sha256)
    .bind(sha1)
    .bind(md5)
    .bind(content_type)
    .bind(storage_key)
    .bind(uploaded_by)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)
}

fn is_unique_violation(e: &arsenal_store::Error) -> bool {
    matches!(e, arsenal_store::Error::Database(d) if d.code().as_deref() == Some("23505"))
}

/// Who a version belongs to and who made it: what its manifest rows and
/// creation evidence need besides the manifest itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner<'a> {
    pub bundle_id: Uuid,
    pub repository_id: Uuid,
    pub repository_key: &'a str,
    pub created_by: &'a str,
    pub created_by_id: Uuid,
}

impl NewVersion {
    fn owner(&self) -> Owner<'_> {
        Owner {
            bundle_id: self.id,
            repository_id: self.repository_id,
            repository_key: &self.repository_key,
            created_by: &self.created_by,
            created_by_id: self.created_by_id,
        }
    }
}

/// Store the signed manifest as an artifact of the bundle repository and
/// record it as the version's creation evidence (id = its sha256).
async fn insert_manifest(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    o: Owner<'_>,
    m: &NewManifest,
) -> Result<()> {
    insert_artifact_row(
        tx,
        o.repository_id,
        &m.path,
        &m.sha256,
        Some(&m.sha1),
        Some(&m.md5),
        m.size,
        "application/json",
        &m.storage_key,
        o.created_by_id,
    )
    .await?;
    arsenal_store::query(
        "INSERT INTO compat_lc_evidence (id, subject_repository_key, subject_path, \
         subject_sha256, name, predicate_type, predicate, dsse, bundle_id, selector, created_by) \
         VALUES ($1, $2, $3, $1, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(&m.sha256)
    .bind(o.repository_key)
    .bind(&m.path)
    .bind(super::create::MANIFEST_FILE)
    .bind(super::sign::PREDICATE_TYPE)
    .bind(&m.document)
    .bind(&m.dsse)
    .bind(o.bundle_id)
    .bind(super::sign::EVIDENCE_SELECTOR)
    .bind(o.created_by)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Insert `files` (positions from `first_position`) as bundle-repository
/// artifacts and `compat_lc_bundle_artifacts` rows of the version.
async fn insert_files(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    o: Owner<'_>,
    first_position: i32,
    files: &[NewFile],
) -> Result<()> {
    for (position, f) in (first_position..).zip(files) {
        let s = &f.source;
        let artifact_id = insert_artifact_row(
            tx,
            o.repository_id,
            &f.bundle_path,
            &s.sha256,
            s.sha1.as_deref(),
            s.md5.as_deref(),
            s.size,
            &s.content_type,
            &f.bundle_storage_key,
            o.created_by_id,
        )
        .await?;
        arsenal_store::query(
            "INSERT INTO compat_lc_bundle_artifacts (bundle_id, position, source_repository_key, \
             source_path, sha256, sha1, md5, size_bytes, storage_key, content_type, package_type, \
             package_name, package_version, bundle_artifact_id, build_refs) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        )
        .bind(o.bundle_id)
        .bind(position)
        .bind(&s.repository_key)
        .bind(&s.path)
        .bind(&s.sha256)
        .bind(&s.sha1)
        .bind(&s.md5)
        .bind(s.size)
        .bind(&f.bundle_storage_key)
        .bind(&s.content_type)
        .bind(&s.package_type)
        .bind(&s.name)
        .bind(&s.version)
        .bind(artifact_id)
        .bind(&f.build_refs)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}

/// Lock version `bundle_id` for a draft change; answers whether it is still
/// a live draft.
async fn lock_draft(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    bundle_id: Uuid,
) -> Result<bool> {
    let draft: Option<bool> = arsenal_store::query_scalar(
        "SELECT draft FROM compat_lc_bundles WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(bundle_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(draft == Some(true))
}

/// Outcome of a draft change ([`add_files`], [`finalize`]).
#[derive(Debug, PartialEq, Eq)]
pub enum DraftChange {
    Done,
    /// The version is not (or no longer) a draft.
    NotDraft,
}

/// Add `files` to the draft version of `o`, after its existing ones; files
/// it already holds (same source `repo/path`) are left out. Answers the
/// outcome and how many files were added.
pub async fn add_files(
    db: &StorePool,
    o: Owner<'_>,
    files: &[NewFile],
) -> Result<(DraftChange, usize)> {
    let mut tx = db.begin().await.map_err(db_err)?;
    if !lock_draft(&mut tx, o.bundle_id).await? {
        return Ok((DraftChange::NotDraft, 0));
    }
    let held: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT source_repository_key, source_path FROM compat_lc_bundle_artifacts \
         WHERE bundle_id = $1",
    )
    .bind(o.bundle_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    let new: Vec<NewFile> = files
        .iter()
        .filter(|f| {
            !held
                .iter()
                .any(|(r, p)| *r == f.source.repository_key && *p == f.source.path)
        })
        .cloned()
        .collect();
    let next: i32 = arsenal_store::query_scalar(
        "SELECT COALESCE(MAX(position) + 1, 0) FROM compat_lc_bundle_artifacts WHERE bundle_id = $1",
    )
    .bind(o.bundle_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    insert_files(&mut tx, o, next, &new).await?;
    tx.commit().await.map_err(db_err)?;
    Ok((DraftChange::Done, new.len()))
}

/// Complete the draft version of `o` with its signed manifest: it becomes
/// `COMPLETED`, `draft: false` and immutable.
pub async fn finalize(db: &StorePool, o: Owner<'_>, m: &NewManifest) -> Result<DraftChange> {
    let mut tx = db.begin().await.map_err(db_err)?;
    if !lock_draft(&mut tx, o.bundle_id).await? {
        return Ok(DraftChange::NotDraft);
    }
    arsenal_store::query(
        "UPDATE compat_lc_bundles SET status = 'COMPLETED', draft = false, \
         release_bundle_sha256 = $2, manifest = $3, signing_key_name = $4 WHERE id = $1",
    )
    .bind(o.bundle_id)
    .bind(&m.sha256)
    .bind(&m.document)
    .bind(&m.signing_key_name)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    insert_manifest(&mut tx, o, m).await?;
    tx.commit().await.map_err(db_err)?;
    Ok(DraftChange::Done)
}

/// Set (`Some`) or clear (`None`) the tag of live version `bundle_id`
/// (task 3.7, REQ-LIFECYCLE-014). `false` when the version is gone.
pub async fn set_tag(db: &StorePool, bundle_id: Uuid, tag: Option<&str>) -> Result<bool> {
    let done = arsenal_store::query(
        "UPDATE compat_lc_bundles SET tag = $2 WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(bundle_id)
    .bind(tag)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(done.rows_affected() == 1)
}

/// The recorded `source_type` of version `bundle_id`.
pub async fn source_type(db: &StorePool, bundle_id: Uuid) -> Result<String> {
    arsenal_store::query_scalar(
        "SELECT COALESCE(source_type, '') FROM compat_lc_bundles WHERE id = $1",
    )
    .bind(bundle_id)
    .fetch_one(db)
    .await
    .map_err(db_err)
}

/// The DSSE envelope of the live version `(repo_key, name, version)`.
pub async fn signature(
    db: &StorePool,
    repo_key: &str,
    name: &str,
    version: &str,
) -> Result<Option<Value>> {
    arsenal_store::query_scalar(
        "SELECT e.dsse FROM compat_lc_bundles b \
         JOIN compat_lc_evidence e ON e.bundle_id = b.id AND e.selector = $4 \
         WHERE b.repository_key = $1 AND b.name = $2 AND b.version = $3 \
         AND b.deleted_at IS NULL LIMIT 1",
    )
    .bind(repo_key)
    .bind(name)
    .bind(version)
    .bind(super::sign::EVIDENCE_SELECTOR)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// Soft-delete live version `bundle_id` (task 3.8/5.1, REQ-LIFECYCLE-021,
/// 037, 041) in one transaction: the files its promotions placed are deleted
/// (natively, `is_deleted`), its promotion records and evidence go, its
/// bundle-repository rows (files and `manifest_path`) are removed and the
/// version keeps its row and file list with `deleted_at`/`deleted_by` set.
/// `false` when the version is not live.
pub async fn delete_version(
    db: &StorePool,
    bundle_id: Uuid,
    manifest_path: &str,
    deleted_by: &str,
) -> Result<bool> {
    let mut tx = db.begin().await.map_err(db_err)?;
    let repo_key: Option<String> = arsenal_store::query_scalar(
        "SELECT repository_key FROM compat_lc_bundles \
         WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(bundle_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some(repo_key) = repo_key else {
        return Ok(false);
    };
    let statements = [
        "UPDATE artifacts SET is_deleted = true, updated_at = NOW() \
         WHERE is_deleted = false AND id IN (SELECT f.artifact_id FROM compat_lc_promoted_files f \
         JOIN compat_lc_promotions p ON p.id = f.promotion_id WHERE p.bundle_id = $1)",
        "DELETE FROM compat_lc_promotions WHERE bundle_id = $1",
        "DELETE FROM compat_lc_evidence WHERE bundle_id = $1",
        "DELETE FROM artifacts WHERE id IN (SELECT bundle_artifact_id \
         FROM compat_lc_bundle_artifacts WHERE bundle_id = $1)",
    ];
    for sql in statements {
        arsenal_store::query(sql)
            .bind(bundle_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
    }
    arsenal_store::query(
        "DELETE FROM artifacts WHERE path = $2 \
         AND repository_id = (SELECT id FROM repositories WHERE key = $1)",
    )
    .bind(&repo_key)
    .bind(manifest_path)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    arsenal_store::query(
        "UPDATE compat_lc_bundles SET deleted_at = now(), deleted_by = $2, current_stage = NULL \
         WHERE id = $1",
    )
    .bind(bundle_id)
    .bind(deleted_by)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(true)
}

/// A soft-deleted version, as `records/deleted` lists it.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct DeletedRow {
    pub repository_key: String,
    pub project_key: Option<String>,
    pub name: String,
    pub version: String,
    pub created_millis: i64,
    pub deleted_by: String,
    pub deleted_millis: i64,
}

/// The soft-deleted versions of bundle repository `repo_key`, most recently
/// deleted first, at most `limit`.
pub async fn deleted_versions(
    db: &StorePool,
    repo_key: &str,
    limit: i64,
) -> Result<Vec<DeletedRow>> {
    arsenal_store::query_as(
        "SELECT repository_key, project_key, name, version, created_millis, \
         COALESCE(deleted_by, '') AS deleted_by, \
         (EXTRACT(EPOCH FROM deleted_at) * 1000)::BIGINT AS deleted_millis \
         FROM compat_lc_bundles WHERE repository_key = $1 AND deleted_at IS NOT NULL \
         ORDER BY deleted_at DESC, name, version LIMIT $2",
    )
    .bind(repo_key)
    .bind(limit)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// One recorded file of a version, as [`restore_version`] rebuilds it.
#[derive(arsenal_store::FromRow)]
struct StoredFile {
    id: Uuid,
    source_path: String,
    package_type: String,
    sha256: String,
    sha1: Option<String>,
    md5: Option<String>,
    size_bytes: i64,
    content_type: Option<String>,
    storage_key: String,
}

/// Outcome of [`restore_version`].
#[derive(Debug, PartialEq, Eq)]
pub enum Restored {
    Done,
    /// The version is no longer deleted.
    Gone,
    /// A live version with the same key exists.
    Conflict,
}

/// Bring soft-deleted version `o.bundle_id` back (REQ-LIFECYCLE-021):
/// `COMPLETED`, `PRE_RELEASE`, no stage, its bundle-repository rows rebuilt
/// from its file list (same storage keys) and signed again with `m`.
pub async fn restore_version(db: &StorePool, o: Owner<'_>, m: &NewManifest) -> Result<Restored> {
    let mut tx = db.begin().await.map_err(db_err)?;
    let updated = arsenal_store::query_as::<_, (String, String)>(
        "UPDATE compat_lc_bundles SET deleted_at = NULL, deleted_by = NULL, \
         status = 'COMPLETED', release_status = 'PRE_RELEASE', current_stage = NULL, \
         draft = false, release_bundle_sha256 = $2, manifest = $3, signing_key_name = $4 \
         WHERE id = $1 AND deleted_at IS NOT NULL RETURNING name, version",
    )
    .bind(o.bundle_id)
    .bind(&m.sha256)
    .bind(&m.document)
    .bind(&m.signing_key_name)
    .fetch_optional(&mut *tx)
    .await;
    let (name, version) = match updated {
        Ok(Some(nv)) => nv,
        Ok(None) => return Ok(Restored::Gone),
        Err(e) if is_unique_violation(&e) => return Ok(Restored::Conflict),
        Err(e) => return Err(db_err(e)),
    };
    let files: Vec<StoredFile> = arsenal_store::query_as(
        "SELECT id, source_path, package_type, sha256, sha1, md5, size_bytes, content_type, \
         storage_key FROM compat_lc_bundle_artifacts WHERE bundle_id = $1 ORDER BY position",
    )
    .bind(o.bundle_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    for f in &files {
        let path =
            super::create::bundle_file_path(&name, &version, &f.package_type, &f.source_path);
        let artifact_id = insert_artifact_row(
            &mut tx,
            o.repository_id,
            &path,
            &f.sha256,
            f.sha1.as_deref(),
            f.md5.as_deref(),
            f.size_bytes,
            f.content_type
                .as_deref()
                .unwrap_or("application/octet-stream"),
            &f.storage_key,
            o.created_by_id,
        )
        .await?;
        arsenal_store::query(
            "UPDATE compat_lc_bundle_artifacts SET bundle_artifact_id = $2 WHERE id = $1",
        )
        .bind(f.id)
        .bind(artifact_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    }
    insert_manifest(&mut tx, o, m).await?;
    tx.commit().await.map_err(db_err)?;
    Ok(Restored::Done)
}

/// Insert a version with its file rows and bundle-repository artifacts in one
/// transaction.
pub async fn insert_version(db: &StorePool, v: &NewVersion) -> Result<Inserted> {
    let mut tx = db.begin().await.map_err(db_err)?;
    let (status, manifest) = match &v.manifest {
        Some(m) => ("COMPLETED", Some(m)),
        None => ("DRAFT", None),
    };
    let bundle = arsenal_store::query(
        "INSERT INTO compat_lc_bundles (id, repository_key, project_key, name, version, tag, \
         source_type, sources, release_bundle_sha256, manifest, created_by, created_by_id, \
         created_millis, signing_key_name, status, draft) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
    )
    .bind(v.id)
    .bind(&v.repository_key)
    .bind(&v.project_key)
    .bind(&v.name)
    .bind(&v.version)
    .bind(&v.tag)
    .bind(&v.source_type)
    .bind(&v.sources)
    .bind(manifest.map(|m| &m.sha256))
    .bind(manifest.map(|m| &m.document))
    .bind(&v.created_by)
    .bind(v.created_by_id)
    .bind(v.created_millis)
    .bind(manifest.map(|m| &m.signing_key_name))
    .bind(status)
    .bind(v.draft)
    .execute(&mut *tx)
    .await;
    match bundle {
        Err(e) if is_unique_violation(&e) => return Ok(Inserted::Duplicate),
        r => r.map_err(db_err)?,
    };
    // A soft-deleted earlier version with the same coordinates may still own
    // the bundle-repository paths: replace those rows.
    let prefix = format!("{}/{}/", v.name, v.version);
    arsenal_store::query(
        "DELETE FROM artifacts WHERE repository_id = $1 AND starts_with(path, $2)",
    )
    .bind(v.repository_id)
    .bind(&prefix)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    insert_files(&mut tx, v.owner(), 0, &v.files).await?;
    if let Some(m) = manifest {
        insert_manifest(&mut tx, v.owner(), m).await?;
    }
    tx.commit().await.map_err(db_err)?;
    Ok(Inserted::Created)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::lifecycle::repo::{ensure_with, SystemRepo};
    use crate::models::repository::Repository;
    use serde_json::json;

    /// A source repository with files `a/x.txt` and `a/y.txt`, a project
    /// bundle repository and an existing user.
    struct Fixture {
        db: StorePool,
        suffix: String,
        src_key: String,
        src: Uuid,
        bundle: Repository,
        user: Uuid,
    }

    impl Fixture {
        async fn new() -> Option<Self> {
            let db = crate::testing::try_pool_with(2).await?;
            let suffix = Uuid::new_v4().simple().to_string();
            let src_key = format!("lc-src-{}", &suffix[..8]);
            let src: Uuid = arsenal_store::query_scalar(
                "INSERT INTO repositories (key, name, format, repo_type, storage_backend, storage_path) \
                 VALUES ($1, $1, 'generic', 'local', 'filesystem', '/tmp/ak-lc') RETURNING id",
            )
            .bind(&src_key)
            .fetch_one(&db)
            .await
            .unwrap();
            for path in ["a/x.txt", "a/y.txt"] {
                arsenal_store::query(
                    "INSERT INTO artifacts (repository_id, path, name, size_bytes, checksum_sha256, \
                     content_type, storage_key) VALUES ($1, $2, $2, 3, $3, 'text/plain', $2)",
                )
                .bind(src)
                .bind(path)
                .bind("b".repeat(64))
                .execute(&db)
                .await
                .unwrap();
            }
            let project = format!("b{}", &suffix[..8]);
            let bundle = ensure_with(
                &db,
                "filesystem",
                "/tmp/ak-lc",
                &SystemRepo::bundles(Some(&project)),
            )
            .await
            .unwrap();
            // uploaded_by is a FK to users: the nil user does not exist
            let user = arsenal_store::query_scalar("SELECT id FROM users LIMIT 1")
                .fetch_one(&db)
                .await
                .unwrap();
            Some(Self {
                db,
                suffix,
                src_key,
                src,
                bundle,
                user,
            })
        }

        async fn file(&self, path: &str) -> NewFile {
            NewFile {
                source: source_file(&self.db, &self.src_key, path)
                    .await
                    .unwrap()
                    .unwrap(),
                bundle_path: format!("rb/1/artifacts/generic/{path}"),
                bundle_storage_key: format!("k-{path}"),
                build_refs: json!([]),
            }
        }

        fn manifest(&self) -> NewManifest {
            NewManifest {
                path: "rb/1/release-bundle.json.evd".into(),
                storage_key: "k2".into(),
                sha256: format!("{:0>64}", self.suffix),
                sha1: "d".repeat(40),
                md5: "e".repeat(32),
                size: 2,
                document: json!({}),
                dsse: json!({"payload": ""}),
                signing_key_name: "k".into(),
            }
        }

        fn version(&self, files: Vec<NewFile>, manifest: Option<NewManifest>) -> NewVersion {
            NewVersion {
                id: Uuid::new_v4(),
                repository_id: self.bundle.id,
                repository_key: self.bundle.key.clone(),
                project_key: None,
                name: "rb".into(),
                version: "1".into(),
                tag: None,
                draft: manifest.is_none(),
                source_type: "artifacts".into(),
                sources: json!({}),
                created_by: "admin".into(),
                created_by_id: self.user,
                created_millis: 1,
                files,
                manifest,
            }
        }

        async fn bundle_paths(&self) -> Vec<String> {
            arsenal_store::query_scalar(
                "SELECT path FROM artifacts WHERE repository_id = $1 ORDER BY path",
            )
            .bind(self.bundle.id)
            .fetch_all(&self.db)
            .await
            .unwrap()
        }

        async fn cleanup(self, bundle_id: Uuid) {
            arsenal_store::query("DELETE FROM compat_lc_evidence WHERE bundle_id = $1")
                .bind(bundle_id)
                .execute(&self.db)
                .await
                .unwrap();
            arsenal_store::query("DELETE FROM compat_lc_bundles WHERE id = $1")
                .bind(bundle_id)
                .execute(&self.db)
                .await
                .unwrap();
            for id in [self.bundle.id, self.src] {
                arsenal_store::query("DELETE FROM repositories WHERE id = $1")
                    .bind(id)
                    .execute(&self.db)
                    .await
                    .unwrap();
            }
        }
    }

    #[tokio::test]
    async fn source_lookup_insert_and_duplicate() {
        let Some(fx) = Fixture::new().await else {
            return;
        };
        let db = &fx.db;
        let file = fx.file("a/x.txt").await;
        assert_eq!(file.source.package_type, "generic");
        assert_eq!(file.source.sha256, "b".repeat(64));
        assert!(source_file(db, &fx.src_key, "missing")
            .await
            .unwrap()
            .is_none());

        let version = fx.version(vec![file], Some(fx.manifest()));
        let key = &fx.bundle.key;
        assert!(!version_exists(db, key, "rb", "1").await.unwrap());
        assert_eq!(
            insert_version(db, &version).await.unwrap(),
            Inserted::Created
        );
        assert!(version_exists(db, key, "rb", "1").await.unwrap());
        let mut again = version.clone();
        again.id = Uuid::new_v4();
        assert_eq!(
            insert_version(db, &again).await.unwrap(),
            Inserted::Duplicate
        );
        assert_eq!(
            fx.bundle_paths().await,
            vec![
                "rb/1/artifacts/generic/a/x.txt",
                "rb/1/release-bundle.json.evd"
            ]
        );
        let dsse = signature(db, key, "rb", "1").await.unwrap();
        assert_eq!(dsse, Some(json!({"payload": ""})));
        assert!(signature(db, key, "rb", "2").await.unwrap().is_none());
        let finalized = finalize(db, version.owner(), &fx.manifest()).await.unwrap();
        assert_eq!(finalized, DraftChange::NotDraft);
        fx.cleanup(version.id).await;
    }

    #[tokio::test]
    async fn drafts_grow_then_finalize_once() {
        let Some(fx) = Fixture::new().await else {
            return;
        };
        let db = &fx.db;
        let x = fx.file("a/x.txt").await;
        let y = fx.file("a/y.txt").await;
        let version = fx.version(vec![x.clone()], None);
        assert_eq!(
            insert_version(db, &version).await.unwrap(),
            Inserted::Created
        );
        let (status, draft): (String, bool) =
            arsenal_store::query_as("SELECT status, draft FROM compat_lc_bundles WHERE id = $1")
                .bind(version.id)
                .fetch_one(db)
                .await
                .unwrap();
        assert_eq!((status.as_str(), draft), ("DRAFT", true));
        assert_eq!(
            fx.bundle_paths().await,
            vec!["rb/1/artifacts/generic/a/x.txt"]
        );
        assert!(signature(db, &fx.bundle.key, "rb", "1")
            .await
            .unwrap()
            .is_none());

        let o = version.owner();
        let added = add_files(db, o, &[x.clone(), y]).await.unwrap();
        assert_eq!(added, (DraftChange::Done, 1));
        let positions: Vec<i32> = arsenal_store::query_scalar(
            "SELECT position FROM compat_lc_bundle_artifacts WHERE bundle_id = $1 ORDER BY position",
        )
        .bind(version.id)
        .fetch_all(db)
        .await
        .unwrap();
        assert_eq!(positions, [0, 1]);
        assert_eq!(source_type(db, version.id).await.unwrap(), "artifacts");

        assert_eq!(
            finalize(db, o, &fx.manifest()).await.unwrap(),
            DraftChange::Done
        );
        let (status, draft): (String, bool) =
            arsenal_store::query_as("SELECT status, draft FROM compat_lc_bundles WHERE id = $1")
                .bind(version.id)
                .fetch_one(db)
                .await
                .unwrap();
        assert_eq!((status.as_str(), draft), ("COMPLETED", false));
        assert!(signature(db, &fx.bundle.key, "rb", "1")
            .await
            .unwrap()
            .is_some());
        assert_eq!(fx.bundle_paths().await.len(), 3);
        assert_eq!(
            add_files(db, o, &[x]).await.unwrap(),
            (DraftChange::NotDraft, 0)
        );
        assert_eq!(
            finalize(db, o, &fx.manifest()).await.unwrap(),
            DraftChange::NotDraft
        );
        fx.cleanup(version.id).await;
    }

    #[tokio::test]
    async fn delete_then_restore_rebuilds_the_bundle_rows() {
        let Some(fx) = Fixture::new().await else {
            return;
        };
        let db = &fx.db;
        let file = fx.file("a/x.txt").await;
        let version = fx.version(vec![file], Some(fx.manifest()));
        assert_eq!(
            insert_version(db, &version).await.unwrap(),
            Inserted::Created
        );
        let manifest = "rb/1/release-bundle.json.evd";
        assert!(delete_version(db, version.id, manifest, "admin")
            .await
            .unwrap());
        assert!(fx.bundle_paths().await.is_empty());
        assert!(signature(db, &fx.bundle.key, "rb", "1")
            .await
            .unwrap()
            .is_none());
        assert!(!version_exists(db, &fx.bundle.key, "rb", "1").await.unwrap());
        // a second delete finds nothing live
        assert!(!delete_version(db, version.id, manifest, "admin")
            .await
            .unwrap());
        let trash = deleted_versions(db, &fx.bundle.key, 10).await.unwrap();
        assert_eq!(trash.len(), 1);
        assert_eq!(trash[0].deleted_by, "admin");
        assert!(trash[0].deleted_millis > 0);

        let o = version.owner();
        assert_eq!(
            restore_version(db, o, &fx.manifest()).await.unwrap(),
            Restored::Done
        );
        assert_eq!(
            fx.bundle_paths().await,
            vec!["rb/1/artifacts/generic/a/x.txt", manifest]
        );
        assert!(deleted_versions(db, &fx.bundle.key, 10)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            restore_version(db, o, &fx.manifest()).await.unwrap(),
            Restored::Gone
        );
        fx.cleanup(version.id).await;
    }
}
