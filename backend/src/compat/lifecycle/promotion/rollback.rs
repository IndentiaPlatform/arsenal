//! Undoing a promotion (task 4.4, REQ-LIFECYCLE-018, 043).
//!
//! - `POST $PR/rollback/<n>/<v>?from_stage=<stage>` undoes the latest
//!   completed promotion into that stage: `400` without `from_stage` or when
//!   no such promotion is left.
//! - `DELETE $PR/records/<n>/<v>/<created_millis>` undoes that promotion
//!   (`204`).
//!
//! Undoing removes the files the promotion placed (their artifact rows are
//! soft-deleted, so they answer `404`), its promoted-file rows (the write
//! guard lets go of them) and its record. The version's `current_stage`
//! becomes the stage of its newest remaining completed promotion and it stays
//! `RELEASED` only while a completed promotion into the release stage is left.

use arsenal_store::{Graph, StorePool, Transaction};
use axum::{
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::authz;
use crate::compat::lifecycle::bundles::{model::decode_segment, query, read::ReadQuery};
use crate::compat::lifecycle::stages::RELEASE_STAGE;
use crate::error::AppError;

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// The `from_stage` query parameter, trimmed; `None` when missing or empty.
pub fn from_stage(query: Option<&str>) -> Option<String> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .find(|(k, _)| k == "from_stage")
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The completed promotions left after an undo, newest first, as
/// `(environment, status)`.
pub type Remaining = [(String, String)];

/// The version's stage and release status once the undone promotion is
/// gone: the newest remaining completed promotion's stage, and `RELEASED`
/// only while a completed promotion into the release stage is left.
pub fn after_undo(remaining: &Remaining) -> (Option<String>, &'static str) {
    let completed = || remaining.iter().filter(|(_, s)| s == "COMPLETED");
    let stage = completed().map(|(e, _)| e.clone()).next();
    let released = completed().any(|(e, _)| e.eq_ignore_ascii_case(RELEASE_STAGE));
    (stage, if released { "RELEASED" } else { "PRE_RELEASE" })
}

/// The `200` answer of a rollback.
pub fn rollback_body(v: &query::VersionRow, from: &str, to: Option<&str>) -> Value {
    json!({
        "repository_key": v.repository_key,
        "release_bundle_name": v.name,
        "release_bundle_version": v.version,
        "rollback_from_stage": from,
        "rollback_to_stage": to.unwrap_or(""),
    })
}

/// Remove promotion `promotion_id` of version `bundle_id`, its files and its
/// record, and recompute the version's stage. Answers the new stage.
async fn undo(
    tx: &mut Transaction<'_, Graph>,
    bundle_id: Uuid,
    promotion_id: Uuid,
) -> Result<Option<String>, AppError> {
    for sql in [
        // Only while the row still holds the promoted content: an upload
        // that rewrote the path in place since then is not deleted (review
        // 2026-12-06, finding 24).
        "UPDATE artifacts a SET is_deleted = true, updated_at = NOW() \
         FROM compat_lc_promoted_files f \
         WHERE f.promotion_id = $1 AND a.id = f.artifact_id AND a.is_deleted = false \
           AND a.checksum_sha256 = f.sha256",
        "DELETE FROM compat_lc_promoted_files WHERE promotion_id = $1",
        "DELETE FROM compat_lc_promotions WHERE id = $1",
    ] {
        arsenal_store::query(sql)
            .bind(promotion_id)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
    }
    let remaining: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT environment, status FROM compat_lc_promotions WHERE bundle_id = $1 \
         ORDER BY created_millis DESC",
    )
    .bind(bundle_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(db_err)?;
    let (stage, release_status) = after_undo(&remaining);
    arsenal_store::query(
        "UPDATE compat_lc_bundles SET current_stage = $2, release_status = $3 WHERE id = $1",
    )
    .bind(bundle_id)
    .bind(&stage)
    .bind(release_status)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(stage)
}

/// Which promotion of a version to undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The latest completed promotion into this stage (ignoring case).
    LatestInto(String),
    /// The promotion made at these millis.
    Millis(i64),
}

/// Undo the promotion `target` of version `bundle_id` in one transaction
/// (version row locked). `Ok(None)` when no such promotion exists.
pub async fn undo_promotion(
    db: &StorePool,
    bundle_id: Uuid,
    target: &Target,
) -> Result<Option<Option<String>>, AppError> {
    let mut tx = db.begin().await.map_err(db_err)?;
    let live: Option<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM compat_lc_bundles WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(bundle_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    if live.is_none() {
        return Ok(None);
    }
    let (stage, millis) = match target {
        Target::LatestInto(s) => (Some(s.as_str()), None),
        Target::Millis(m) => (None, Some(*m)),
    };
    let id: Option<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM compat_lc_promotions WHERE bundle_id = $1 \
         AND ($2::text IS NULL OR (lower(environment) = lower($2) AND status = 'COMPLETED')) \
         AND ($3::bigint IS NULL OR created_millis = $3) \
         ORDER BY created_millis DESC, created_at DESC LIMIT 1",
    )
    .bind(bundle_id)
    .bind(stage)
    .bind(millis)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some(id) = id else { return Ok(None) };
    let stage = undo(&mut tx, bundle_id, id).await?;
    tx.commit().await.map_err(db_err)?;
    Ok(Some(stage))
}

/// The live version `name`/`version`, once `user` may change the bundle
/// repository and remove the files its promotions placed (a rollback
/// soft-deletes them).
async fn undoable_version(
    state: &SharedState,
    user: &AuthExtension,
    q: &ReadQuery,
    name: &str,
    version: &str,
) -> Result<query::VersionRow, ArtifactoryError> {
    authz::require_bundles(state, user, q.project.as_deref(), "write").await?;
    let row = live_version(state, q, name, version).await?;
    let placed = authz::promoted_repo_ids(state, row.id, None).await?;
    authz::require(state, user, &[], &placed, "delete").await?;
    Ok(row)
}

async fn live_version(
    state: &SharedState,
    q: &ReadQuery,
    name: &str,
    version: &str,
) -> Result<query::VersionRow, ArtifactoryError> {
    let repo_key = q.repo_key();
    query::version(&state.db, &repo_key, name, version)
        .await?
        .ok_or_else(|| {
            ArtifactoryError::not_found(format!(
                "Release bundle {name}/{version} not found in {repo_key}"
            ))
        })
}

/// `POST $PR/rollback/<n>/<v>?from_stage=<stage>[&project=]`.
pub async fn rollback(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let version = decode_segment(&version);
    let answer = async {
        let from = from_stage(uri.query())
            .ok_or_else(|| ArtifactoryError::bad_request("from_stage is required"))?;
        let row = undoable_version(&state, &user, &q, &name, &version).await?;
        let to = undo_promotion(&state.db, row.id, &Target::LatestInto(from.clone()))
            .await?
            .ok_or_else(|| {
                ArtifactoryError::bad_request(format!(
                    "Release bundle {name}/{version} has no promotion to roll back from stage '{from}'"
                ))
            })?;
        Ok::<_, ArtifactoryError>(rollback_body(&row, &from, to.as_deref()))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `DELETE $PR/records/<n>/<v>/<created_millis>[?project=]`.
pub async fn delete_record(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version, millis)): Path<(String, String, String)>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let version = decode_segment(&version);
    let answer = async {
        let row = undoable_version(&state, &user, &q, &name, &version).await?;
        let not_found = || {
            ArtifactoryError::not_found(format!(
                "Promotion record {millis} of {name}/{version} not found"
            ))
        };
        let m: i64 = millis.parse().map_err(|_| not_found())?;
        undo_promotion(&state.db, row.id, &Target::Millis(m))
            .await?
            .ok_or_else(not_found)
    }
    .await;
    match answer {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn rem(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        rows.iter()
            .map(|(e, s)| (e.to_string(), s.to_string()))
            .collect()
    }

    #[test]
    fn from_stage_is_required_and_trimmed() {
        assert_eq!(
            from_stage(Some("async=false&from_stage=PROD")).as_deref(),
            Some("PROD")
        );
        assert_eq!(
            from_stage(Some("from_stage=%20QA%20")).as_deref(),
            Some("QA")
        );
        assert_eq!(from_stage(Some("async=false")), None);
        assert_eq!(from_stage(Some("from_stage=")), None);
        assert_eq!(from_stage(None), None);
    }

    #[test]
    fn after_undo_follows_the_newest_completed_promotion() {
        assert_eq!(after_undo(&[]), (None, "PRE_RELEASE"));
        assert_eq!(
            after_undo(&rem(&[("QA", "COMPLETED"), ("DEV", "MOVED")])),
            (Some("QA".into()), "PRE_RELEASE")
        );
        assert_eq!(
            after_undo(&rem(&[("QA", "MOVED"), ("prod", "COMPLETED")])),
            (Some("prod".into()), "RELEASED")
        );
        assert_eq!(
            after_undo(&rem(&[("PROD", "MOVED")])),
            (None, "PRE_RELEASE")
        );
    }

    #[test]
    fn rollback_body_names_both_stages() {
        let v = query::VersionRow {
            id: Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "n".into(),
            version: "1".into(),
            status: "COMPLETED".into(),
            release_status: "PRE_RELEASE".into(),
            current_stage: None,
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: 0,
        };
        let b = rollback_body(&v, "PROD", Some("QA"));
        assert_eq!(b["rollback_from_stage"], "PROD");
        assert_eq!(b["rollback_to_stage"], "QA");
        assert_eq!(rollback_body(&v, "PROD", None)["rollback_to_stage"], "");
    }

    /// DB-backed: undoing on an unknown version finds nothing.
    #[tokio::test]
    async fn undo_on_unknown_version_is_none() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        for t in [Target::LatestInto("PROD".into()), Target::Millis(1)] {
            assert!(undo_promotion(&db, Uuid::nil(), &t)
                .await
                .unwrap()
                .is_none());
        }
    }
}
