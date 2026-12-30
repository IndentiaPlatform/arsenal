//! Evidence API, `/evidence/api/v1/..` (task 5.2, REQ-LIFECYCLE-029, 031,
//! 037).
//!
//! - Each promotion attaches signed system evidence
//!   ([`model::PROMOTION_PREDICATE_TYPE`], `promotion-<millis>.json`) to the
//!   version's manifest `<bundle repo>/<n>/<v>/release-bundle.json.evd`
//!   ([`record_promotion`], synchronous).
//! - `GET subject/<repo>/<path>` lists a subject's evidence (`[]` when none),
//!   `GET evidence-by-id/<id>` answers one (`404` when unknown), `GET
//!   evidence-search?repository_key=&path=&name=` searches a repository
//!   (`400` without `repository_key`).
//! - `DELETE evidence/<repo>/<path>/<name>` deletes one (admins; a selector
//!   of another form is `400`).
//! - `POST evidence/prepare` answers the unsigned in-toto payload a client
//!   signs before deploying evidence on a file (task 5.3, REQ-LIFECYCLE-030).
//! - Every route takes tokens only ([`BearerOnly`]): Basic is `401`.

pub mod bundle;
pub mod model;
pub mod store;

use std::collections::HashMap;

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use sha2::Digest;

use self::model::{PromotionFacts, PROMOTION_PREDICATE_TYPE};
use super::auth::BearerOnly;
use super::bundles::{create::iso, query::VersionRow, sign};
use super::error::EvidenceError;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::error::{AppError, Result};

/// Prefix of the evidence API.
pub const PREFIX: &str = "/evidence/api/v1";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{PREFIX}/subject/{{*path}}"), get(by_subject))
        .route(&format!("{PREFIX}/evidence-by-id/{{id}}"), get(by_id))
        .route(&format!("{PREFIX}/evidence-search"), get(search))
        .route(&format!("{PREFIX}/evidence/prepare"), post(prepare))
        .route(&format!("{PREFIX}/evidence/{{*selector}}"), delete(remove))
        .merge(bundle::routes())
}

type Answer = std::result::Result<Response, EvidenceError>;

/// The rows of `rows` whose subject repository `user` may read: evidence
/// names subject paths, bundles and predicates of its repository, so it is
/// read under that repository's native read rule (review 2026-12-06,
/// finding 10).
async fn readable(
    state: &SharedState,
    user: &AuthExtension,
    rows: Vec<model::EvidenceRow>,
) -> std::result::Result<Vec<model::EvidenceRow>, EvidenceError> {
    let mut keys: Vec<String> = rows
        .iter()
        .map(|r| r.subject_repository_key.clone())
        .collect();
    keys.sort();
    keys.dedup();
    let ok = may_read_keys(state, user, &keys).await?;
    Ok(rows
        .into_iter()
        .filter(|r| ok.contains(&r.subject_repository_key))
        .collect())
}

async fn may_read_keys(
    state: &SharedState,
    user: &AuthExtension,
    keys: &[String],
) -> std::result::Result<std::collections::BTreeSet<String>, EvidenceError> {
    if keys.is_empty() {
        return Ok(Default::default());
    }
    super::authz::readable_keys(state, user, keys)
        .await
        .map_err(|_| EvidenceError::from(AppError::Internal("repository lookup failed".into())))
}

async fn by_subject(
    State(state): State<SharedState>,
    BearerOnly { 0: user, .. }: BearerOnly,
    Path(path): Path<String>,
) -> Answer {
    let rows = match model::split_repo_path(&path) {
        Some((repo, path)) => store::by_subject(&state.db, &repo, &path).await?,
        None => Vec::new(),
    };
    let rows = readable(&state, &user, rows).await?;
    Ok(Json(model::list_body(&rows)).into_response())
}

async fn by_id(
    State(state): State<SharedState>,
    BearerOnly { 0: user, .. }: BearerOnly,
    Path(id): Path<String>,
) -> Answer {
    let not_found = || EvidenceError::not_found(format!("Evidence {id} not found"));
    let row = store::by_id(&state.db, &id).await?.ok_or_else(not_found)?;
    let row = readable(&state, &user, vec![row])
        .await?
        .pop()
        .ok_or_else(not_found)?;
    Ok(Json(row.entry()).into_response())
}

async fn search(
    State(state): State<SharedState>,
    BearerOnly { 0: user, .. }: BearerOnly,
    Query(q): Query<HashMap<String, String>>,
) -> Answer {
    let repo = q
        .get("repository_key")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| EvidenceError::bad_request("repository_key is required"))?;
    let filter = model::subject_filter(
        q.get("path").map(String::as_str),
        q.get("name").map(String::as_str),
    );
    let rows = store::search(&state.db, repo, &filter).await?;
    let rows = readable(&state, &user, rows).await?;
    Ok(Json(model::list_body(&rows)).into_response())
}

async fn remove(
    State(state): State<SharedState>,
    BearerOnly { 0: user, .. }: BearerOnly,
    Path(selector): Path<String>,
) -> Answer {
    let (repo, path, name) = model::parse_selector(&selector).ok_or_else(|| {
        EvidenceError::bad_request(format!(
            "Invalid evidence selector '{selector}', expected <repository>/<path>/<name>"
        ))
    })?;
    if !user.is_admin {
        return Err(EvidenceError::new(
            StatusCode::FORBIDDEN,
            "Deleting evidence requires an admin",
        ));
    }
    if store::delete(&state.db, &repo, &path, &name).await? {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(EvidenceError::not_found(format!(
            "Evidence {repo}/{path}/{name} not found"
        )))
    }
}

async fn prepare(
    State(state): State<SharedState>,
    BearerOnly { 0: user, .. }: BearerOnly,
    body: axum::body::Bytes,
) -> Answer {
    let body: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|_| EvidenceError::bad_request("Failed to parse the sent JSON"))?;
    let req = model::parse_prepare(&body).map_err(EvidenceError::bad_request)?;
    let missing =
        || EvidenceError::not_found(format!("Subject {}/{} not found", req.repo, req.path));
    if !may_read_keys(&state, &user, std::slice::from_ref(&req.repo))
        .await?
        .contains(&req.repo)
    {
        return Err(missing());
    }
    let file = super::bundles::store::source_file(&state.db, &req.repo, &req.path)
        .await?
        .ok_or_else(missing)?;
    let now = chrono::Utc::now().timestamp_millis();
    Ok(Json(model::prepare_body(
        &req,
        &file.sha256,
        &user.username,
        &iso(now),
    ))
    .into_response())
}

/// Attach the signed promotion evidence of `facts` to version `row`'s
/// manifest. Answers whether it was written (not when the version has no
/// manifest or is gone).
pub async fn record_promotion(
    state: &SharedState,
    row: &VersionRow,
    facts: &PromotionFacts<'_>,
) -> Result<bool> {
    let Some((repo, subject_path, subject_sha)) = store::manifest(&state.db, row.id).await? else {
        return Ok(false);
    };
    let predicate = model::promotion_predicate(facts);
    let statement = model::single_subject_statement(
        &repo,
        &subject_path,
        &subject_sha,
        PROMOTION_PREDICATE_TYPE,
        &predicate,
        facts.created_by,
        &iso(facts.millis),
    );
    let dsse = sign::sign_statement(&state.db, &state.config.jwt_secret, &statement).await?;
    let bytes = serde_json::to_vec(&dsse).map_err(|e| AppError::Internal(e.to_string()))?;
    let id = hex::encode(sha2::Sha256::digest(&bytes));
    let name = model::promotion_name(facts.millis);
    let selector = name.trim_end_matches(".json").to_string();
    store::insert(
        &state.db,
        &store::NewEvidence {
            id: &id,
            repository_key: &repo,
            subject_path: &subject_path,
            subject_sha256: &subject_sha,
            name: &name,
            predicate_type: PROMOTION_PREDICATE_TYPE,
            predicate: &predicate,
            dsse: &dsse,
            bundle_id: row.id,
            selector: &selector,
            created_by: facts.created_by,
        },
    )
    .await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::model::{SubjectFilter, PROMOTION_PREDICATE_TYPE};
    use super::store::{self, NewEvidence};
    use serde_json::json;
    use uuid::Uuid;

    /// DB-backed: system evidence of a live version is listed by subject, id
    /// and search, deleted by selector, and hidden once the version is gone.
    #[tokio::test]
    async fn evidence_round_trip() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let repo = format!("ev-{}", Uuid::new_v4().simple());
        let bundle: Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_lc_bundles (repository_key, name, version, created_by, \
             created_millis) VALUES ($1, 'rb', '1', 'admin', 1) RETURNING id",
        )
        .bind(&repo)
        .fetch_one(&db)
        .await
        .unwrap();
        let subject = "rb/1/release-bundle.json.evd";
        let id = format!("{:0>64}", Uuid::new_v4().simple());
        let e = NewEvidence {
            id: &id,
            repository_key: &repo,
            subject_path: subject,
            subject_sha256: "ab",
            name: "promotion-1.json",
            predicate_type: PROMOTION_PREDICATE_TYPE,
            predicate: &json!({"stage": "PROD"}),
            dsse: &json!({}),
            bundle_id: bundle,
            selector: "promotion-1",
            created_by: "admin",
        };
        assert!(store::insert(&db, &e).await.unwrap());
        assert!(!store::insert(&db, &e).await.unwrap(), "same id twice");
        let listed = store::by_subject(&db, &repo, subject).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].bundle_name.as_deref(), Some("rb"));
        let one = store::by_id(&db, &id).await.unwrap().unwrap();
        assert_eq!(one.entry()["subject"]["version"], "1");
        for f in [
            SubjectFilter::Exact(subject.into()),
            SubjectFilter::Under("rb/%".into()),
            SubjectFilter::All,
        ] {
            assert_eq!(store::search(&db, &repo, &f).await.unwrap().len(), 1);
        }
        let none = SubjectFilter::Under("other/%".into());
        assert!(store::search(&db, &repo, &none).await.unwrap().is_empty());
        assert!(store::manifest(&db, bundle).await.unwrap().is_none());
        assert!(store::delete(&db, &repo, subject, "promotion-1.json")
            .await
            .unwrap());
        assert!(!store::delete(&db, &repo, subject, "promotion-1.json")
            .await
            .unwrap());
        // a deleted version takes no new evidence
        arsenal_store::query("UPDATE compat_lc_bundles SET deleted_at = now() WHERE id = $1")
            .bind(bundle)
            .execute(&db)
            .await
            .unwrap();
        assert!(!store::insert(&db, &e).await.unwrap());
        assert!(store::by_id(&db, &id).await.unwrap().is_none());
        arsenal_store::query("DELETE FROM compat_lc_bundles WHERE id = $1")
            .bind(bundle)
            .execute(&db)
            .await
            .ok();
    }
}
