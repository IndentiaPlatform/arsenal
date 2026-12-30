//! Repository migration jobs, `$AF/api/v1/migrations`, and the migration
//! service metrics, `$AF/api/migration/metrics` (plan 3.15,
//! REQ-AF-STORAGE-025 and REQ-AF-STORAGE-026).
//!
//! The original moves a repository's content into a new storage layout.
//! Every repository here is already in the fork's native layout, so a run
//! has nothing to move: it is accepted (`202`, `ACCEPTED`) and recorded as
//! finished at once (`DRYRUN_COMPLETED` for a dry run, `COMPLETED` for a
//! migration). The records live in `compat_migration_jobs` (migration 913),
//! keyed by job id and holding the repository's key and type, so they
//! outlive the repository. Nothing ever runs in the background, so no run is
//! ever active, cancelled or failed: deleting a finished job is `400`,
//! cancelling a repository's run is `404` and `resume` is `409`.
//!
//! The metrics report this process (load average, resident memory) against
//! fixed thresholds; over either one the service is throttling and both the
//! backpressure and health endpoints answer `503`.
//!
//! Every endpoint needs an instance-wide admin.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::HashMap;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

use super::super::auth::{unscoped_admin_refusal, CompatUser};

const BASE: &str = "/artifactory/api/v1/migrations";
const METRICS: &str = "/artifactory/api/migration/metrics";

/// Package types the migration service accepts.
pub const SUPPORTED_TYPES: &[&str] = &[
    "maven", "gradle", "ivy", "sbt", "npm", "pypi", "nuget", "docker", "helm", "go", "generic",
    "debian", "rpm", "conan", "cargo", "gems", "composer",
];
/// Actions a repository run can be started with.
pub const ACTIONS: &[&str] = &["dryrun", "migrate"];

/// Concurrent runs the service would allow; also the worker pool size.
const MAX_MIGRATIONS: u64 = 4;
const QUEUE_CAPACITY: u64 = 100;
/// Percentages above which the service throttles.
const CPU_THRESHOLD: f64 = 90.0;
const MEMORY_THRESHOLD: f64 = 90.0;

pub const NOT_STARTED: &str = "NOT_STARTED";
pub const DRYRUN_COMPLETED: &str = "DRYRUN_COMPLETED";
pub const COMPLETED: &str = "COMPLETED";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{BASE}/supported-types"), get(supported_types))
        .route(&format!("{BASE}/jobs/{{job}}"), delete(delete_job))
        .route(&format!("{BASE}/jobs/{{job}}/status"), get(job_status))
        .route(&format!("{BASE}/{{ptype}}/list"), get(list))
        .route(&format!("{BASE}/{{ptype}}/repositories"), get(repositories))
        .route(
            &format!("{BASE}/{{ptype}}/repositories/{{repo}}"),
            delete(cancel_repo),
        )
        .route(
            &format!("{BASE}/{{ptype}}/repositories/{{repo}}/status"),
            get(repo_status),
        )
        .route(
            &format!("{BASE}/{{ptype}}/repositories/{{repo}}/validate"),
            get(validate),
        )
        .route(
            &format!("{BASE}/{{ptype}}/repositories/{{repo}}/report"),
            get(report),
        )
        .route(
            &format!("{BASE}/{{ptype}}/repositories/{{repo}}/{{action}}"),
            post(action),
        )
        .route(
            &format!("{BASE}/{{ptype}}/repositories/{{repo}}/actions/{{action}}"),
            post(action),
        )
        .route(&format!("{METRICS}/backpressure"), get(backpressure))
        .route(&format!("{METRICS}/health"), get(health))
        .route(&format!("{METRICS}/thread-pool"), get(thread_pool))
}

// ---------------------------------------------------------------- errors --

/// A failed migration-API request: `{"error": "..."}`, as the original's
/// migration service answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigError {
    pub status: StatusCode,
    pub message: String,
}

impl MigError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

impl From<arsenal_store::Error> for MigError {
    fn from(e: arsenal_store::Error) -> Self {
        tracing::warn!("migration jobs query failed: {e}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
    }
}

impl IntoResponse for MigError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

type MigResult<T> = std::result::Result<T, MigError>;

fn require_admin(user: &AuthExtension) -> MigResult<()> {
    match unscoped_admin_refusal(user) {
        Some(msg) => Err(MigError::new(StatusCode::FORBIDDEN, msg)),
        None => Ok(()),
    }
}

// ----------------------------------------------------------- pure logic --

/// What a `POST .../repositories/<repo>/<action>` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    DryRun,
    Migrate,
    Resume,
}

/// Parse an action name; an unknown one is the `400` naming the supported
/// actions.
pub fn parse_action(name: &str) -> MigResult<Action> {
    match name.to_ascii_lowercase().as_str() {
        "dryrun" => Ok(Action::DryRun),
        "migrate" => Ok(Action::Migrate),
        "resume" => Ok(Action::Resume),
        _ => Err(MigError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "Unsupported action '{name}'. Supported actions: {}",
                ACTIONS.join(", ")
            ),
        )),
    }
}

/// The status a run finishes with (they all finish at once).
pub fn finished_status(dry_run: bool) -> &'static str {
    if dry_run {
        DRYRUN_COMPLETED
    } else {
        COMPLETED
    }
}

/// Whether a run in `status` can be resumed.
pub fn resumable(status: &str) -> bool {
    matches!(status, "CANCELLED" | "FAILED")
}

/// Whether a run in `status` is still active (can be cancelled).
pub fn active(status: &str) -> bool {
    matches!(status, "ACCEPTED" | "RUNNING" | "IN_PROGRESS")
}

/// The package type of the path, case-insensitive, if the service takes it.
pub fn package_type(raw: &str) -> MigResult<String> {
    let t = raw.to_ascii_lowercase();
    if SUPPORTED_TYPES.contains(&t.as_str()) {
        Ok(t)
    } else {
        Err(MigError::new(
            StatusCode::BAD_REQUEST,
            format!("Unsupported package type '{raw}'"),
        ))
    }
}

/// `limit` and `offset` of a list request (default 50 / 0, limit capped).
pub fn paging(params: &HashMap<String, String>) -> (i64, i64) {
    let num = |k: &str| params.get(k).and_then(|v| v.trim().parse::<i64>().ok());
    let limit = num("limit").filter(|n| *n > 0).unwrap_or(50).min(1000);
    let offset = num("offset").filter(|n| *n >= 0).unwrap_or(0);
    (limit, offset)
}

/// One recorded run.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct Job {
    pub job_id: String,
    pub package_type: String,
    pub repo_key: String,
    pub repo_type: String,
    pub migration_type: String,
    pub dry_run: bool,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

fn millis(t: Option<DateTime<Utc>>) -> Value {
    t.map_or(Value::Null, |t| json!(t.timestamp_millis()))
}

impl Job {
    pub fn list_entry(&self) -> Value {
        json!({
            "sourceRepositoryName": self.repo_key,
            "migrationJobId": self.job_id,
            "packageType": self.package_type,
            "repoType": self.repo_type,
            "migrationType": self.migration_type,
            "dryRun": self.dry_run,
            "status": self.status,
            "startTime": self.created_at.timestamp_millis(),
            "endTime": millis(self.finished_at),
        })
    }

    pub fn status_body(&self) -> Value {
        json!({
            "jobId": self.job_id,
            "packageType": self.package_type,
            "repositoryName": self.repo_key,
            "dryRun": self.dry_run,
            "status": self.status,
            "startTime": self.created_at.timestamp_millis(),
            "endTime": millis(self.finished_at),
        })
    }

    pub fn report(&self) -> Value {
        json!({
            "migrationJobId": self.job_id,
            "packageType": self.package_type,
            "sourceRepositoryName": self.repo_key,
            "repoType": self.repo_type,
            "migrationType": self.migration_type,
            "dryRun": self.dry_run,
            "status": self.status,
            "startTime": self.created_at.timestamp_millis(),
            "endTime": millis(self.finished_at),
            // The layout is already native: nothing to move, nothing failed.
            "totalArtifacts": 0,
            "migratedArtifacts": 0,
            "failedArtifacts": 0,
            "errors": [],
        })
    }
}

/// The `migrationType` recorded for a repository of `repo_type`.
pub fn migration_type(repo_type: &str) -> String {
    format!("{}_IN_PLACE", repo_type.to_ascii_uppercase())
}

/// Resource readings the metrics answer from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Load {
    /// Percent of the machine's CPUs busy (1-minute load average).
    pub cpu: f64,
    /// Percent of the machine's memory this process holds.
    pub memory: f64,
    pub threads: u64,
}

impl Load {
    pub fn throttling(&self) -> bool {
        self.cpu > CPU_THRESHOLD || self.memory > MEMORY_THRESHOLD
    }

    fn status(&self) -> StatusCode {
        if self.throttling() {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::OK
        }
    }

    pub fn backpressure(&self) -> Value {
        json!({
            "activeMigrations": 0,
            "maxMigrations": MAX_MIGRATIONS,
            "throttling": self.throttling(),
            "cpuLoad": round(self.cpu),
            "cpuThreshold": CPU_THRESHOLD,
            "memoryUsage": round(self.memory),
            "memoryThreshold": MEMORY_THRESHOLD,
            "healthStatus": if self.throttling() { "OVERLOADED" } else { "HEALTHY" },
        })
    }

    pub fn health(&self) -> Value {
        let mut warnings = Vec::new();
        if self.cpu > CPU_THRESHOLD {
            // `%` appended, not formatted: a message, not a LIKE pattern.
            let mut w = format!(
                "CPU load {:.1}% exceeds threshold {CPU_THRESHOLD}",
                self.cpu
            );
            w.push('%');
            warnings.push(w);
        }
        if self.memory > MEMORY_THRESHOLD {
            let mut w = format!(
                "Memory usage {:.1}% exceeds threshold {MEMORY_THRESHOLD}",
                self.memory
            );
            w.push('%');
            warnings.push(w);
        }
        let (status, message) = if self.throttling() {
            ("UNHEALTHY", "Migration service is under backpressure")
        } else {
            ("HEALTHY", "Migration service is healthy")
        };
        json!({
            "status": status,
            "message": message,
            "backpressureActive": self.throttling(),
            "cpuLoad": round(self.cpu),
            "memoryUsage": round(self.memory),
            "activeThreads": 0,
            "maxThreads": MAX_MIGRATIONS,
            "queueSize": 0,
            "queueCapacity": QUEUE_CAPACITY,
            "warnings": warnings,
        })
    }

    pub fn thread_pool(&self) -> Value {
        json!({
            "corePoolSize": MAX_MIGRATIONS,
            "maxPoolSize": MAX_MIGRATIONS,
            "activeThreads": 0,
            "poolSize": 0,
            "queueSize": 0,
            "queueCapacity": QUEUE_CAPACITY,
            "processThreads": self.threads,
            "healthStatus": if self.throttling() { "OVERLOADED" } else { "HEALTHY" },
        })
    }
}

fn round(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Parse the first field of `/proc/loadavg` into a CPU percentage.
pub fn cpu_percent(loadavg: &str, cpus: usize) -> f64 {
    let one = loadavg
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0);
    (one / cpus.max(1) as f64 * 100.0).clamp(0.0, 100.0)
}

/// The kB value of `key` in a `/proc` status-style file.
pub fn proc_kb(text: &str, key: &str) -> Option<f64> {
    text.lines()
        .find_map(|l| l.strip_prefix(key))
        .and_then(|rest| rest.trim_start_matches(':').split_whitespace().next())
        .and_then(|v| v.parse::<f64>().ok())
}

/// This process's load, from `/proc` where there is one (zero elsewhere).
fn current_load() -> Load {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let status = read("/proc/self/status");
    let memory = match (
        proc_kb(&status, "VmRSS"),
        proc_kb(&read("/proc/meminfo"), "MemTotal"),
    ) {
        (Some(rss), Some(total)) if total > 0.0 => rss / total * 100.0,
        _ => 0.0,
    };
    Load {
        cpu: cpu_percent(&read("/proc/loadavg"), cpus),
        memory,
        threads: proc_kb(&status, "Threads").unwrap_or(0.0) as u64,
    }
}

// ---------------------------------------------------------------- store --

/// A `SELECT` of every job column from `compat_migration_jobs`, followed by
/// `$rest` (a literal, so the query stays a `&'static str`).
macro_rules! job_select {
    ($rest:literal) => {
        concat!(
            "SELECT job_id, package_type, repo_key, repo_type, migration_type, dry_run, ",
            "status, created_at, finished_at FROM compat_migration_jobs ",
            $rest
        )
    };
}

async fn latest_job(
    state: &SharedState,
    ptype: &str,
    repo: &str,
) -> Result<Option<Job>, arsenal_store::Error> {
    arsenal_store::query_as::<_, Job>(job_select!(
        "\
         WHERE package_type = $1 AND repo_key = $2 ORDER BY created_at DESC LIMIT 1"
    ))
    .bind(ptype)
    .bind(repo)
    .fetch_optional(&state.db)
    .await
}

async fn job_by_id(state: &SharedState, job: &str) -> Result<Option<Job>, arsenal_store::Error> {
    arsenal_store::query_as::<_, Job>(job_select!("WHERE job_id = $1"))
        .bind(job)
        .fetch_optional(&state.db)
        .await
}

/// The repository's type (`local`/`remote`/`virtual`), if it exists.
async fn repo_type_of(
    state: &SharedState,
    repo: &str,
) -> Result<Option<String>, arsenal_store::Error> {
    let t: Option<String> =
        arsenal_store::query_scalar("SELECT repo_type::text FROM repositories WHERE key = $1")
            .bind(repo)
            .fetch_optional(&state.db)
            .await?;
    Ok(t.map(|t| if t == "staging" { "local".into() } else { t }))
}

fn unknown_repo(repo: &str) -> MigError {
    MigError::new(
        StatusCode::NOT_FOUND,
        format!("Repository '{repo}' was not found"),
    )
}

// ------------------------------------------------------------- handlers --

type Params = Query<HashMap<String, String>>;

async fn supported_types(CompatUser(user): CompatUser) -> MigResult<Json<Value>> {
    require_admin(&user)?;
    Ok(Json(json!({ "supportedTypes": SUPPORTED_TYPES })))
}

async fn repo_status(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((ptype, repo)): Path<(String, String)>,
) -> MigResult<Json<Value>> {
    require_admin(&user)?;
    let ptype = package_type(&ptype)?;
    Ok(Json(match latest_job(&state, &ptype, &repo).await? {
        Some(job) => job.status_body(),
        None => json!({ "repositoryName": repo, "packageType": ptype, "status": NOT_STARTED }),
    }))
}

async fn validate(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((ptype, repo)): Path<(String, String)>,
) -> MigResult<Json<Value>> {
    require_admin(&user)?;
    let ptype = package_type(&ptype)?;
    let repo_type = repo_type_of(&state, &repo)
        .await?
        .ok_or_else(|| unknown_repo(&repo))?;
    Ok(Json(json!({
        "repositoryName": repo,
        "packageType": ptype,
        "repoType": repo_type,
        "valid": true,
        "errors": [],
        "warnings": [],
    })))
}

async fn report(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((ptype, repo)): Path<(String, String)>,
) -> MigResult<Json<Value>> {
    require_admin(&user)?;
    let ptype = package_type(&ptype)?;
    match latest_job(&state, &ptype, &repo).await? {
        Some(job) => Ok(Json(job.report())),
        None => Err(MigError::new(
            StatusCode::NOT_FOUND,
            format!("No migration report found for repository '{repo}'"),
        )),
    }
}

async fn action(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(params): Path<HashMap<String, String>>,
) -> MigResult<Response> {
    require_admin(&user)?;
    let get = |k: &str| params.get(k).cloned().unwrap_or_default();
    let (raw_type, repo) = (get("ptype"), get("repo"));
    let action = parse_action(&get("action"))?;
    let ptype = package_type(&raw_type)?;
    if action == Action::Resume {
        return Err(resume_refusal(&state, &ptype, &repo).await);
    }
    let repo_type = repo_type_of(&state, &repo)
        .await?
        .ok_or_else(|| unknown_repo(&repo))?;
    let dry_run = action == Action::DryRun;
    let job_id = uuid::Uuid::new_v4().to_string();
    arsenal_store::query(
        "INSERT INTO compat_migration_jobs \
         (job_id, package_type, repo_key, repo_type, migration_type, dry_run, status, finished_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, now())",
    )
    .bind(&job_id)
    .bind(&ptype)
    .bind(&repo)
    .bind(&repo_type)
    .bind(migration_type(&repo_type))
    .bind(dry_run)
    .bind(finished_status(dry_run))
    .execute(&state.db)
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "jobId": job_id,
            "packageType": ptype,
            "repositoryName": repo,
            "dryRun": dry_run,
            "status": "ACCEPTED",
        })),
    )
        .into_response())
}

/// The answer to `resume` of `repo`'s runs: always a refusal, since no run
/// is ever cancelled or failed here. Shared with the npm strict-layout job
/// API (`compat::later::npm_layout`), whose static `npm` route shadows this
/// router's `:ptype` one.
pub async fn resume_refusal(state: &SharedState, ptype: &str, repo: &str) -> MigError {
    match latest_job(state, ptype, repo).await {
        Err(e) => e.into(),
        Ok(latest) => resume_answer(repo, latest.map(|job| job.status).as_deref()),
    }
}

/// `resume_refusal` for the status of `repo`'s latest run (`None`: no run).
pub fn resume_answer(repo: &str, latest: Option<&str>) -> MigError {
    match latest {
        Some(status) if resumable(status) => unreachable_resume(),
        Some(status) => MigError::new(
            StatusCode::CONFLICT,
            format!("Migration of repository '{repo}' cannot be resumed: its last run is {status}"),
        ),
        None => MigError::new(
            StatusCode::CONFLICT,
            format!("No cancelled or failed migration of repository '{repo}' to resume"),
        ),
    }
}

/// No run is ever cancelled or failed here, so a resumable run cannot
/// exist; should one appear, refuse it rather than pretend to resume.
fn unreachable_resume() -> MigError {
    MigError::new(
        StatusCode::CONFLICT,
        "Resuming a migration is not supported on this instance",
    )
}

async fn job_status(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(job): Path<String>,
) -> MigResult<Json<Value>> {
    require_admin(&user)?;
    job_by_id(&state, &job)
        .await?
        .map(|j| Json(j.status_body()))
        .ok_or_else(|| unknown_job(&job))
}

fn unknown_job(job: &str) -> MigError {
    MigError::new(
        StatusCode::NOT_FOUND,
        format!("Migration job '{job}' was not found"),
    )
}

async fn delete_job(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(job): Path<String>,
) -> MigResult<Response> {
    require_admin(&user)?;
    match job_by_id(&state, &job).await? {
        None => Err(unknown_job(&job)),
        Some(j) if !active(&j.status) => Err(MigError::new(
            StatusCode::BAD_REQUEST,
            format!("No active migration found for job '{job}'"),
        )),
        Some(_) => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

async fn cancel_repo(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((ptype, repo)): Path<(String, String)>,
) -> MigResult<Response> {
    require_admin(&user)?;
    let ptype = package_type(&ptype)?;
    match latest_job(&state, &ptype, &repo).await? {
        Some(j) if active(&j.status) => Ok(StatusCode::NO_CONTENT.into_response()),
        _ => Err(MigError::new(
            StatusCode::NOT_FOUND,
            format!("No active migration found for repository '{repo}'"),
        )),
    }
}

async fn list(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(ptype): Path<String>,
    Query(params): Params,
) -> MigResult<Json<Value>> {
    require_admin(&user)?;
    let ptype = package_type(&ptype)?;
    let (limit, offset) = paging(&params);
    let total: i64 = arsenal_store::query_scalar(
        "SELECT count(*) FROM compat_migration_jobs WHERE package_type = $1",
    )
    .bind(&ptype)
    .fetch_one(&state.db)
    .await?;
    let jobs = arsenal_store::query_as::<_, Job>(job_select!(
        "WHERE package_type = $1 \
         ORDER BY created_at DESC, job_id LIMIT $2 OFFSET $3"
    ))
    .bind(&ptype)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;
    let data: Vec<Value> = jobs.iter().map(Job::list_entry).collect();
    Ok(Json(json!({
        "data": data,
        "totalCount": total,
        "hasMore": offset + (jobs.len() as i64) < total,
    })))
}

async fn repositories(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(ptype): Path<String>,
    Query(params): Params,
) -> MigResult<Json<Value>> {
    require_admin(&user)?;
    let ptype = package_type(&ptype)?;
    let repo_type = params
        .get("repoType")
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            MigError::new(
                StatusCode::BAD_REQUEST,
                "Required request parameter 'repoType' is not present",
            )
        })?;
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT r.key, COALESCE((SELECT j.status FROM compat_migration_jobs j \
             WHERE j.package_type = $1 AND j.repo_key = r.key \
             ORDER BY j.created_at DESC LIMIT 1), $3) \
         FROM repositories r \
         WHERE r.format::text = $1 \
           AND (CASE WHEN r.repo_type::text = 'staging' THEN 'local' ELSE r.repo_type::text END) = $2 \
         ORDER BY r.key",
    )
    .bind(&ptype)
    .bind(&repo_type)
    .bind(NOT_STARTED)
    .fetch_all(&state.db)
    .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|(key, status)| {
            json!({
                "repositoryName": key,
                "packageType": ptype,
                "repoType": repo_type,
                "status": status,
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

async fn metric(
    user: &AuthExtension,
    body: fn(&Load) -> Value,
    gated: bool,
) -> MigResult<Response> {
    require_admin(user)?;
    let load = current_load();
    let status = if gated { load.status() } else { StatusCode::OK };
    Ok((status, Json(body(&load))).into_response())
}

async fn backpressure(CompatUser(user): CompatUser) -> MigResult<Response> {
    metric(&user, Load::backpressure, true).await
}

async fn health(CompatUser(user): CompatUser) -> MigResult<Response> {
    metric(&user, Load::health, true).await
}

async fn thread_pool(CompatUser(user): CompatUser) -> MigResult<Response> {
    metric(&user, Load::thread_pool, false).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_parse_and_unknown_names_the_supported_ones() {
        assert_eq!(parse_action("dryrun").unwrap(), Action::DryRun);
        assert_eq!(parse_action("DryRun").unwrap(), Action::DryRun);
        assert_eq!(parse_action("migrate").unwrap(), Action::Migrate);
        assert_eq!(parse_action("resume").unwrap(), Action::Resume);
        let e = parse_action("pause").unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.message.contains("dryrun") && e.message.contains("migrate"));
    }

    #[test]
    fn resume_is_always_a_409_refusal() {
        for latest in [
            None,
            Some(COMPLETED),
            Some(DRYRUN_COMPLETED),
            Some("CANCELED"),
        ] {
            assert_eq!(resume_answer("r", latest).status, StatusCode::CONFLICT);
        }
        assert_eq!(
            resume_answer("r", None).message,
            "No cancelled or failed migration of repository 'r' to resume"
        );
        assert_eq!(
            resume_answer("r", Some(COMPLETED)).message,
            "Migration of repository 'r' cannot be resumed: its last run is COMPLETED"
        );
    }

    #[test]
    fn run_states() {
        assert_eq!(finished_status(true), DRYRUN_COMPLETED);
        assert_eq!(finished_status(false), COMPLETED);
        assert!(!resumable(DRYRUN_COMPLETED));
        assert!(resumable("CANCELLED") && resumable("FAILED"));
        assert!(!active(DRYRUN_COMPLETED) && !active(COMPLETED));
        assert!(active("ACCEPTED"));
        assert_eq!(migration_type("local"), "LOCAL_IN_PLACE");
    }

    #[test]
    fn package_types() {
        assert_eq!(package_type("NPM").unwrap(), "npm");
        assert!(SUPPORTED_TYPES.contains(&"npm"));
        assert_eq!(
            package_type("nosuch").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn paging_defaults_and_bounds() {
        let p = |pairs: &[(&str, &str)]| {
            paging(
                &pairs
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            )
        };
        assert_eq!(p(&[]), (50, 0));
        assert_eq!(p(&[("limit", "200"), ("offset", "5")]), (200, 5));
        assert_eq!(p(&[("limit", "0"), ("offset", "-1")]), (50, 0));
        assert_eq!(p(&[("limit", "99999")]), (1000, 0));
    }

    fn job() -> Job {
        Job {
            job_id: "j1".into(),
            package_type: "npm".into(),
            repo_key: "r".into(),
            repo_type: "local".into(),
            migration_type: migration_type("local"),
            dry_run: true,
            status: DRYRUN_COMPLETED.into(),
            created_at: Utc::now(),
            finished_at: Some(Utc::now()),
        }
    }

    #[test]
    fn job_bodies() {
        let j = job();
        let e = j.list_entry();
        assert_eq!(e["sourceRepositoryName"], "r");
        assert_eq!(e["migrationJobId"], "j1");
        assert_eq!(e["repoType"], "local");
        assert!(e["migrationType"].is_string());
        assert_eq!(j.status_body()["status"], DRYRUN_COMPLETED);
        let r = j.report();
        assert_eq!(r["migrationJobId"], "j1");
        assert_eq!(r["dryRun"], true);
        assert_eq!(r["packageType"], "npm");
    }

    #[test]
    fn load_parsing() {
        assert_eq!(cpu_percent("2.00 1.00 0.50 1/100 42", 4), 50.0);
        assert_eq!(cpu_percent("", 4), 0.0);
        assert_eq!(cpu_percent("64.0 1 1", 2), 100.0);
        let status = "Name:\tx\nVmRSS:\t  2048 kB\nThreads:\t12\n";
        assert_eq!(proc_kb(status, "VmRSS"), Some(2048.0));
        assert_eq!(proc_kb(status, "Threads"), Some(12.0));
        assert_eq!(proc_kb(status, "MemTotal"), None);
    }

    #[test]
    fn metrics_healthy_and_throttling() {
        let ok = Load {
            cpu: 10.0,
            memory: 20.0,
            threads: 8,
        };
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.backpressure()["throttling"], false);
        assert_eq!(ok.backpressure()["healthStatus"], "HEALTHY");
        assert_eq!(ok.health()["status"], "HEALTHY");
        assert!(ok.health()["warnings"].as_array().unwrap().is_empty());
        assert!(ok.thread_pool()["corePoolSize"].is_number());

        let hot = Load {
            cpu: 95.0,
            memory: 20.0,
            threads: 8,
        };
        assert_eq!(hot.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(hot.backpressure()["throttling"], true);
        assert_eq!(hot.backpressure()["healthStatus"], "OVERLOADED");
        assert_eq!(hot.health()["status"], "UNHEALTHY");
        assert_eq!(hot.health()["backpressureActive"], true);
        assert_eq!(hot.health()["warnings"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn error_body_is_error_field() {
        let resp = MigError::new(StatusCode::NOT_FOUND, "x").into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
}
