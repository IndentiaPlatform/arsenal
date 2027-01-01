//! "Run cleanup now" (N2.4, REQ-NEXUS-REPOS-145):
//! `POST /service/rest/v1/cleanup/run` and `GET /service/rest/v1/cleanup/run/{id}`.
//!
//! A run applies one named policy, or every policy assigned to the
//! repository, through the same pure `cleanup_select` the previews use. A
//! dry run counts and answers 200 COMPLETED at once; a real run answers 202
//! RUNNING and a tokio task deletes the selection through the native
//! `ArtifactService`, then records COMPLETED. Runs are rows of
//! `nexus_cleanup_runs` (migration 606).

use std::collections::HashSet;
use std::time::Instant;

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json as nexus_json;
use crate::services::artifact_service::ArtifactService;

use super::cleanup::{self, db_err};
use super::cleanup_select::{self, Candidate, Criteria};
use super::handlers;

pub const CLEANUP_RUN: &str = "/service/rest/v1/cleanup/run";

const COMPLETED: &str = "COMPLETED";
const RUNNING: &str = "RUNNING";
const FAILED: &str = "FAILED";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(CLEANUP_RUN, post(run))
        .route(&format!("{CLEANUP_RUN}/{{id}}"), get(get_run))
}

/// A validated run request.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRequest {
    pub repository: String,
    pub policy: Option<String>,
    pub dry_run: bool,
}

/// Parse `{repository, policy?, dryRun?}`; a blank repository is the bean
/// violation of `CleanupExecutionRequestXO`.
pub fn parse_request(body: &[u8]) -> NexusResult<RunRequest> {
    let body: Map<String, Value> = if body.iter().all(u8::is_ascii_whitespace) {
        Map::new()
    } else {
        nexus_json::parse(body)?
    };
    let text = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let Some(repository) = text("repository") else {
        return Err(NexusError::validation([(
            "CleanupExecutionRequestXO.runCleanup.request.repository",
            "must not be blank",
        )]));
    };
    Ok(RunRequest {
        repository,
        policy: text("policy"),
        dry_run: body.get("dryRun").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// One run record.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct RunRecord {
    pub id: Uuid,
    pub repository: String,
    pub policy: Option<String>,
    pub status: String,
    pub components_deleted: Option<i64>,
    pub component_count: Option<i64>,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
    pub dry_run: bool,
}

impl RunRecord {
    /// The 9-key response document.
    pub fn render(&self) -> Value {
        json!({
            "id": self.id,
            "repository": self.repository,
            "policy": self.policy,
            "status": self.status,
            "componentsDeleted": self.components_deleted,
            "componentCount": self.component_count,
            "durationMs": self.duration_ms,
            "error": self.error,
            "dryRun": self.dry_run,
        })
    }
}

/// The union of what each policy's criteria select (asset order kept, each
/// asset once).
pub fn select_union<'a>(
    policies: &[Criteria],
    format: &str,
    now: chrono::DateTime<Utc>,
    items: &'a [Candidate],
) -> Vec<&'a Candidate> {
    let mut ids = HashSet::new();
    for c in policies {
        for a in cleanup_select::cleanup_select(c, format, now, items) {
            ids.insert(a.id);
        }
    }
    items.iter().filter(|a| ids.contains(&a.id)).collect()
}

/// The number of distinct components among `assets`.
pub fn component_count(format: &str, assets: &[&Candidate]) -> i64 {
    assets
        .iter()
        .map(|c| cleanup_select::component_of(format, c))
        .collect::<HashSet<_>>()
        .len() as i64
}

/// The criteria of the named policy, or of every policy assigned to the
/// repository. `None` when a named policy does not exist.
async fn policies_for(
    db: &StorePool,
    repository_id: Uuid,
    policy: Option<&str>,
) -> arsenal_store::Result<Option<Vec<Criteria>>> {
    let docs: Vec<Value> = match policy {
        Some(name) => match cleanup::load(db, name).await? {
            Some(p) => vec![p.criteria],
            None => return Ok(None),
        },
        None => {
            arsenal_store::query_scalar(
                "SELECT p.criteria FROM nexus_cleanup_policies p \
             JOIN lifecycle_policy_repositories a ON a.policy_id = p.lifecycle_policy_id \
             WHERE a.repository_id = $1 ORDER BY p.name",
            )
            .bind(repository_id)
            .fetch_all(db)
            .await?
        }
    };
    Ok(Some(
        docs.iter()
            .map(|d| Criteria::from_json(d.as_object().unwrap_or(&Map::new())))
            .collect(),
    ))
}

async fn insert(db: &StorePool, r: &RunRecord) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "INSERT INTO nexus_cleanup_runs (id, repository, policy, status, components_deleted, \
         component_count, duration_ms, error, dry_run) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    )
    .bind(r.id)
    .bind(&r.repository)
    .bind(&r.policy)
    .bind(&r.status)
    .bind(r.components_deleted)
    .bind(r.component_count)
    .bind(r.duration_ms)
    .bind(&r.error)
    .bind(r.dry_run)
    .execute(db)
    .await
    .map(|_| ())
}

async fn finish(db: &StorePool, r: &RunRecord) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "UPDATE nexus_cleanup_runs SET status = $2, components_deleted = $3, \
         component_count = $4, duration_ms = $5, error = $6 WHERE id = $1",
    )
    .bind(r.id)
    .bind(&r.status)
    .bind(r.components_deleted)
    .bind(r.component_count)
    .bind(r.duration_ms)
    .bind(&r.error)
    .execute(db)
    .await
    .map(|_| ())
}

/// `POST /v1/cleanup/run`.
async fn run(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(r) = cleanup::require(&authz, &user, "delete", &uri).await {
        return r;
    }
    match start(&state, user, &body).await {
        Ok((status, rec)) => (status, Json(rec.render())).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn start(
    state: &SharedState,
    user: NexusUser,
    body: &[u8],
) -> NexusResult<(StatusCode, RunRecord)> {
    let req = parse_request(body)?;
    let Some(r) = handlers::find(state, &req.repository).await? else {
        return Err(NexusError::siesta(StatusCode::NOT_FOUND));
    };
    let Some(policies) = policies_for(&state.db, r.repo.id, req.policy.as_deref())
        .await
        .map_err(db_err)?
    else {
        return Err(NexusError::siesta(StatusCode::NOT_FOUND));
    };
    let began = Instant::now();
    let items = cleanup_select::candidates(&state.db, r.repo.id)
        .await
        .map_err(db_err)?;
    let format = r.format.clone();
    let chosen: Vec<Candidate> = select_union(&policies, &format, Utc::now(), &items)
        .into_iter()
        .cloned()
        .collect();
    let mut rec = RunRecord {
        id: Uuid::new_v4(),
        repository: r.repo.key.clone(),
        policy: req.policy.clone(),
        status: RUNNING.into(),
        components_deleted: None,
        component_count: None,
        duration_ms: None,
        error: None,
        dry_run: req.dry_run,
    };
    if req.dry_run {
        let refs: Vec<&Candidate> = chosen.iter().collect();
        rec.status = COMPLETED.into();
        rec.component_count = Some(component_count(&format, &refs));
        rec.duration_ms = Some(began.elapsed().as_millis() as i64);
        insert(&state.db, &rec).await.map_err(db_err)?;
        return Ok((StatusCode::OK, rec));
    }
    let storage = state.storage_for_repo(&r.repo.storage_location())?;
    insert(&state.db, &rec).await.map_err(db_err)?;
    let service = ArtifactService::new(state.db.clone(), storage);
    let db = state.db.clone();
    let mut done = rec.clone();
    tokio::spawn(async move {
        let mut deleted: Vec<&Candidate> = Vec::new();
        let mut failure = None;
        for c in &chosen {
            if crate::compat::lifecycle::guard::delete_refused(&db, &done.repository, &c.path).await
            {
                // Promoted into a live release bundle: never cleaned up.
                continue;
            }
            match service.delete_by(c.id, Some(&user.0)).await {
                Ok(_) => deleted.push(c),
                Err(e) => {
                    tracing::warn!(repo = %done.repository, artifact = %c.id, error = %e, "nexus cleanup run: artifact skipped");
                    failure.get_or_insert_with(|| e.to_string());
                }
            }
        }
        let refs: Vec<&Candidate> = chosen.iter().collect();
        done.status = if failure.is_some() && deleted.is_empty() && !chosen.is_empty() {
            FAILED.into()
        } else {
            COMPLETED.into()
        };
        done.components_deleted = Some(component_count(&format, &deleted));
        done.component_count = Some(component_count(&format, &refs));
        done.duration_ms = Some(began.elapsed().as_millis() as i64);
        done.error = failure;
        if let Err(e) = finish(&db, &done).await {
            tracing::warn!(run = %done.id, error = %e, "nexus cleanup run: record not updated");
        }
    });
    Ok((StatusCode::ACCEPTED, rec))
}

/// `GET /v1/cleanup/run/{id}`.
async fn get_run(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(id): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = cleanup::require(&authz, &user, "read", &uri).await {
        return r;
    }
    let Ok(id) = Uuid::parse_str(&id) else {
        return NexusError::siesta(StatusCode::NOT_FOUND).into_response();
    };
    let found = arsenal_store::query_as::<_, RunRecord>(
        "SELECT id, repository, policy, status, components_deleted, component_count, \
         duration_ms, error, dry_run FROM nexus_cleanup_runs WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await;
    match found {
        Ok(Some(r)) => Json(r.render()).into_response(),
        Ok(None) => NexusError::siesta(StatusCode::NOT_FOUND).into_response(),
        Err(e) => db_err(e).into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn cand(path: &str) -> Candidate {
        Candidate {
            id: Uuid::new_v4(),
            path: path.into(),
            name: path.trim_start_matches('/').into(),
            version: None,
            size: 1,
            created: Utc::now() - Duration::days(1),
            downloaded: None,
        }
    }

    fn crit(v: Value) -> Criteria {
        Criteria::from_json(v.as_object().unwrap())
    }

    #[allow(clippy::disallowed_methods)]
    fn body_err(body: &str) -> Value {
        let resp = parse_request(body.as_bytes()).unwrap_err().into_response();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let bytes =
            futures::executor::block_on(axum::body::to_bytes(resp.into_body(), 1 << 16)).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn request_validation() {
        let blank = json!([{
            "id": "CleanupExecutionRequestXO.runCleanup.request.repository",
            "message": "must not be blank",
        }]);
        assert_eq!(body_err("{}"), blank);
        assert_eq!(body_err(""), blank);
        assert_eq!(body_err(r#"{"repository":"  "}"#), blank);
        let r = parse_request(br#"{"repository":"r","dryRun":true}"#).unwrap();
        assert_eq!(
            r,
            RunRequest {
                repository: "r".into(),
                policy: None,
                dry_run: true
            }
        );
        let r = parse_request(br#"{"repository":"r","policy":"p"}"#).unwrap();
        assert_eq!(r.policy.as_deref(), Some("p"));
        assert!(!r.dry_run);
    }

    #[test]
    fn union_of_policies_and_counts() {
        let items = vec![cand("/dir/a.txt"), cand("/dir/b.bin"), cand("/c.jar")];
        let now = Utc::now();
        let txt = crit(json!({"criteriaAssetRegex": ".*\\.txt"}));
        let jar = crit(json!({"criteriaAssetRegex": ".*\\.jar"}));
        assert!(select_union(&[], "raw", now, &items).is_empty());
        let one = select_union(std::slice::from_ref(&txt), "raw", now, &items);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].path, "/dir/a.txt");
        let both = select_union(&[jar, txt.clone(), txt], "raw", now, &items);
        let paths: Vec<_> = both.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["/dir/a.txt", "/c.jar"]);
        assert_eq!(component_count("raw", &both), 2);
        // a policy without criteria selects nothing
        assert!(select_union(&[crit(json!({}))], "raw", now, &items).is_empty());
    }

    #[test]
    fn components_group_assets_of_one_version() {
        let mut a = cand("/x/1.0/x.jar");
        a.name = "x".into();
        a.version = Some("1.0".into());
        let mut b = a.clone();
        b.id = Uuid::new_v4();
        b.path = "/x/1.0/x.pom".into();
        assert_eq!(component_count("maven2", &[&a, &b]), 1);
        assert_eq!(component_count("raw", &[&a, &b]), 2);
    }

    #[test]
    fn render_has_the_nine_keys() {
        let r = RunRecord {
            id: Uuid::nil(),
            repository: "r".into(),
            policy: None,
            status: RUNNING.into(),
            components_deleted: None,
            component_count: None,
            duration_ms: None,
            error: None,
            dry_run: false,
        };
        let v = r.render();
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "componentCount",
                "componentsDeleted",
                "dryRun",
                "durationMs",
                "error",
                "id",
                "policy",
                "repository",
                "status"
            ]
        );
        assert_eq!(v["componentsDeleted"], Value::Null);
        assert_eq!(v["status"], "RUNNING");
    }
}
