//! Tenant-scoped immutable model snapshots. No external evaluator is needed.
mod hf;
mod upload;
pub(super) use upload::ticket_router;
mod pull;
mod scan;
pub(crate) mod storage;
use super::{
    db::{digest, literal, sha, unavailable, ApiResult, Db},
    files, Code, Extension, Identity, Json, Router, State,
};
use axum::{
    extract::Path,
    routing::{get, post},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::Semaphore;
use uuid::Uuid;

const SNAPSHOTS: &str = "modelSnapshots";
const JOBS: &str = "modelSyncs";
static TRANSFERS: Semaphore = Semaphore::const_new(3);
const TIMEOUT: Duration = Duration::from_secs(6 * 3600);

pub(super) fn router() -> Router<Db> {
    Router::new()
        .route("/api/v1/models/sources", get(sources))
        .route("/api/v1/models/sync", post(start))
        .route("/api/v1/models/sync/{id}", get(status).delete(cancel))
        .route("/api/v1/models/catalog/{repo}", get(catalog))
        .route("/api/v1/models/snapshots/{id}", get(manifest))
        .route("/api/v1/models/snapshots/{id}/manifest", get(raw_manifest))
        .route("/api/v1/models/snapshots/{id}/decision", post(decide))
        .route("/api/v1/models/snapshots/{id}/evidence", post(evidence))
        .merge(hf::router())
        .merge(upload::router())
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Request {
    repository: String,
    source: String,
    model: String,
    revision: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    path: String,
    size: u64,
    sha256: String,
    oid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    lfs: Option<Value>,
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    schema: String,
    endpoint: String,
    model: String,
    commit: String,
    files: Vec<Entry>,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    repository: String,
    path: String,
    sha256: String,
    id: String,
    manifest: Manifest,
    metadata: Value,
    state: String,
    created: String,
    /// Preserve the publication order on revocation so main cannot silently roll back.
    published: Option<String>,
    #[serde(default)]
    imported_by: String,
    decisions: Vec<Value>,
    evidence: Vec<Value>,
}
impl Snapshot {
    fn summary(&self) -> Value {
        json!({"id":self.id,"repository":self.repository,"model":self.path,"commit":self.manifest.commit,
        "sha256":self.sha256,"metadata":self.metadata,"state":self.state,"created":self.created,
        "files":self.manifest.files.len(),"bytes":self.manifest.files.iter().map(|f| f.size).sum::<u64>()})
    }
}
fn commit(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn snapshot_id(repo: &str, model: &str, rev: &str) -> String {
    sha(format!("{repo}/{model}/{rev}"))
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}
fn require_read(user: &Identity, repo: &str) -> ApiResult<()> {
    if !files::valid_repo(repo) {
        return Err(Code::BAD_REQUEST);
    }
    user.allows(repo, "read")
        .then_some(())
        .ok_or(Code::NOT_FOUND)
}

// Preserve the exact RDF literal for compare-and-swap updates, including field order.
async fn load<T: serde::de::DeserializeOwned>(
    db: &Db,
    table: &str,
    id: &str,
) -> ApiResult<(String, T)> {
    let g = format!("{}{table}", db.ns);
    let rows = db
        .select(&format!(
            "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{g}/{}> a:value ?v }} }} LIMIT 2",
            sha(id)
        ))
        .await?;
    if rows.is_empty() {
        return Err(Code::NOT_FOUND);
    }
    if rows.len() != 1 {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    let raw = rows[0].get("v").ok_or(Code::SERVICE_UNAVAILABLE)?;
    let v: Value = serde_json::from_str(raw).map_err(unavailable)?;
    if v["key"] != id || !v["version"].is_string() {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    Ok((
        raw.clone(),
        serde_json::from_value(v["data"].clone()).map_err(unavailable)?,
    ))
}
async fn snapshot(db: &Db, user: &Identity, id: &str) -> ApiResult<(String, Snapshot)> {
    let (raw, s) = load::<Snapshot>(db, SNAPSHOTS, id).await?;
    require_read(user, &s.repository)?;
    if s.id != id
        || s.path != s.manifest.model
        || snapshot_id(&s.repository, &s.path, &s.manifest.commit) != id
        || sha(serde_json::to_vec(&s.manifest).map_err(unavailable)?) != s.sha256
    {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    if !user.admin && s.state != "released" {
        return Err(Code::NOT_FOUND);
    }
    Ok((raw, s))
}
async fn snapshots(db: &Db, repo: &str, model: Option<&str>) -> ApiResult<Vec<Snapshot>> {
    let g = format!("{}{SNAPSHOTS}", db.ns);
    let path = model
        .map(|s| format!("; a:path {}", literal(s)))
        .unwrap_or_default();
    let rows=db.select(&format!("SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s a:repository {} {path} ; a:value ?v }} }} LIMIT 1001",literal(repo))).await?;
    if rows.len() > 1000 {
        return Err(Code::PAYLOAD_TOO_LARGE);
    }
    let mut list = Vec::new();
    for row in rows {
        let rec: Value = serde_json::from_str(row.get("v").ok_or(Code::SERVICE_UNAVAILABLE)?)
            .map_err(unavailable)?;
        let s: Snapshot = serde_json::from_value(rec["data"].clone()).map_err(unavailable)?;
        if s.repository != repo || model.is_some_and(|m| m != s.path) || s.id != rec["key"] {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        list.push(s);
    }
    list.sort_by(|a, b| b.created.cmp(&a.created));
    Ok(list)
}
async fn catalog(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(repo): Path<String>,
) -> ApiResult<Json<Vec<Value>>> {
    require_read(&user, &repo)?;
    Ok(Json(
        snapshots(&db, &repo, None)
            .await?
            .iter()
            .filter(|s| user.admin || s.state == "released")
            .map(Snapshot::summary)
            .collect(),
    ))
}
// Hash this body directly. A consumer does not have to reproduce our JSON serialization.
async fn raw_manifest(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(id): Path<String>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let (_, s) = snapshot(&db, &user, &id).await?;
    Ok(([("x-checksum-sha256", s.sha256)], Json(s.manifest)))
}
async fn manifest(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Snapshot>> {
    Ok(Json(snapshot(&db, &user, &id).await?.1))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    expected_decisions: usize,
    sha256: String,
    state: String,
}
async fn decide(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(id): Path<String>,
    Json(d): Json<Decision>,
) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let (raw, mut s) = snapshot(&db, &user, &id).await?;
    if s.decisions.len() != d.expected_decisions
        || s.sha256 != d.sha256
        || !matches!(
            (s.state.as_str(), d.state.as_str()),
            ("review" | "revoked", "released") | ("released" | "review", "revoked")
        )
    {
        return Err(Code::CONFLICT);
    }
    let at = now();
    if d.state == "released" {
        s.published = Some(at.clone())
    }
    s.decisions
        .push(json!({"actor":user.name,"at":at,"state":d.state}));
    s.state = d.state;
    db.write(SNAPSHOTS, &id, Some(&raw), &json!(s)).await?;
    Ok(Json(s.summary()))
}

// A caller may attach a report digest. This never grants access or changes a release.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    sha256: String,
    report_sha256: String,
    profile: String,
}
async fn evidence(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(id): Path<String>,
    Json(r): Json<Report>,
) -> ApiResult<Code> {
    let (raw, mut s) = snapshot(&db, &user, &id).await?;
    if !user.allows(&s.repository, "write") {
        return Err(Code::FORBIDDEN);
    }
    if !digest(&r.report_sha256) || !files::valid_repo(&r.profile) {
        return Err(Code::BAD_REQUEST);
    }
    if s.sha256 != r.sha256 {
        return Err(Code::CONFLICT);
    }
    if s.evidence.iter().any(|e| {
        e["actor"] == user.name
            && e["report_sha256"] == r.report_sha256
            && e["profile"] == r.profile
    }) {
        return Ok(Code::NO_CONTENT);
    }
    if s.evidence.len() >= 128 {
        return Err(Code::CONFLICT);
    }
    s.evidence.push(json!({"actor":user.name,"at":now(),"profile":r.profile,"report_sha256":r.report_sha256,"sha256":r.sha256}));
    db.write(SNAPSHOTS, &id, Some(&raw), &json!(s)).await?;
    Ok(Code::NO_CONTENT)
}

#[derive(Clone, Serialize, Deserialize)]
struct Job {
    id: String,
    repository: String,
    path: String,
    sha256: String,
    request: Request,
    actor: String,
    state: String,
    started: i64,
    completed: usize,
    total: usize,
    bytes: u64,
    #[serde(default)]
    reused: usize,
    snapshot: Option<String>,
    error: Option<String>,
}
impl Job {
    async fn save(&self, db: &Db) -> ApiResult<()> {
        let (raw, old) = load::<Job>(db, JOBS, &self.id).await?;
        if old.state != "running"
            && !(old.state == "publishing" && matches!(self.state.as_str(), "completed" | "failed"))
        {
            return Err(Code::CONFLICT);
        }
        db.write(JOBS, &self.id, Some(&raw), &json!(self)).await
    }
}
async fn sources(Extension(user): Extension<Identity>) -> ApiResult<Json<Vec<Value>>> {
    user.require_admin()?;
    Ok(Json(pull::sources()?.iter().map(|s| s.public()).collect()))
}
async fn start(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(req): Json<Request>,
) -> ApiResult<(Code, Json<Job>)> {
    user.require_admin()?;
    let source = pull::validate(&req)?;
    let permit = TRANSFERS
        .try_acquire()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let id = Uuid::new_v4().to_string();
    let job = Job {
        id: id.clone(),
        repository: req.repository.clone(),
        path: req.model.clone(),
        sha256: sha(&id),
        actor: user.name,
        request: req,
        state: "running".into(),
        started: Utc::now().timestamp(),
        completed: 0,
        total: 0,
        bytes: 0,
        reused: 0,
        snapshot: None,
        error: None,
    };
    db.write(JOBS, &id, None, &json!(job)).await?;
    let reply = job.clone();
    tokio::spawn(async move {
        let _permit = permit;
        let mut job = job;
        let result = tokio::time::timeout(TIMEOUT, pull::sync(&db, &mut job, source)).await;
        match result {
            Ok(Ok(id)) => {
                job.state = "completed".into();
                job.snapshot = Some(id);
            }
            res => {
                job.state = "failed".into();
                job.error = Some(
                    match res {
                        Ok(Err(reason)) => reason,
                        _ => "Transfer timed out",
                    }
                    .into(),
                );
            }
        }
        let _ = job.save(&db).await;
    });
    Ok((Code::ACCEPTED, Json(reply)))
}
async fn status(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Job>> {
    user.require_admin()?;
    let (_, mut job) = load::<Job>(&db, JOBS, &id).await?;
    if matches!(job.state.as_str(), "running" | "publishing")
        && Utc::now().timestamp() - job.started > TIMEOUT.as_secs() as i64
    {
        job.state = "failed".into();
        job.error = Some("Transfer expired. Start a new sync.".into());
        job.save(&db).await?;
    }
    Ok(Json(job))
}
async fn cancel(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(id): Path<String>,
) -> ApiResult<Code> {
    user.require_admin()?;
    for _ in 0..4 {
        let (raw, mut job) = load::<Job>(&db, JOBS, &id).await?;
        if job.state == "cancelled" {
            return Ok(Code::NO_CONTENT);
        }
        if job.state != "running" {
            return Err(Code::CONFLICT);
        }
        job.state = "cancelled".into();
        match db.write(JOBS, &id, Some(&raw), &json!(job)).await {
            Err(Code::CONFLICT) => continue,
            other => return other.map(|_| Code::NO_CONTENT),
        }
    }
    Err(Code::CONFLICT)
}

// Every ingress path creates the same immutable, initially private snapshot.
async fn record(
    db: &Db,
    repository: &str,
    actor: &str,
    manifest: Manifest,
    metadata: Value,
) -> ApiResult<String> {
    let id = snapshot_id(repository, &manifest.model, &manifest.commit);
    let s = Snapshot {
        repository: repository.into(),
        path: manifest.model.clone(),
        sha256: sha(serde_json::to_vec(&manifest).map_err(unavailable)?),
        id: id.clone(),
        manifest,
        metadata,
        state: "review".into(),
        created: now(),
        published: None,
        imported_by: actor.into(),
        decisions: vec![],
        evidence: vec![],
    };
    match db.write(SNAPSHOTS, &id, None, &json!(s)).await {
        Ok(()) => (),
        Err(Code::CONFLICT) => {
            let (_, old) = load::<Snapshot>(db, SNAPSHOTS, &id).await?;
            if old.sha256 != s.sha256 {
                return Err(Code::CONFLICT);
            }
        }
        Err(e) => return Err(e),
    }
    Ok(id)
}
