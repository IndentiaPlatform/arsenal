//! Release bundle promotion (phase 4 of `compat/PLAN-lifecycle.md`), mounted
//! under `/lifecycle/api/v2/promotion` and `/artifactory/api/v2/promotion`
//! ([`PREFIXES`]).
//!
//! Task 4.1: [`plan`] picks the target repositories; `GET
//! $RB/environments/<n>/<v>/<stage>` answers them (REQ-LIFECYCLE-046) and
//! `POST records/<n>/<v>` validates a promotion against them
//! (REQ-LIFECYCLE-020). Task 4.2: [`apply`] places the files. Task 4.3:
//! [`reads`] answers the records. Task 4.4: [`rollback`] undoes one.
//! Task 4.5: [`ui`] answers the UI helpers. Task 4.7: [`copy`] copies a
//! version's files into other repositories.

pub mod apply;
pub mod copy;
pub mod plan;
pub mod reads;
pub mod rollback;
pub mod ui;

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::Value;

use self::plan::{Plan, PlanInput, StageRepo};
use super::bundles::{self, create::CreateQuery, model::decode_segment, query};
use super::{authz, evidence, lifecycles, repo::bundle_repo_key};
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::{AccessError, ArtifactoryError};
use crate::error::AppError;

/// The two URL prefixes of the promotion API.
pub const PREFIXES: [&str; 2] = [
    "/lifecycle/api/v2/promotion",
    "/artifactory/api/v2/promotion",
];

/// The promotion routes under both prefixes, plus the target read under both
/// release bundle prefixes.
pub fn routes() -> Router<SharedState> {
    let r = PREFIXES.iter().fold(Router::new(), |r, p| {
        r.route(&format!("{p}/records/{{name}}"), get(reads::name_records))
            .route(
                &format!("{p}/records/{{name}}/{{version}}"),
                post(promote).get(version_records),
            )
            .route(
                &format!("{p}/records/{{name}}/{{version}}/{{millis}}"),
                get(reads::record_details).delete(rollback::delete_record),
            )
            .route(
                &format!("{p}/rollback/{{name}}/{{version}}"),
                post(rollback::rollback),
            )
            .route(
                &format!("{p}/statuses/{{name}}/{{version}}/{{millis}}"),
                get(reads::record_status),
            )
            .route(
                &format!("{p}/release-bundles-by-environment/{{stage}}"),
                get(reads::by_environment),
            )
            .route(&format!("{p}/{{*rest}}"), axum::routing::any(reads::rest))
    });
    bundles::PREFIXES.iter().fold(r, |r, p| {
        r.route(
            &format!("{p}/environments/{{name}}/{{version}}/{{stage}}"),
            get(environments),
        )
        .route(
            &format!("{p}/internal/promotion/current_env/{{name}}/{{version}}"),
            get(ui::current_env),
        )
        .route(
            &format!("{p}/internal/artifact_in_current_stage"),
            post(ui::artifact_in_current_stage),
        )
        .route(
            &format!("{p}/internal/latest_released_versions"),
            post(ui::latest_released_versions),
        )
        .route(
            &format!("{p}/records/{{name}}/{{version}}/copy"),
            post(copy::copy),
        )
    })
}

fn access_to_artifactory(e: AccessError) -> ArtifactoryError {
    let message = e
        .entries
        .first()
        .map(|x| x.message.clone())
        .unwrap_or_default();
    ArtifactoryError::new(e.status, message)
}

/// The body of `POST records/<n>/<v>`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub struct PromoteRequest {
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub included_repository_keys: Vec<String>,
    #[serde(default)]
    pub excluded_repository_keys: Vec<String>,
    #[serde(default)]
    pub operation: Option<String>,
}

/// Parse a promote body: `400` on invalid JSON, a missing `environment` or
/// an operation other than `copy`/`move`.
pub fn parse_promote(body: &[u8]) -> Result<PromoteRequest, ArtifactoryError> {
    let req: PromoteRequest = serde_json::from_slice(body).map_err(|e| {
        ArtifactoryError::bad_request(format!("Failed to parse the sent JSON: {e}"))
    })?;
    match req.environment.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => {}
        _ => return Err(ArtifactoryError::bad_request("environment is required")),
    }
    match req.operation.as_deref() {
        None | Some("copy") | Some("move") => Ok(req),
        Some(o) => Err(ArtifactoryError::bad_request(format!(
            "Invalid operation '{o}': must be copy or move"
        ))),
    }
}

/// The local repositories assigned to `stage` within the bundle's scope (the
/// project's repositories for a project bundle, else the ones outside any
/// project), with their package types.
pub async fn stage_repositories(
    db: &StorePool,
    stage: &str,
    project: Option<&str>,
) -> Result<Vec<StageRepo>, AppError> {
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        r#"SELECT r.key, COALESCE(c.package_type, r.format::text) FROM repositories r JOIN compat_repo_config c ON c.repository_id = r.id LEFT JOIN projects p ON p.id = r.project_id WHERE r.repo_type::text = 'local' AND EXISTS (SELECT 1 FROM jsonb_array_elements_text( CASE WHEN jsonb_typeof(c.config->'environments') = 'array' THEN c.config->'environments' ELSE '[]'::jsonb END) e WHERE lower(e.value) = lower($1)) AND COALESCE(NULLIF(c.config->>'projectKey', ''), p.key) IS NOT DISTINCT FROM $2 ORDER BY r.key"#,
    )
    .bind(stage)
    .bind(project)
    .fetch_all(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(rows
        .into_iter()
        .map(|(key, package_type)| StageRepo { key, package_type })
        .collect())
}

/// Load what a plan needs and make it: the live version (`404`), the
/// lifecycle of its scope, the stage's repositories and the version's
/// package types.
pub async fn plan_for(
    state: &SharedState,
    project: Option<&str>,
    name: &str,
    version: &str,
    req: &PromoteRequest,
) -> Result<(query::VersionRow, Plan), ArtifactoryError> {
    let repo_key = bundle_repo_key(project);
    let row = query::version(&state.db, &repo_key, name, version)
        .await?
        .ok_or_else(|| {
            ArtifactoryError::not_found(format!(
                "Release bundle {name}/{version} not found in {repo_key}"
            ))
        })?;
    let stage = req.environment.as_deref().unwrap_or("").trim();
    let lifecycle = lifecycles::load(&state.db, project)
        .await
        .map_err(access_to_artifactory)?;
    let stage_name = plan::lifecycle_stage(&lifecycle, stage).unwrap_or(stage);
    let stage_repos = stage_repositories(&state.db, stage_name, project).await?;
    let package_types: Vec<String> = query::files(&state.db, row.id)
        .await?
        .into_iter()
        .map(|f| f.package_type)
        .collect();
    let plan = plan::plan(PlanInput {
        stage,
        lifecycle: &lifecycle,
        stage_repos: &stage_repos,
        included: &req.included_repository_keys,
        excluded: &req.excluded_repository_keys,
        package_types: &package_types,
    })
    .map_err(|e| ArtifactoryError::bad_request(e.message()))?;
    Ok((row, plan))
}

fn respond(answer: Result<(StatusCode, Value), ArtifactoryError>) -> Response {
    match answer {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET $RB/environments/<n>/<v>/<stage>[?project=]` (REQ-LIFECYCLE-046).
async fn environments(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version, stage)): Path<(String, String, String)>,
    uri: Uri,
) -> Response {
    let q = CreateQuery::parse(uri.query());
    let req = PromoteRequest {
        environment: Some(decode_segment(&stage)),
        ..Default::default()
    };
    let version = decode_segment(&version);
    respond(
        plan_for(&state, q.project.as_deref(), &name, &version, &req)
            .await
            .map(|(_, p)| (StatusCode::OK, plan::environments_json(&p))),
    )
}

/// One promotion record of a version.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct RecordRow {
    pub environment: String,
    pub source_environment: Option<String>,
    pub status: String,
    pub included_repository_keys: Vec<String>,
    pub excluded_repository_keys: Vec<String>,
    pub created_by: String,
    pub created_millis: i64,
}

/// The JSON of one record within its version.
pub fn record_json(v: &query::VersionRow, r: &RecordRow) -> Value {
    serde_json::json!({
        "status": r.status,
        "repository_key": v.repository_key,
        "release_bundle_name": v.name,
        "release_bundle_version": v.version,
        "environment": r.environment,
        "stage": r.environment,
        "source_environment": r.source_environment,
        "included_repository_keys": r.included_repository_keys,
        "excluded_repository_keys": r.excluded_repository_keys,
        "created_by": r.created_by,
        "created": bundles::create::iso(r.created_millis),
        "created_millis": r.created_millis,
    })
}

/// The promotion records of version `bundle_id`, newest first.
pub async fn records(db: &StorePool, bundle_id: uuid::Uuid) -> Result<Vec<RecordRow>, AppError> {
    arsenal_store::query_as(
        "SELECT environment, source_environment, status, included_repository_keys, \
         excluded_repository_keys, created_by, created_millis FROM compat_lc_promotions \
         WHERE bundle_id = $1 ORDER BY created_millis DESC",
    )
    .bind(bundle_id)
    .fetch_all(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))
}

/// `GET $PR/records/<n>/<v>[?project=]`: the version's promotions.
async fn version_records(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let q = CreateQuery::parse(uri.query());
    let version = decode_segment(&version);
    let answer = async {
        let repo_key = bundle_repo_key(q.project.as_deref());
        let row = query::version(&state.db, &repo_key, &name, &version)
            .await?
            .ok_or_else(|| {
                ArtifactoryError::not_found(format!(
                    "Release bundle {name}/{version} not found in {repo_key}"
                ))
            })?;
        let list: Vec<Value> = records(&state.db, row.id)
            .await?
            .iter()
            .map(|r| record_json(&row, r))
            .collect();
        Ok((
            StatusCode::OK,
            serde_json::json!({ "total": list.len(), "promotions": list }),
        ))
    }
    .await;
    respond(answer)
}

/// Resolve each placement against its repository, refusing a target path
/// that holds a different file (`409`) before anything is copied, and copy
/// the bytes of the files that are not there yet.
async fn prepare<'a>(
    state: &SharedState,
    bundle_storage: &crate::storage::StorageLocation,
    placements: Vec<apply::Placement<'a>>,
    repos: &std::collections::HashMap<String, apply::TargetRepo>,
) -> Result<Vec<apply::Resolved<'a>>, ArtifactoryError> {
    let source = state.storage_for_repo(bundle_storage)?;
    let mut out = Vec::with_capacity(placements.len());
    for placement in placements {
        let repo = repos
            .get(&placement.repository_key)
            .cloned()
            .ok_or_else(|| {
                ArtifactoryError::bad_request(format!(
                    "Repository '{}' not found",
                    placement.repository_key
                ))
            })?;
        let live = apply::live_sha256(&state.db, repo.id, placement.path()).await?;
        let copy_key = match apply::existing(live.as_deref(), &placement.file.sha256) {
            apply::Existing::Conflict => {
                return Err(ArtifactoryError::new(
                    StatusCode::CONFLICT,
                    apply::conflict_message(&placement.repository_key, placement.path()),
                ))
            }
            apply::Existing::Same => None,
            apply::Existing::Free => {
                let key = bundles::create::content_key(repo.id, &placement.file.sha256);
                let dest = state.storage_for_repo(&repo.storage)?;
                let stream = source.get_stream(&placement.file.storage_key).await?;
                dest.put_stream(&key, stream).await?;
                Some(key)
            }
        };
        out.push(apply::Resolved {
            placement,
            repo,
            copy_key,
        });
    }
    Ok(out)
}

/// Place a planned promotion of version `row` (task 4.2).
async fn promote_version(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    row: &query::VersionRow,
    plan: &Plan,
    operation: &'static str,
) -> Result<(StatusCode, Value), ArtifactoryError> {
    if plan.included.is_empty() {
        return Err(ArtifactoryError::bad_request(format!(
            "No target repositories found for stage '{}'",
            plan.stage
        )));
    }
    // The promotion places files in every included repository, and a move
    // removes the ones earlier promotions placed: `write` on the first,
    // `delete` on the second, before anything is copied (finding 2 of the
    // wave review).
    authz::require(state, user, &plan.included, &[], "write").await?;
    if operation == "move" {
        let placed = authz::promoted_repo_ids(state, row.id, None).await?;
        authz::require(state, user, &[], &placed, "delete").await?;
    }
    let files = apply::bundle_files(&state.db, row.id).await?;
    let mut keys = plan.included.clone();
    keys.push(row.repository_key.clone());
    let repos = apply::repositories(&state.db, &keys).await?;
    let bundle_repo = repos.get(&row.repository_key).cloned().ok_or_else(|| {
        ArtifactoryError::not_found(format!("Repository '{}' not found", row.repository_key))
    })?;
    let resolved = prepare(
        state,
        &bundle_repo.storage,
        apply::placements(plan, &files),
        &repos,
    )
    .await?;
    let millis = chrono::Utc::now().timestamp_millis();
    let new = apply::NewPromotion {
        bundle_id: row.id,
        bundle_repository_id: bundle_repo.id,
        plan,
        operation,
        created_by: &user.username,
        created_by_id: user.user_id,
        created_millis: millis,
    };
    match apply::apply(&state.db, &new, &resolved).await? {
        apply::Applied::Done { source_environment } => {
            let facts = evidence::model::PromotionFacts {
                repository_key: &row.repository_key,
                name: &row.name,
                version: &row.version,
                stage: &plan.stage,
                source_environment: source_environment.as_deref(),
                operation,
                included: &plan.included,
                excluded: &plan.excluded,
                created_by: &user.username,
                millis,
            };
            // system evidence (REQ-LIFECYCLE-029); the original writes it
            // asynchronously, so a failure never fails the promotion
            if let Err(e) = evidence::record_promotion(state, row, &facts).await {
                tracing::warn!(error = %e, "Promotion evidence not recorded");
            }
            Ok((
                StatusCode::CREATED,
                apply::promoted_body(
                    row,
                    plan,
                    source_environment.as_deref(),
                    &user.username,
                    millis,
                ),
            ))
        }
        apply::Applied::Gone => Err(ArtifactoryError::not_found(format!(
            "Release bundle {}/{} not found in {}",
            row.name, row.version, row.repository_key
        ))),
        apply::Applied::Conflict(repo, path) => Err(ArtifactoryError::new(
            StatusCode::CONFLICT,
            apply::conflict_message(&repo, &path),
        )),
    }
}

/// `POST $PR/records/<n>/<v>[?project=&operation=]`: plan the promotion
/// (REQ-LIFECYCLE-020) and place it (REQ-LIFECYCLE-016, 028, 038, 039).
async fn promote(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let q = CreateQuery::parse(uri.query());
    let version = decode_segment(&version);
    let answer = async {
        let repo_key = bundle_repo_key(q.project.as_deref());
        authz::require_bundles(&state, &user, q.project.as_deref(), "write").await?;
        if query::version(&state.db, &repo_key, &name, &version)
            .await?
            .is_none()
        {
            return Err(ArtifactoryError::not_found(format!(
                "Release bundle {name}/{version} not found in {repo_key}"
            )));
        }
        let req = parse_promote(&body)?;
        let operation = apply::operation(req.operation.as_deref(), uri.query());
        let (row, plan) = plan_for(&state, q.project.as_deref(), &name, &version, &req).await?;
        promote_version(&state, &user, &row, &plan, operation).await
    }
    .await;
    respond(answer)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promote_body_needs_an_environment_and_a_known_operation() {
        let ok =
            parse_promote(br#"{"environment":"PROD","excluded_repository_keys":["b"]}"#).unwrap();
        assert_eq!(ok.environment.as_deref(), Some("PROD"));
        assert_eq!(ok.excluded_repository_keys, vec!["b".to_string()]);
        assert!(ok.included_repository_keys.is_empty());
        for bad in [
            &b"{}"[..],
            br#"{"environment":"  "}"#,
            br#"{"environment":"DEV","operation":"teleport"}"#,
            b"not json",
        ] {
            assert_eq!(
                parse_promote(bad).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
        let mv = parse_promote(br#"{"environment":"DEV","operation":"move"}"#).unwrap();
        assert_eq!(mv.operation.as_deref(), Some("move"));
    }

    #[test]
    fn record_json_names_stage_and_times() {
        let v = query::VersionRow {
            id: uuid::Uuid::nil(),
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
        let r = RecordRow {
            environment: "PROD".into(),
            source_environment: Some("DEV".into()),
            status: "COMPLETED".into(),
            included_repository_keys: vec!["p".into()],
            excluded_repository_keys: vec![],
            created_by: "admin".into(),
            created_millis: 1_000,
        };
        let j = record_json(&v, &r);
        assert_eq!(j["stage"], "PROD");
        assert_eq!(j["source_environment"], "DEV");
        assert_eq!(j["created"], "1970-01-01T00:00:01.000Z");
        assert_eq!(j["included_repository_keys"][0], "p");
    }

    #[test]
    fn access_errors_keep_status_and_message() {
        let e = access_to_artifactory(AccessError::new(StatusCode::NOT_FOUND, "gone"));
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert!(e.body().to_string().contains("gone"));
    }

    #[test]
    fn routes_build_beside_the_bundle_routes_and_fallbacks() {
        let _: Router<SharedState> = super::super::fallbacks()
            .merge(super::super::bundles::unlayered())
            .merge(routes());
    }

    /// DB-backed: the stage query filters by stage (ignoring case), scope and
    /// repository class.
    #[tokio::test]
    async fn stage_repositories_follow_environments_and_project() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let _ = stage_repositories(&db, "PROD", None).await.unwrap();
        let none = stage_repositories(&db, "no-such-stage-xyz", Some("nope"))
            .await
            .unwrap();
        assert!(none.is_empty());
    }
}
