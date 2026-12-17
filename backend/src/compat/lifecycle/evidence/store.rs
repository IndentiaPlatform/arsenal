//! `compat_lc_evidence` reads and writes of the evidence API (task 5.2).
//!
//! Evidence of a deleted bundle version is never answered (deleting a version
//! also drops its rows, REQ-LIFECYCLE-037).

use arsenal_store::StorePool;
use serde_json::Value;
use uuid::Uuid;

use super::model::{EvidenceRow, SubjectFilter};
use crate::compat::lifecycle::bundles::sign;
use crate::error::{AppError, Result};

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// The evidence columns joined with the owning version, live rows only.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT e.id, e.subject_repository_key, e.subject_path, e.subject_sha256, \
     e.name, e.predicate_type, e.selector, e.created_by, e.created_at, \
     b.name AS bundle_name, b.version AS bundle_version \
     FROM compat_lc_evidence e LEFT JOIN compat_lc_bundles b ON b.id = e.bundle_id \
     WHERE (e.bundle_id IS NULL OR b.deleted_at IS NULL) ",
            $rest
        )
    };
}

/// The evidence of subject `repo`/`path`, oldest first.
pub async fn by_subject(db: &StorePool, repo: &str, path: &str) -> Result<Vec<EvidenceRow>> {
    arsenal_store::query_as(select!(
        "AND e.subject_repository_key = $1 AND e.subject_path = $2 \
         ORDER BY e.created_at, e.id"
    ))
    .bind(repo)
    .bind(path)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The evidence of repository `repo` matching `filter`, oldest first.
pub async fn search(
    db: &StorePool,
    repo: &str,
    filter: &SubjectFilter,
) -> Result<Vec<EvidenceRow>> {
    let (exact, under) = match filter {
        SubjectFilter::Exact(p) => (Some(p.as_str()), None),
        SubjectFilter::Under(p) => (None, Some(p.as_str())),
        SubjectFilter::All => (None, None),
    };
    arsenal_store::query_as(select!(
        "AND e.subject_repository_key = $1 \
         AND ($2::text IS NULL OR e.subject_path = $2) \
         AND ($3::text IS NULL OR e.subject_path LIKE $3 ESCAPE '\\') \
         ORDER BY e.created_at, e.id"
    ))
    .bind(repo)
    .bind(exact)
    .bind(under)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The evidence `id`.
pub async fn by_id(db: &StorePool, id: &str) -> Result<Option<EvidenceRow>> {
    arsenal_store::query_as(select!("AND e.id = $1"))
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(db_err)
}

/// Delete the evidence `name` of subject `repo`/`path`; whether there was one.
pub async fn delete(db: &StorePool, repo: &str, path: &str, name: &str) -> Result<bool> {
    let done = arsenal_store::query(
        "DELETE FROM compat_lc_evidence \
         WHERE subject_repository_key = $1 AND subject_path = $2 AND name = $3",
    )
    .bind(repo)
    .bind(path)
    .bind(name)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(done.rows_affected() > 0)
}

/// The manifest (creation evidence) of version `bundle_id`: its repository,
/// path and sha256.
pub async fn manifest(db: &StorePool, bundle_id: Uuid) -> Result<Option<(String, String, String)>> {
    arsenal_store::query_as(
        "SELECT subject_repository_key, subject_path, id FROM compat_lc_evidence \
         WHERE bundle_id = $1 AND selector = $2 LIMIT 1",
    )
    .bind(bundle_id)
    .bind(sign::EVIDENCE_SELECTOR)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// A new system evidence entry of a bundle version.
#[derive(Debug, Clone)]
pub struct NewEvidence<'a> {
    pub id: &'a str,
    pub repository_key: &'a str,
    pub subject_path: &'a str,
    pub subject_sha256: &'a str,
    pub name: &'a str,
    pub predicate_type: &'a str,
    pub predicate: &'a Value,
    pub dsse: &'a Value,
    pub bundle_id: Uuid,
    pub selector: &'a str,
    pub created_by: &'a str,
}

/// Record `e` while its version is live; whether it was written.
pub async fn insert(db: &StorePool, e: &NewEvidence<'_>) -> Result<bool> {
    let done = arsenal_store::query(
        "INSERT INTO compat_lc_evidence (id, subject_repository_key, subject_path, \
         subject_sha256, name, predicate_type, predicate, dsse, bundle_id, selector, created_by) \
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11 WHERE EXISTS \
         (SELECT 1 FROM compat_lc_bundles WHERE id = $9 AND deleted_at IS NULL) \
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(e.id)
    .bind(e.repository_key)
    .bind(e.subject_path)
    .bind(e.subject_sha256)
    .bind(e.name)
    .bind(e.predicate_type)
    .bind(e.predicate)
    .bind(e.dsse)
    .bind(e.bundle_id)
    .bind(e.selector)
    .bind(e.created_by)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(done.rows_affected() > 0)
}

/// The `(predicate_type, predicate)` of evidence `selector` of live version
/// `bundle_id` (`release-bundle` is its creation evidence).
pub async fn by_selector(
    db: &StorePool,
    bundle_id: Uuid,
    selector: &str,
) -> Result<Option<(String, Value)>> {
    arsenal_store::query_as(
        "SELECT e.predicate_type, e.predicate FROM compat_lc_evidence e \
         JOIN compat_lc_bundles b ON b.id = e.bundle_id \
         WHERE e.bundle_id = $1 AND e.selector = $2 AND b.deleted_at IS NULL \
         ORDER BY e.created_at DESC LIMIT 1",
    )
    .bind(bundle_id)
    .bind(selector)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}
