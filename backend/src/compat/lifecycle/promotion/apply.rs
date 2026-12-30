//! Placing a promotion (task 4.2, REQ-LIFECYCLE-016, 028, 038, 039).
//!
//! Each file of the version is copied to `<target>/<source path>` in every
//! target repository of its package type, as a native artifact row (plus a
//! native `promotion_history` row), and recorded in `compat_lc_promotions` /
//! `compat_lc_promoted_files`.
//!
//! - A live file with a different checksum at a target path refuses the whole
//!   promotion with `409` and changes nothing (REQ-LIFECYCLE-038). The same
//!   checksum is kept as it is (recorded without an artifact id, so a later
//!   rollback leaves it alone).
//! - `operation=move` removes the files the previous promotion placed and
//!   marks that record `MOVED` (REQ-LIFECYCLE-028).
//! - The version's `current_stage` becomes the stage; the release stage
//!   (`PROD`) also makes it `RELEASED`.

use std::collections::HashMap;

use arsenal_store::{Graph, StorePool, Transaction};
use serde_json::{json, Value};
use uuid::Uuid;

use super::plan::Plan;
use crate::compat::lifecycle::bundles::{create::iso, query::VersionRow, store};
use crate::error::{AppError, Result};
use crate::storage::StorageLocation;

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// The `operation` of a promotion: the body's, else the `operation` query
/// parameter, else `copy`. Anything but `move` is a copy.
pub fn operation(body: Option<&str>, query: Option<&str>) -> &'static str {
    let from_query = query.and_then(|q| {
        url::form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == "operation")
            .map(|(_, v)| v.into_owned())
    });
    match body.map(str::to_string).or(from_query).as_deref() {
        Some(o) if o.eq_ignore_ascii_case("move") => "move",
        _ => "copy",
    }
}

/// One stored file of the version.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct BundleFile {
    pub source_path: String,
    pub sha256: String,
    pub sha1: Option<String>,
    pub md5: Option<String>,
    pub size_bytes: i64,
    pub storage_key: String,
    pub content_type: Option<String>,
    pub package_type: String,
}

/// Where a file goes: target repository key and the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement<'a> {
    pub repository_key: String,
    pub file: &'a BundleFile,
}

impl Placement<'_> {
    /// The path inside the target repository (the source path).
    pub fn path(&self) -> &str {
        self.file.source_path.trim_start_matches('/')
    }
}

/// Every file into every target of its package type, in plan order.
pub fn placements<'a>(plan: &Plan, files: &'a [BundleFile]) -> Vec<Placement<'a>> {
    let mut out = Vec::new();
    for g in &plan.groups {
        for key in &g.repository_keys {
            for f in files
                .iter()
                .filter(|f| f.package_type.eq_ignore_ascii_case(&g.package_type))
            {
                out.push(Placement {
                    repository_key: key.clone(),
                    file: f,
                });
            }
        }
    }
    out
}

/// What is already at a target path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Existing {
    /// Nothing (or only deleted rows, which are cleared first): copy.
    Free,
    /// The same file: keep it.
    Same,
    /// A different file: refuse the promotion.
    Conflict,
}

/// Classify the live row at a target path given its sha256 (`None` = none).
pub fn existing(live_sha256: Option<&str>, sha256: &str) -> Existing {
    match live_sha256.map(str::trim) {
        None => Existing::Free,
        Some(s) if s.eq_ignore_ascii_case(sha256) => Existing::Same,
        Some(_) => Existing::Conflict,
    }
}

/// The message of a `409` for `repo/path`.
pub fn conflict_message(repo: &str, path: &str) -> String {
    format!("Promotion failed: the target '{repo}/{path}' already exists with a different checksum")
}

/// A target repository with its storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetRepo {
    pub id: Uuid,
    pub storage: StorageLocation,
}

/// The stored files of version `bundle_id`.
pub async fn bundle_files(db: &StorePool, bundle_id: Uuid) -> Result<Vec<BundleFile>> {
    arsenal_store::query_as(
        "SELECT source_path, sha256, sha1, md5, size_bytes, storage_key, content_type, \
         package_type FROM compat_lc_bundle_artifacts WHERE bundle_id = $1 \
         ORDER BY position, source_repository_key, source_path",
    )
    .bind(bundle_id)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The repositories named `keys` with their storage.
pub async fn repositories(db: &StorePool, keys: &[String]) -> Result<HashMap<String, TargetRepo>> {
    let rows: Vec<(Uuid, String, String, String)> = arsenal_store::query_as(
        "SELECT id, key, storage_backend, storage_path FROM repositories WHERE key = ANY($1)",
    )
    .bind(keys)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .map(|(id, key, backend, path)| {
            (
                key,
                TargetRepo {
                    id,
                    storage: StorageLocation { backend, path },
                },
            )
        })
        .collect())
}

/// The sha256 of the live file at `repository_id`/`path`, if any.
pub async fn live_sha256(
    db: impl arsenal_store::GraphExecutor<'_>,
    repository_id: Uuid,
    path: &str,
) -> Result<Option<String>> {
    arsenal_store::query_scalar(
        "SELECT checksum_sha256 FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// A placement resolved against its repository, with the storage key of the
/// copy (`None` when the same file is already there).
#[derive(Debug, Clone)]
pub struct Resolved<'a> {
    pub placement: Placement<'a>,
    pub repo: TargetRepo,
    pub copy_key: Option<String>,
}

/// The new promotion record.
#[derive(Debug, Clone)]
pub struct NewPromotion<'a> {
    pub bundle_id: Uuid,
    pub bundle_repository_id: Uuid,
    pub plan: &'a Plan,
    pub operation: &'static str,
    pub created_by: &'a str,
    pub created_by_id: Uuid,
    pub created_millis: i64,
}

/// Outcome of [`apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    Done {
        source_environment: Option<String>,
    },
    /// The version is not live any more.
    Gone,
    /// A target path holds a different file (`repo`, `path`).
    Conflict(String, String),
}

/// Remove the files the latest completed promotion of `bundle_id` placed and
/// mark it `MOVED`.
async fn move_previous(tx: &mut Transaction<'_, Graph>, bundle_id: Uuid) -> Result<()> {
    let prev: Option<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM compat_lc_promotions WHERE bundle_id = $1 AND status = 'COMPLETED' \
         ORDER BY created_millis DESC LIMIT 1",
    )
    .bind(bundle_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?;
    let Some(prev) = prev else { return Ok(()) };
    for sql in [
        // Only while the row still holds the promoted content: an upload
        // that rewrote the path in place since then is not deleted (review
        // 2026-12-06, finding 24).
        "UPDATE artifacts a SET is_deleted = true, updated_at = NOW() \
         FROM compat_lc_promoted_files f \
         WHERE f.promotion_id = $1 AND a.id = f.artifact_id AND a.is_deleted = false \
           AND a.checksum_sha256 = f.sha256",
        "DELETE FROM compat_lc_promoted_files WHERE promotion_id = $1",
        "UPDATE compat_lc_promotions SET status = 'MOVED' WHERE id = $1",
    ] {
        arsenal_store::query(sql)
            .bind(prev)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
    }
    Ok(())
}

/// Place one resolved file: a new artifact row (deleted rows at the path are
/// cleared first) with its `promotion_history`, and the promoted-file row.
async fn place(
    tx: &mut Transaction<'_, Graph>,
    p: &NewPromotion<'_>,
    promotion_id: Uuid,
    r: &Resolved<'_>,
) -> Result<()> {
    let f = r.placement.file;
    let path = r.placement.path();
    let artifact_id = match &r.copy_key {
        None => None,
        Some(key) => {
            arsenal_store::query(
                "DELETE FROM artifacts WHERE repository_id = $1 AND path = $2 AND is_deleted = true",
            )
            .bind(r.repo.id)
            .bind(path)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
            let id = store::insert_artifact_row(
                tx,
                r.repo.id,
                path,
                &f.sha256,
                f.sha1.as_deref(),
                f.md5.as_deref(),
                f.size_bytes,
                f.content_type
                    .as_deref()
                    .unwrap_or("application/octet-stream"),
                key,
                p.created_by_id,
            )
            .await?;
            arsenal_store::query(
                "INSERT INTO promotion_history (artifact_id, source_repo_id, target_repo_id, \
                 promoted_by, notes) VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(id)
            .bind(p.bundle_repository_id)
            .bind(r.repo.id)
            .bind(p.created_by_id)
            .bind(format!("release bundle promotion to {}", p.plan.stage))
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
            Some(id)
        }
    };
    arsenal_store::query(
        "INSERT INTO compat_lc_promoted_files (promotion_id, repository_id, repository_key, \
         path, sha256, artifact_id) VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(promotion_id)
    .bind(r.repo.id)
    .bind(&r.placement.repository_key)
    .bind(path)
    .bind(&f.sha256)
    .bind(artifact_id)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

fn is_unique_violation(e: &AppError) -> bool {
    matches!(e, AppError::Database(m) if m.contains("23505") || m.contains("duplicate key"))
}

/// Record the promotion and place its files in one transaction.
pub async fn apply(
    db: &StorePool,
    p: &NewPromotion<'_>,
    files: &[Resolved<'_>],
) -> Result<Applied> {
    let mut tx = db.begin().await.map_err(db_err)?;
    let stage: Option<Option<String>> = arsenal_store::query_scalar(
        "SELECT current_stage FROM compat_lc_bundles \
         WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(p.bundle_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some(source_environment) = stage else {
        return Ok(Applied::Gone);
    };
    for r in files {
        let live = live_sha256(&mut *tx, r.repo.id, r.placement.path()).await?;
        if existing(live.as_deref(), &r.placement.file.sha256) == Existing::Conflict {
            return Ok(Applied::Conflict(
                r.placement.repository_key.clone(),
                r.placement.path().to_string(),
            ));
        }
    }
    if p.operation == "move" {
        move_previous(&mut tx, p.bundle_id).await?;
    }
    let promotion_id: Uuid = arsenal_store::query_scalar(
        "INSERT INTO compat_lc_promotions (bundle_id, environment, source_environment, \
         operation, status, included_repository_keys, excluded_repository_keys, created_by, \
         created_millis) VALUES ($1, $2, $3, $4, 'COMPLETED', $5, $6, $7, $8) RETURNING id",
    )
    .bind(p.bundle_id)
    .bind(&p.plan.stage)
    .bind(&source_environment)
    .bind(p.operation)
    .bind(&p.plan.included)
    .bind(&p.plan.excluded)
    .bind(p.created_by)
    .bind(p.created_millis)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    for r in files {
        if let Err(e) = place(&mut tx, p, promotion_id, r).await {
            if is_unique_violation(&e) {
                return Ok(Applied::Conflict(
                    r.placement.repository_key.clone(),
                    r.placement.path().to_string(),
                ));
            }
            return Err(e);
        }
    }
    arsenal_store::query(
        "UPDATE compat_lc_bundles SET current_stage = $2, \
         release_status = CASE WHEN $3 THEN 'RELEASED' ELSE release_status END WHERE id = $1",
    )
    .bind(p.bundle_id)
    .bind(&p.plan.stage)
    .bind(p.plan.release)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Applied::Done { source_environment })
}

/// The `201` answer of a promotion.
pub fn promoted_body(
    v: &VersionRow,
    plan: &Plan,
    source_environment: Option<&str>,
    created_by: &str,
    millis: i64,
) -> Value {
    json!({
        "status": "COMPLETED",
        "repository_key": v.repository_key,
        "release_bundle_name": v.name,
        "release_bundle_version": v.version,
        "environment": plan.stage,
        "stage": plan.stage,
        "source_environment": source_environment,
        "included_repository_keys": plan.included,
        "excluded_repository_keys": plan.excluded,
        "created_by": created_by,
        "created": iso(millis),
        "created_millis": millis,
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::super::plan::Group;
    use super::*;

    fn file(path: &str, t: &str) -> BundleFile {
        BundleFile {
            source_path: path.into(),
            sha256: "aa".into(),
            sha1: None,
            md5: None,
            size_bytes: 1,
            storage_key: "k".into(),
            content_type: None,
            package_type: t.into(),
        }
    }

    fn plan() -> Plan {
        Plan {
            stage: "PROD".into(),
            groups: vec![
                Group {
                    package_type: "generic".into(),
                    repository_keys: vec!["a".into(), "b".into()],
                },
                Group {
                    package_type: "npm".into(),
                    repository_keys: vec![],
                },
            ],
            included: vec!["a".into(), "b".into()],
            excluded: vec!["c".into()],
            missing_targets: true,
            release: true,
        }
    }

    #[test]
    fn operation_comes_from_body_then_query() {
        assert_eq!(operation(None, None), "copy");
        assert_eq!(operation(Some("move"), None), "move");
        assert_eq!(operation(None, Some("async=false&operation=move")), "move");
        assert_eq!(operation(Some("copy"), Some("operation=move")), "copy");
        assert_eq!(operation(None, Some("operation=MOVE")), "move");
    }

    #[test]
    fn placements_follow_groups_and_types() {
        let files = vec![file("/x/a.txt", "generic"), file("p.tgz", "npm")];
        let p = plan();
        let got: Vec<(String, String)> = placements(&p, &files)
            .iter()
            .map(|x| (x.repository_key.clone(), x.path().to_string()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("a".to_string(), "x/a.txt".to_string()),
                ("b".to_string(), "x/a.txt".to_string()),
            ]
        );
    }

    #[test]
    fn existing_files_are_classified_by_checksum() {
        assert_eq!(existing(None, "aa"), Existing::Free);
        assert_eq!(existing(Some("AA "), "aa"), Existing::Same);
        assert_eq!(existing(Some("bb"), "aa"), Existing::Conflict);
        assert!(conflict_message("r", "a/b").contains("'r/a/b'"));
    }

    #[test]
    fn promoted_body_names_stage_keys_and_times() {
        let v = VersionRow {
            id: Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "n".into(),
            version: "1".into(),
            status: "COMPLETED".into(),
            release_status: "RELEASED".into(),
            current_stage: None,
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: 0,
        };
        let b = promoted_body(&v, &plan(), Some("DEV"), "admin", 2_000);
        assert_eq!(b["stage"], "PROD");
        assert_eq!(b["environment"], "PROD");
        assert_eq!(b["source_environment"], "DEV");
        assert_eq!(b["included_repository_keys"], json!(["a", "b"]));
        assert_eq!(b["excluded_repository_keys"], json!(["c"]));
        assert_eq!(b["created_millis"], 2_000);
        assert_eq!(b["created"], "1970-01-01T00:00:02.000Z");
    }

    #[test]
    fn unique_violations_are_recognised() {
        assert!(is_unique_violation(&AppError::Database(
            "duplicate key value violates unique constraint".into()
        )));
        assert!(!is_unique_violation(&AppError::Database("boom".into())));
    }

    /// DB-backed: lookups answer nothing for unknown repositories and paths.
    #[tokio::test]
    async fn lookups_on_unknown_rows_are_empty() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        assert!(repositories(&db, &["no-such-repo-xyz".to_string()])
            .await
            .unwrap()
            .is_empty());
        assert!(live_sha256(&db, Uuid::nil(), "a/b")
            .await
            .unwrap()
            .is_none());
        assert!(bundle_files(&db, Uuid::nil()).await.unwrap().is_empty());
    }
}
