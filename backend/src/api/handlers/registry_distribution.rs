//! OCI delivery and Dragonfly job history. All HTTP routes in this module
//! are inside the instance-admin gate, including history and retries.
use std::time::Duration;

use arsenal_store::StorePool;
use axum::{
    extract::{Extension, Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    distribution::DistributionJob,
    dragonfly::{self, Image, Manager, Scope},
};
use crate::{
    api::{middleware::auth::AuthExtension, SharedState},
    error::{AppError, Result},
    services::upstream_pause,
};

mod registry;

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/jobs", get(list).post(push))
        .route("/jobs/{id}/retry", post(retry))
}

const PUSH: &str = "registry_push";
const PREHEAT: &str = "registry_preheat";
const ATTEMPTS: u32 = 3;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Push {
    image: String,
    reference: String,
    target: String,
    tag: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Detail {
    #[serde(default)]
    automatic: bool,
    image: Image,
    target: String,
    destination: String,
    tag: String,
    digest: String,
    manager_id: Option<u64>,
    attempts: u32,
    next_at: i64,
    message: String,
}

#[derive(Serialize)]
struct Inventory {
    targets: Vec<registry::Target>,
    jobs: Vec<DistributionJob>,
}

async fn list(State(state): State<SharedState>) -> Result<Json<Inventory>> {
    let jobs = arsenal_store::query_as(
        "SELECT * FROM distribution_jobs WHERE operation IN ('registry_push','registry_preheat') AND dry_run = false ORDER BY created_at DESC LIMIT 100",
    ).fetch_all(&state.db).await?;
    Ok(Json(Inventory {
        targets: registry::targets()?,
        jobs,
    }))
}

async fn insert<'a>(
    db: impl arsenal_store::GraphExecutor<'a>,
    operation: &str,
    user: &str,
    detail: &Detail,
) -> Result<DistributionJob> {
    let job = arsenal_store::query_as(
        "INSERT INTO distribution_jobs (release_bundle_name, release_bundle_version, operation, status, initiated_by, target_summary)
         VALUES ($1, $2, $3, 'pending', $4, $5) RETURNING *",
    )
    .bind(&detail.image.image).bind(&detail.image.reference).bind(operation).bind(user)
    .bind(serde_json::to_value(detail).map_err(|_| AppError::Internal("Cannot encode distribution job".into()))?)
    .fetch_one(db).await?;
    Ok(job)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreheatRule {
    repository: String,
    #[serde(default)]
    scope: Scope,
    #[serde(default)]
    scheduler_cluster_ids: Vec<u64>,
}

/// Enqueue only on a client tag publication. Digest-only children and
/// replicated manifests must never generate a second outbound copy.
pub(super) async fn on_push(
    conn: &mut arsenal_store::StoreConnection,
    repo_id: Uuid,
    name: &str,
    tag: &str,
    digest: &str,
    by: Uuid,
) -> Result<()> {
    if std::env::var_os("ARSENAL_OCI_PUSH_TARGETS").is_none()
        && std::env::var_os("DRAGONFLY_PREHEAT_RULES").is_none()
    {
        return Ok(());
    }
    let targets = registry::targets()?;
    let rules: Vec<PreheatRule> = serde_json::from_str(
        &std::env::var("DRAGONFLY_PREHEAT_RULES").unwrap_or_else(|_| "[]".into()),
    )
    .map_err(|_| AppError::ServiceUnavailable("Invalid Dragonfly preheat rules".into()))?;
    if !targets.iter().any(|t| t.on_push) && rules.is_empty() {
        return Ok(());
    }
    let repo: String = arsenal_store::query_scalar("SELECT key FROM repositories WHERE id = $1")
        .bind(repo_id)
        .fetch_one(&mut *conn)
        .await?;
    let image = Image {
        image: format!("{repo}/{name}"),
        reference: tag.into(),
        scope: Scope::default(),
        scheduler_cluster_ids: vec![],
    };
    let user = by.to_string();
    enqueue_rules(conn, &image, digest, &user, &targets, rules).await
}

async fn enqueue_rules(
    conn: &mut arsenal_store::StoreConnection,
    image: &Image,
    digest: &str,
    user: &str,
    targets: &[registry::Target],
    rules: Vec<PreheatRule>,
) -> Result<()> {
    let (repo, _) = image
        .image
        .split_once('/')
        .ok_or_else(|| AppError::Validation("Use repository/image".into()))?;
    let tag = image.reference.as_str();
    for target in targets.iter().filter(|t| t.on_push && t.repository == repo) {
        let destination = target.destination(&image.image, tag)?;
        let detail = Detail {
            automatic: true,
            image: image.clone(),
            target: target.id.clone(),
            destination,
            tag: tag.into(),
            digest: digest.into(),
            manager_id: None,
            attempts: 0,
            next_at: 0,
            message: String::new(),
        };
        insert(&mut *conn, PUSH, user, &detail).await?;
    }
    for rule in rules.into_iter().filter(|r| r.repository == repo) {
        let pinned = Image {
            image: image.image.clone(),
            reference: digest.into(),
            scope: rule.scope,
            scheduler_cluster_ids: rule.scheduler_cluster_ids,
        };
        pinned.manifest("")?;
        let detail = Detail {
            automatic: true,
            image: pinned,
            target: "Dragonfly".into(),
            destination: String::new(),
            tag: tag.into(),
            digest: digest.into(),
            manager_id: None,
            attempts: 0,
            next_at: 0,
            message: String::new(),
        };
        insert(&mut *conn, PREHEAT, user, &detail).await?;
    }
    Ok(())
}

/// Resolve the digest when the operator submits the copy. A moving tag
/// cannot change the image in an already queued job.
async fn pin(db: &StorePool, image: &Image) -> Result<String> {
    let (repo, name) = image
        .image
        .split_once('/')
        .ok_or_else(|| AppError::Validation("Use repository/image".into()))?;
    let digest: Option<String> = arsenal_store::query_scalar(
        "SELECT t.manifest_digest FROM oci_tags t JOIN repositories r ON r.id = t.repository_id
         WHERE r.key = $1 AND r.repo_type = 'local' AND t.name = $2
         AND (t.tag = $3 OR t.manifest_digest = $3) LIMIT 1",
    )
    .bind(repo)
    .bind(name)
    .bind(&image.reference)
    .fetch_optional(db)
    .await?;
    digest
        .filter(|d| registry::valid_digest(d))
        .ok_or_else(|| AppError::NotFound("Hosted image or digest not found".into()))
}

async fn push(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(input): Json<Push>,
) -> Result<(StatusCode, Json<DistributionJob>)> {
    let image = Image {
        image: input.image,
        reference: input.reference,
        scope: Scope::default(),
        scheduler_cluster_ids: vec![],
    };
    image.manifest("")?;
    let target = registry::target(&input.target)?;
    let destination = target.destination(&image.image, &input.tag)?;
    let digest = pin(&state.db, &image).await?;
    let detail = Detail {
        automatic: false,
        image,
        target: input.target,
        destination,
        tag: input.tag,
        digest,
        manager_id: None,
        attempts: 0,
        next_at: 0,
        message: String::new(),
    };
    Ok((
        StatusCode::ACCEPTED,
        Json(insert(&state.db, PUSH, &auth.username, &detail).await?),
    ))
}

pub(super) async fn record_preheat(
    db: &StorePool,
    user: &str,
    image: Image,
    job: &dragonfly::Job,
) -> Result<()> {
    let detail = Detail {
        automatic: false,
        image,
        target: "Dragonfly".into(),
        destination: String::new(),
        tag: String::new(),
        digest: String::new(),
        manager_id: Some(job.id),
        attempts: 0,
        next_at: 0,
        message: job.state.clone(),
    };
    insert(db, PREHEAT, user, &detail).await?;
    Ok(())
}

fn detail(job: &DistributionJob) -> Result<Detail> {
    serde_json::from_value(job.target_summary.clone())
        .map_err(|_| AppError::Internal("Invalid distribution record".into()))
}

async fn retry(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<DistributionJob>)> {
    let job: DistributionJob = arsenal_store::query_as(
        "SELECT * FROM distribution_jobs WHERE id = $1 AND operation IN ('registry_push','registry_preheat') AND dry_run = false",
    ).bind(id).fetch_optional(&state.db).await?.ok_or_else(|| AppError::NotFound("Job not found".into()))?;
    if job.status != "failed" {
        return Err(AppError::Conflict("Only failed jobs can be retried".into()));
    }
    let mut info = detail(&job)?;
    if job.operation == PUSH {
        registry::check_destination(&info)?;
    } else if info.message == "FAILURE" {
        // Only a definitive failure permits a second Manager submission.
        info.manager_id = None;
    } else if info.manager_id.is_none() {
        return Err(AppError::Conflict(
            "Check Dragonfly for an existing job before starting a new preheat".into(),
        ));
    }
    info.attempts = 0;
    info.next_at = 0;
    info.message.clear();
    let row = arsenal_store::query_as(
        "UPDATE distribution_jobs SET status = 'pending', completed_at = NULL, initiated_by = $2, target_summary = $3
         WHERE id = $1 AND status = 'failed' RETURNING *",
    ).bind(id).bind(&auth.username).bind(serde_json::json!(&info)).fetch_optional(&state.db).await?
        .ok_or_else(|| AppError::Conflict("Retry already requested".into()))?;
    Ok((StatusCode::ACCEPTED, Json(row)))
}

async fn update(db: &StorePool, id: Uuid, status: &str, info: &Detail) -> Result<()> {
    let done = matches!(status, "completed" | "failed" | "superseded").then(Utc::now);
    arsenal_store::query(
        "UPDATE distribution_jobs SET status = $2, target_summary = $3, completed_at = $4 WHERE id = $1",
    ).bind(id).bind(status).bind(serde_json::json!(info)).bind(done).execute(db).await?;
    Ok(())
}

fn failed(info: &mut Detail, error: &str) -> &'static str {
    info.message = error.into();
    if info.attempts >= ATTEMPTS {
        return "failed";
    }
    info.next_at = Utc::now().timestamp() + 10 * i64::from(info.attempts);
    "pending"
}

async fn poll_preheat(info: &mut Detail) -> Result<&'static str> {
    let manager = Manager::configured()?;
    let job = match info.manager_id {
        Some(id) => manager.get(id).await?,
        None => manager.create(info.image.clone()).await?,
    };
    info.manager_id = Some(job.id);
    info.message = job.state.clone();
    info.next_at = Utc::now().timestamp() + 10;
    info.attempts = 0;
    Ok(match job.state.as_str() {
        "SUCCESS" => "completed",
        "FAILURE" => "failed",
        _ => "in_progress",
    })
}

async fn process(db: &StorePool, job: DistributionJob, mut info: Detail) -> Result<()> {
    if job.operation == PUSH && info.automatic {
        // A delayed retry of an old "latest" must not overwrite a newer push.
        match pin(db, &info.image).await {
            Ok(digest) if digest == info.digest => {}
            Ok(_) | Err(AppError::NotFound(_)) => {
                info.message = "Source tag moved or was removed".into();
                return update(db, job.id, "superseded", &info).await;
            }
            Err(error) => return Err(error),
        }
    }
    if job.operation == PREHEAT && info.manager_id.is_none() && job.status == "in_progress" {
        info.message = "Submission interrupted. Check Dragonfly before resubmitting.".into();
        return update(db, job.id, "failed", &info).await;
    }
    info.attempts += 1;
    update(db, job.id, "in_progress", &info).await?;
    let status = if job.operation == PUSH {
        match registry::copy(&info).await {
            Ok(()) => {
                info.message.clear();
                "completed"
            }
            Err(error) => failed(&mut info, error),
        }
    } else {
        match poll_preheat(&mut info).await {
            Ok(status) => status,
            Err(_) if info.manager_id.is_none() => {
                info.message =
                    "Submission unconfirmed. Check Dragonfly before resubmitting.".into();
                "failed"
            }
            Err(_) => failed(&mut info, "Dragonfly status unavailable"),
        }
    };
    update(db, job.id, status, &info).await
}

async fn ready(db: &StorePool, now: i64) -> Result<Vec<DistributionJob>> {
    // Apply the bound after the due-time predicate. Otherwise a handful of
    // long-running preheats could starve new pushes and manual retries.
    Ok(arsenal_store::query_as(
        "SELECT * FROM distribution_jobs WHERE operation IN ('registry_push','registry_preheat') AND dry_run = false
         AND status IN ('pending','in_progress') AND (target_summary->>'next_at')::bigint <= $1
         ORDER BY created_at, id LIMIT 32",
    ).bind(now).fetch_all(db).await?)
}

async fn tick(db: &StorePool) -> Result<()> {
    if db.under_pressure()
        || db.registry_read_only().await?
        || upstream_pause::upstream_jobs_paused(db).await
    {
        return Ok(());
    }
    for job in ready(db, Utc::now().timestamp()).await? {
        let info = detail(&job)?;
        if info.next_at <= Utc::now().timestamp() && !db.under_pressure() {
            if db.registry_read_only().await? || upstream_pause::upstream_jobs_paused(db).await {
                break;
            }
            process(db, job, info).await?;
        }
    }
    Ok(())
}

/// A single renewable tenant lease bounds background fan-out even when the
/// API runs on several nodes. An interrupted worker resumes from the queue.
pub fn spawn_worker(db: StorePool) {
    if std::env::var_os("ARSENAL_OCI_PUSH_TARGETS").is_none()
        && std::env::var_os("DRAGONFLY_PREHEAT_RULES").is_none()
        && std::env::var_os("DRAGONFLY_MANAGER_URL").is_none()
    {
        return;
    }
    tokio::spawn(async move {
        loop {
            match db.try_lease("registry-distribution").await {
                Ok(Some(lease)) => {
                    if let Err(e) = tick(&db).await {
                        tracing::warn!(error = %e, "Distribution queue unavailable");
                    }
                    lease.release().await;
                }
                Ok(None) => {}
                Err(_) => tracing::warn!("Distribution lease unavailable"),
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Detail {
        Detail {
            automatic: false,
            image: Image {
                image: "hosted/team/app".into(),
                reference: "latest".into(),
                scope: Scope::default(),
                scheduler_cluster_ids: vec![],
            },
            tag: "release".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
            target: "fixture".into(),
            destination: "https://target.example.org/project/team/app".into(),
            attempts: 0,
            next_at: 0,
            manager_id: None,
            message: String::new(),
        }
    }

    #[test]
    fn retry_budget_is_bounded() {
        let mut info = fixture();
        for n in 1..ATTEMPTS {
            info.attempts = n;
            assert_eq!(failed(&mut info, "retry"), "pending");
            assert!(info.next_at > Utc::now().timestamp());
        }
        info.attempts = ATTEMPTS;
        assert_eq!(failed(&mut info, "retry"), "failed");
    }

    #[tokio::test]
    async fn job_stays_pinned_when_source_tag_moves_and_retry_resumes_from_db() {
        use crate::api::handlers::test_db_helpers::Fixture;
        let Some(fx) = Fixture::setup("local", "docker").await else {
            return;
        };
        let mut info = fixture();
        info.image.image = format!("{}/team/app", fx.repo_key);
        info.automatic = true;
        arsenal_store::query("INSERT INTO oci_tags (repository_id, name, tag, manifest_digest) VALUES ($1,'team/app','latest',$2)")
            .bind(fx.repo_id).bind(&info.digest).execute(&fx.pool).await.unwrap();
        assert_eq!(pin(&fx.pool, &info.image).await.unwrap(), info.digest);
        let job = insert(&fx.pool, PUSH, "fixture", &info).await.unwrap();
        assert!(ready(&fx.pool, 0)
            .await
            .unwrap()
            .iter()
            .any(|j| j.id == job.id));
        let moved = format!("sha256:{}", "b".repeat(64));
        arsenal_store::query("UPDATE oci_tags SET manifest_digest = $2 WHERE repository_id = $1")
            .bind(fx.repo_id)
            .bind(&moved)
            .execute(&fx.pool)
            .await
            .unwrap();
        info.attempts = 1;
        info.next_at = 100;
        update(&fx.pool, job.id, "in_progress", &info)
            .await
            .unwrap();
        assert!(!ready(&fx.pool, 99)
            .await
            .unwrap()
            .iter()
            .any(|j| j.id == job.id));
        assert!(ready(&fx.pool, 100)
            .await
            .unwrap()
            .iter()
            .any(|j| j.id == job.id));
        let row: DistributionJob =
            arsenal_store::query_as("SELECT * FROM distribution_jobs WHERE id = $1")
                .bind(job.id)
                .fetch_one(&fx.pool)
                .await
                .unwrap();
        assert_eq!(row.status, "in_progress");
        let saved = detail(&row).unwrap();
        assert_eq!(saved.digest, info.digest);
        assert_eq!(saved.attempts, 1);
        assert_eq!(pin(&fx.pool, &info.image).await.unwrap(), moved);
        process(&fx.pool, row, saved).await.unwrap();
        let status: String =
            arsenal_store::query_scalar("SELECT status FROM distribution_jobs WHERE id = $1")
                .bind(job.id)
                .fetch_one(&fx.pool)
                .await
                .unwrap();
        assert_eq!(status, "superseded");
        arsenal_store::query("DELETE FROM distribution_jobs WHERE id = $1")
            .bind(job.id)
            .execute(&fx.pool)
            .await
            .unwrap();
        arsenal_store::query("DELETE FROM oci_tags WHERE repository_id = $1")
            .bind(fx.repo_id)
            .execute(&fx.pool)
            .await
            .unwrap();
        fx.teardown().await;
    }

    #[tokio::test]
    async fn automatic_delivery_and_preheat_roll_back_with_the_publication() {
        let Some(pool) = crate::api::handlers::test_db_helpers::try_pool().await else {
            return;
        };
        let targets = registry::parse_targets(r#"[
            {"id":"active","registry":"https://harbor.example.org","namespace":"team","repository":"hosted","on_push":true},
            {"id":"inactive","registry":"https://quay.example.org","namespace":"team","repository":"hosted"},
            {"id":"other","registry":"https://example.org","namespace":"team","repository":"unrelated","on_push":true}
        ]"#).unwrap();
        let info = fixture();
        let actor = Uuid::new_v4().to_string();
        let rules = vec![PreheatRule {
            repository: "hosted".into(),
            scope: Scope::AllSeedPeers,
            scheduler_cluster_ids: vec![4, 7],
        }];
        let mut tx = pool.begin().await.unwrap();
        enqueue_rules(&mut tx, &info.image, &info.digest, &actor, &targets, rules)
            .await
            .unwrap();
        let jobs: Vec<DistributionJob> = arsenal_store::query_as(
            "SELECT * FROM distribution_jobs WHERE initiated_by = $1 ORDER BY operation",
        )
        .bind(&actor)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(jobs.len(), 2);
        let preheat = detail(&jobs[0]).unwrap();
        assert_eq!(preheat.image.reference, info.digest);
        assert_eq!(preheat.image.scope, Scope::AllSeedPeers);
        assert_eq!(preheat.image.scheduler_cluster_ids, [4, 7]);
        let delivery = detail(&jobs[1]).unwrap();
        assert_eq!(delivery.target, "active");
        assert_eq!(delivery.tag, "latest");
        tx.rollback().await.unwrap();
        let count: i64 = arsenal_store::query_scalar(
            "SELECT COUNT(*) FROM distribution_jobs WHERE initiated_by = $1",
        )
        .bind(actor)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
    }
}
