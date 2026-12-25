//! Replication runs (PLAN-core 2.6.3; REQ-AF-REPOS-019 022 023).
//!
//! - `POST api/replication/execute/<key>` answers `202` and runs the
//!   replication of `<key>` in the background (a [`super::super::tasks`]
//!   entry):
//!   - **push** (local source): every selected file goes to each target. A
//!     target URL that is this instance itself ([`self_source`]) is written
//!     in-process with an internal `PUT` through the compat content path, as
//!     the target's configured user, so the target's permissions, patterns
//!     and checksum bookkeeping hold exactly as for a client; properties
//!     follow with `syncProperties` and target files missing from the source
//!     are deleted with `syncDeletes`. Other targets get an HTTP `PUT` (with
//!     `X-Checksum-*`) through the fork's SSRF-guarded upstream client;
//!   - **pull** (remote, no url): a self remote copies every selected source
//!     file into its cache ([`self_upstream::prepare`]); another remote lists
//!     its upstream's `api/storage/<key>?list&deep=1` and fetches each file
//!     through the native proxy, which caches it.
//! - **cron**: [`spawn_scheduler`] runs enabled replications whose
//!   `cronExp` came due since its previous tick.
//! - **event pull**: [`on_deploy`] (called after a successful compat
//!   deploy) copies the deployed path into the cache of every remote with
//!   `enableEventReplication` whose self upstream is that repository.
//!
//! The source is read straight from storage (as the system, like the
//! original's replication); only the write side carries a user.
//!
//! [`self_source`]: crate::compat::self_upstream::self_source
//! [`self_upstream::prepare`]: crate::compat::self_upstream::prepare

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use axum::{
    body::{Body, Bytes},
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    Json, Router,
};
use base64::Engine;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatAuthState};
use crate::compat::content::policy::{ant_match, split_patterns};
use crate::compat::error::ArtifactoryError;
use crate::compat::self_upstream::{self, SelfSource};
use crate::compat::tasks;
use crate::models::repository::{Repository, RepositoryType};
use crate::storage::StorageLocation;

use super::model::Target;
use super::store;

/// Largest file one replication copies in-process.
const MAX_COPY_BYTES: i64 = 512 * 1024 * 1024;
const PAGE_SIZE: i64 = 4096;
/// How often the cron loop looks for due replications.
const TICK: Duration = Duration::from_secs(20);
/// `last_status` of a run that failed for at least one file.
pub const ERROR: &str = "error";
/// `last_status` of a clean run.
pub const OK: &str = "ok";

// ------------------------------------------------------------- runtime ----

/// What a run needs besides the state: the compat content router to write
/// self targets through, and this instance's known `.../artifactory` bases.
struct Runtime {
    native: Router,
    auth: CompatAuthState,
    bases: Mutex<Vec<String>>,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// Register the native content router (hook: one call in
/// [`crate::compat::content::routes`]). The first call wins.
pub fn install(state: &SharedState, native: Router) {
    let _ = RUNTIME.set(Runtime {
        native,
        auth: CompatAuthState::new(state),
        bases: Mutex::new(loopback_bases(&state.config.bind_address)),
    });
}

fn runtime() -> Option<&'static Runtime> {
    RUNTIME.get()
}

/// The loopback `.../artifactory` bases of the bind port.
fn loopback_bases(bind_address: &str) -> Vec<String> {
    bind_address
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .map(|port| {
            ["127.0.0.1", "localhost", "[::1]"]
                .iter()
                .map(|h| format!("http://{h}:{port}/artifactory"))
                .collect()
        })
        .unwrap_or_default()
}

/// Remember the bases a request reached this instance on, so background runs
/// recognise self targets declared with them.
pub(super) fn learn_bases(found: Vec<String>) -> Vec<String> {
    let Some(rt) = runtime() else { return found };
    let mut known = rt.bases.lock().unwrap_or_else(|p| p.into_inner());
    for b in found {
        if !known.contains(&b) {
            known.push(b);
        }
    }
    known.clone()
}

fn known_bases() -> Vec<String> {
    runtime()
        .map(|rt| rt.bases.lock().unwrap_or_else(|p| p.into_inner()).clone())
        .unwrap_or_default()
}

// ----------------------------------------------------------- pure rules ----

/// Whether `pattern` (an Ant pattern or a plain path prefix) selects `path`.
fn pattern_selects(pattern: &str, path: &str) -> bool {
    let prefix = pattern.trim_matches('/');
    ant_match(pattern, path)
        || prefix.is_empty()
        || path == prefix
        || path.starts_with(&format!("{prefix}/"))
}

/// Whether the include / exclude path patterns of `t` let `path` through.
pub fn selected(t: &Target, path: &str) -> bool {
    let path = path.trim_start_matches('/');
    let includes = t.include_prefix().map(split_patterns).unwrap_or_default();
    let excludes = t
        .exclude_path_prefix_pattern
        .as_deref()
        .map(split_patterns)
        .unwrap_or_default();
    (includes.is_empty() || includes.iter().any(|p| pattern_selects(p, path)))
        && !excludes.iter().any(|p| pattern_selects(p, path))
}

/// The path below `prefix` of a source path, `None` when outside it.
pub fn below_prefix(prefix: &str, path: &str) -> Option<String> {
    let prefix = prefix.trim_matches('/');
    let path = path.trim_matches('/');
    if prefix.is_empty() {
        return Some(path.to_string());
    }
    path.strip_prefix(prefix)?
        .strip_prefix('/')
        .filter(|r| !r.is_empty())
        .map(str::to_string)
}

/// Whether `cron` has an occurrence in `(after, now]`.
pub fn is_due(cron: &str, after: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    cron::Schedule::from_str(cron.trim())
        .ok()
        .and_then(|s| s.after(&after).next())
        .is_some_and(|next| next <= now)
}

/// Each segment percent-encoded, slashes kept.
fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The `Authorization` value for a target user, `None` without a user.
fn basic_auth(username: Option<&str>, password: Option<&str>) -> Option<HeaderValue> {
    let user = username.filter(|u| !u.is_empty())?;
    let raw = format!("{user}:{}", password.unwrap_or_default());
    let enc = base64::engine::general_purpose::STANDARD.encode(raw);
    HeaderValue::from_str(&format!("Basic {enc}")).ok()
}

fn decrypt(enc: Option<&[u8]>) -> Option<String> {
    crate::services::encryption::decrypt_credentials(
        enc?,
        &crate::services::auth_config_service::encryption_key(),
    )
    .ok()
}

/// The `202` body of an execute call.
pub fn scheduled_message(key: &str, pull: bool, targets: usize) -> Value {
    let message = if pull {
        format!("Scheduled pull replication of repository '{key}'")
    } else {
        format!("Scheduled push replication of repository '{key}' to {targets} target(s)")
    };
    json!({"messages": [{"level": "INFO", "message": message}]})
}

// ------------------------------------------------------------- database ----

#[derive(Debug, Clone, arsenal_store::FromRow)]
struct SourceFile {
    path: String,
    storage_key: String,
    size_bytes: i64,
    content_type: Option<String>,
    sha256: String,
    sha1: Option<String>,
    md5: Option<String>,
}

#[derive(arsenal_store::FromRow)]
struct RepoStorage {
    id: Uuid,
    backend: String,
    storage_path: String,
}

async fn repo_storage(state: &SharedState, key: &str) -> Option<RepoStorage> {
    arsenal_store::query_as(
        "SELECT id, storage_backend AS backend, storage_path FROM repositories \
         WHERE key = $1 AND repo_type = 'local'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

/// Read all pages at one revision. A failed or partial listing must never
/// become an empty desired set: push_self uses it to authorize deletions.
async fn files(
    db: &arsenal_store::StorePool,
    repo: Uuid,
    prefix: &str,
    page_size: i64,
) -> arsenal_store::Result<Vec<SourceFile>> {
    let prefix = prefix.trim_matches('/');
    let like = if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}/")
    };
    let mut tx = db.begin().await?;
    let mut all = Vec::new();
    let mut cursor = String::new();
    loop {
        let page: Vec<SourceFile> = arsenal_store::query_as(
            "SELECT path, storage_key, size_bytes, content_type, \
                    checksum_sha256::text AS sha256, checksum_sha1::text AS sha1, \
                    checksum_md5::text AS md5 \
               FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
                AND starts_with(path, $2) AND path > $3 ORDER BY path LIMIT $4",
        )
        .bind(repo)
        .bind(&like)
        .bind(&cursor)
        .bind(page_size)
        .fetch_all(&mut *tx)
        .await?;
        let done = page.len() < page_size as usize;
        if page.windows(2).any(|pair| pair[0].path >= pair[1].path)
            || page.first().is_some_and(|first| first.path <= cursor)
        {
            return Err(arsenal_store::Error::invalid("replication listing order"));
        }
        if let Some(last) = page.last() {
            cursor.clone_from(&last.path);
        }
        all.extend(page);
        if done {
            break;
        }
    }
    tx.commit().await?;
    Ok(all)
}

async fn file_at(
    db: &arsenal_store::StorePool,
    repo: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<SourceFile>> {
    arsenal_store::query_as(
        "SELECT path,storage_key,size_bytes,content_type,checksum_sha256::text AS sha256,
        checksum_sha1::text AS sha1,checksum_md5::text AS md5 FROM artifacts
        WHERE repository_id=$1 AND path=$2 AND is_deleted=false",
    )
    .bind(repo)
    .bind(path)
    .fetch_optional(db)
    .await
}

async fn read_body(state: &SharedState, src: &RepoStorage, f: &SourceFile) -> Option<Bytes> {
    if f.size_bytes > MAX_COPY_BYTES {
        return None;
    }
    let storage = state
        .storage_registry
        .backend_for(&StorageLocation {
            backend: src.backend.clone(),
            path: src.storage_path.clone(),
        })
        .ok()?;
    storage.get(&f.storage_key).await.ok()
}

// ------------------------------------------------------------------ push ----

/// Outcome of one target: files written and the first failure.
#[derive(Debug, Default)]
struct Outcome {
    copied: usize,
    deleted: usize,
    error: Option<String>,
    target_repo: Option<String>,
}

impl Outcome {
    fn fail(&mut self, msg: String) {
        tracing::warn!(error = %msg, "replication");
        self.error.get_or_insert(msg);
    }
}

fn internal(
    method: Method,
    key: &str,
    path: &str,
    auth: Option<&HeaderValue>,
    body: Body,
) -> Request {
    let uri = format!(
        "/artifactory/{}/{}",
        urlencoding::encode(key),
        encode_path(path)
    );
    let mut req = Request::builder()
        .method(method)
        .header("X-Arsenal-File-Replication", "1")
        .uri(uri)
        .body(body)
        .unwrap_or_else(|_| Request::new(Body::empty()));
    if let Some(a) = auth {
        req.headers_mut().insert(header::AUTHORIZATION, a.clone());
    }
    req
}

async fn send(
    rt: &Runtime,
    state: &SharedState,
    req: Request,
    key: &str,
    path: &str,
) -> StatusCode {
    crate::compat::content::content(
        state,
        &rt.auth,
        rt.native.clone(),
        req,
        &urlencoding::encode(key),
        &encode_path(path),
    )
    .await
    .status()
}

async fn push_self(
    state: &SharedState,
    src: &RepoStorage,
    t: &Target,
    dst: &SelfSource,
    selected_files: &[SourceFile],
    complete: bool,
) -> Outcome {
    let mut out = Outcome {
        target_repo: Some(dst.key.clone()),
        ..Default::default()
    };
    let Some(rt) = runtime() else {
        out.fail("replication runtime not installed".into());
        return out;
    };
    let Some(target) = repo_storage(state, &dst.key).await else {
        out.fail(format!(
            "Target repository '{}' is not a local repository",
            dst.key
        ));
        return out;
    };
    let auth = basic_auth(
        t.username.as_deref(),
        decrypt(t.password_enc.as_deref()).as_deref(),
    );
    let listing = if complete {
        files(&state.db, target.id, &dst.prefix, PAGE_SIZE).await
    } else if let [file] = selected_files {
        file_at(
            &state.db,
            target.id,
            &self_upstream::source_path(&dst.prefix, &file.path),
        )
        .await
        .map(|row| row.into_iter().collect())
    } else {
        out.fail("Expected exactly one file for event replication".into());
        return out;
    };
    let existing = match listing {
        Ok(files) => files,
        Err(e) => {
            out.fail(format!("Target listing failed: {e}"));
            return out;
        }
    };
    let checksums: HashMap<_, _> = existing
        .iter()
        .map(|e| (e.path.as_str(), &e.sha256))
        .collect();
    let mut wanted: HashSet<String> = HashSet::new();
    for f in selected_files {
        let to = self_upstream::source_path(&dst.prefix, &f.path);
        wanted.insert(to.clone());
        if checksums.get(to.as_str()).copied() != Some(&f.sha256) {
            let Some(body) = read_body(state, src, f).await else {
                out.fail(format!("Could not read '{}'", f.path));
                continue;
            };
            let mut req = internal(
                Method::PUT,
                &dst.key,
                &to,
                auth.as_ref(),
                Body::from(body.clone()),
            );
            req.headers_mut()
                .insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
            if let Some(ct) = f
                .content_type
                .as_deref()
                .and_then(|c| HeaderValue::from_str(c).ok())
            {
                req.headers_mut().insert(header::CONTENT_TYPE, ct);
            }
            let status = send(rt, state, req, &dst.key, &to).await;
            if !status.is_success() {
                out.fail(format!("PUT {}:{to} answered {status}", dst.key));
                continue;
            }
            out.copied += 1;
        }
        if t.sync_properties {
            if let Err(e) = crate::compat::content::copy::copy_properties(
                state, src.id, &f.path, target.id, &to,
            )
            .await
            {
                out.fail(format!("properties of '{to}' not copied: {e}"));
            }
        }
    }
    if complete && t.sync_deletes && out.error.is_none() {
        for e in existing.iter().filter(|e| !wanted.contains(&e.path)) {
            let rel = below_prefix(&dst.prefix, &e.path).unwrap_or_else(|| e.path.clone());
            if !selected(t, &rel) {
                continue;
            }
            let req = internal(
                Method::DELETE,
                &dst.key,
                &e.path,
                auth.as_ref(),
                Body::empty(),
            );
            let status = send(rt, state, req, &dst.key, &e.path).await;
            if status.is_success() || status == StatusCode::NOT_FOUND {
                out.deleted += 1;
            } else {
                out.fail(format!("DELETE {}:{} answered {status}", dst.key, e.path));
            }
        }
    }
    out
}

async fn push_http(
    state: &SharedState,
    src: &RepoStorage,
    t: &Target,
    url: &str,
    selected_files: &[SourceFile],
) -> Outcome {
    let mut out = Outcome::default();
    // M6 of the wave-core review: a push to another instance sends the
    // repository's files with stored credentials, so the target passes the
    // same SSRF check as a remote repository's upstream (IP literals
    // included) before every run. A target on this instance never gets
    // here ([`self_upstream::self_source`]).
    if let Err(e) = crate::api::validation::validate_outbound_url(url, "replication URL") {
        out.fail(format!("Refused replication target {url}: {e}"));
        return out;
    }
    let client = match crate::services::http_client::base_client_builder()
        .timeout(Duration::from_millis(
            t.socket_timeout_millis.max(1000) as u64
        ))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            out.fail(format!("HTTP client: {e}"));
            return out;
        }
    };
    let password = decrypt(t.password_enc.as_deref());
    let base = url.trim_end_matches('/');
    for f in selected_files {
        let Some(body) = read_body(state, src, f).await else {
            out.fail(format!("Could not read '{}'", f.path));
            continue;
        };
        let mut req = client
            .put(format!("{base}/{}", encode_path(&f.path)))
            .header("X-Arsenal-File-Replication", "1")
            .header("X-Checksum-Sha256", &f.sha256)
            .body(body);
        if let Some(s) = &f.sha1 {
            req = req.header("X-Checksum-Sha1", s);
        }
        if let Some(m) = &f.md5 {
            req = req.header("X-Checksum-Md5", m);
        }
        if let Some(u) = t.username.as_deref().filter(|u| !u.is_empty()) {
            req = req.basic_auth(u, password.as_deref());
        }
        match req.send().await {
            Ok(r) if r.status().is_success() => out.copied += 1,
            Ok(r) => out.fail(format!("PUT {base}/{} answered {}", f.path, r.status())),
            Err(e) => out.fail(format!("PUT {base}/{} failed: {e}", f.path)),
        }
    }
    out
}

async fn push(state: &SharedState, repo: &Repository, t: &Target, bases: &[String]) -> Outcome {
    let Some(url) = t.url.as_deref() else {
        return Outcome::default();
    };
    let Some(src) = repo_storage(state, &repo.key).await else {
        let mut o = Outcome::default();
        o.fail(format!("'{}' is not a local repository", repo.key));
        return o;
    };
    let all = match files(&state.db, src.id, "", PAGE_SIZE).await {
        Ok(files) => files,
        Err(e) => {
            let mut out = Outcome::default();
            out.fail(format!("Source listing failed: {e}"));
            return out;
        }
    };
    let chosen: Vec<SourceFile> = all.into_iter().filter(|f| selected(t, &f.path)).collect();
    match self_upstream::self_source(bases, url) {
        Some(dst) => push_self(state, &src, t, &dst, &chosen, true).await,
        None => push_http(state, &src, t, url, &chosen).await,
    }
}

// ------------------------------------------------------------------ pull ----

async fn remote_source(state: &SharedState, remote_id: Uuid) -> Option<SelfSource> {
    let cfg: Option<Value> = arsenal_store::query_scalar(
        "SELECT config FROM compat_repo_config WHERE repository_id = $1",
    )
    .bind(remote_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    self_upstream::stored_source(&cfg?)
}

async fn pull_self(
    state: &SharedState,
    remote: &Repository,
    t: &Target,
    s: &SelfSource,
) -> Outcome {
    let mut out = Outcome {
        target_repo: Some(s.key.clone()),
        ..Default::default()
    };
    let Some(src) = repo_storage(state, &s.key).await else {
        out.fail(format!(
            "Source repository '{}' is not a local repository",
            s.key
        ));
        return out;
    };
    let listing = match files(&state.db, src.id, &s.prefix, PAGE_SIZE).await {
        Ok(files) => files,
        Err(e) => {
            out.fail(format!("Source listing failed: {e}"));
            return out;
        }
    };
    for f in listing {
        let Some(rel) = below_prefix(&s.prefix, &f.path) else {
            continue;
        };
        if !selected(t, &rel) {
            continue;
        }
        match self_upstream::prepare(state, &remote.key, &rel).await {
            self_upstream::Prepared::Forward => out.copied += 1,
            self_upstream::Prepared::Missing => out.fail(format!(
                "'{}' could not be copied into '{}'",
                f.path, remote.key
            )),
        }
    }
    out
}

/// `(artifactory base, repository key)` of an upstream URL like
/// `https://h/artifactory/libs[/prefix]`.
pub fn split_upstream(url: &str) -> Option<(String, String, String)> {
    let (base, rest) = url.trim_end_matches('/').split_once("/artifactory/")?;
    let mut it = rest.splitn(2, '/');
    let key = it.next().filter(|k| !k.is_empty() && *k != "api")?;
    Some((
        format!("{base}/artifactory"),
        key.to_string(),
        it.next().unwrap_or_default().to_string(),
    ))
}

async fn pull_http(state: &SharedState, remote: &Repository, t: &Target) -> Outcome {
    let mut out = Outcome::default();
    let Some(proxy) = state.proxy_service.as_deref() else {
        out.fail("proxy service not available".into());
        return out;
    };
    let upstream = remote.upstream_url.clone().unwrap_or_default();
    let Some((base, key, prefix)) = split_upstream(&upstream) else {
        out.fail(format!(
            "Upstream '{upstream}' is not an Artifactory repository URL: nothing to list"
        ));
        return out;
    };
    let client = match crate::services::http_client::base_client_builder()
        .timeout(Duration::from_millis(
            t.socket_timeout_millis.max(1000) as u64
        ))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            out.fail(format!("HTTP client: {e}"));
            return out;
        }
    };
    let list_url = format!(
        "{base}/api/storage/{key}/{}?list&deep=1&listFolders=0",
        encode_path(&prefix)
    );
    let mut req = client.get(&list_url);
    if let Ok(Some(crate::services::upstream_auth::UpstreamAuthType::Basic {
        username,
        password,
    })) = crate::services::upstream_auth::load_upstream_auth(&state.db, remote.id).await
    {
        req = req.basic_auth(username, Some(password));
    }
    let listing: Value = match req.send().await {
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or(Value::Null),
        Ok(r) => {
            out.fail(format!("Listing {list_url} answered {}", r.status()));
            return out;
        }
        Err(e) => {
            out.fail(format!("Listing {list_url} failed: {e}"));
            return out;
        }
    };
    let paths: Vec<String> = listing["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| !f["folder"].as_bool().unwrap_or(false))
        .filter_map(|f| f["uri"].as_str())
        .map(|u| u.trim_start_matches('/').to_string())
        .collect();
    for p in paths.iter().filter(|p| selected(t, p)) {
        if proxy.is_cache_fresh(&remote.key, p).await {
            continue;
        }
        match proxy.fetch_artifact(remote, p).await {
            Ok(_) => out.copied += 1,
            Err(e) => out.fail(format!("Fetching '{p}' failed: {e}")),
        }
    }
    out
}

async fn pull(state: &SharedState, remote: &Repository, t: &Target) -> Outcome {
    match remote_source(state, remote.id).await {
        Some(s) => pull_self(state, remote, t, &s).await,
        None => pull_http(state, remote, t).await,
    }
}

// ------------------------------------------------------------------- runs ----

/// Run the replication of `repo` (only the targets in `only`, when given)
/// and record each target's outcome.
async fn run(state: SharedState, repo: Repository, only: Option<Vec<Uuid>>, bases: Vec<String>) {
    let kind = format!("replication:{}", repo.key);
    // Make admission atomic, including the time spent waiting for a walk
    // slot. Otherwise multiple ticks for one large repository can pile up.
    let pull_run = repo.repo_type == RepositoryType::Remote;
    let mut handle = {
        static ADMISSION: Mutex<()> = Mutex::new(());
        let _guard = ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
        if tasks::registry().is_running(&kind) {
            return;
        }
        tasks::start(
            kind.clone(),
            format!(
                "{} replication of {}",
                if pull_run { "Pull" } else { "Push" },
                repo.key
            ),
        )
    };
    static WALKS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let Ok(_walk) = WALKS.acquire().await else {
        return;
    };
    if state.db.registry_read_only().await.unwrap_or(true) {
        handle.fail();
        return;
    }
    // A scheduled and a manual request can reach different nodes.
    // Hold the repository lease through remote I/O.
    let _lease = if state.db.options().is_multi_node() {
        match state.db.try_lease(&kind).await {
            Ok(Some(lease)) => Some(lease),
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(%error, %kind, "could not coordinate replication");
                handle.fail();
                return;
            }
        }
    } else {
        None
    };
    let targets = match store::list(&state.db, repo.id).await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(repo = %repo.key, error = %e, "replication: targets not loaded");
            handle.fail();
            return;
        }
    };
    let mut failed = false;
    for t in targets
        .iter()
        .filter(|t| only.as_ref().is_none_or(|o| o.contains(&t.id)))
    {
        let out = if pull_run {
            pull(&state, &repo, t).await
        } else {
            push(&state, &repo, t, &bases).await
        };
        let status = if out.error.is_some() { ERROR } else { OK };
        failed |= out.error.is_some();
        let detail = json!({
            "repoKey": out.target_repo,
            "copied": out.copied,
            "deleted": out.deleted,
            "error": out.error,
        });
        if let Err(e) = store::record_run(&state.db, t.id, status, Utc::now(), &detail).await {
            tracing::warn!(repo = %repo.key, error = %e, "replication: status not stored");
        }
    }
    if failed {
        handle.fail();
    }
}

/// `POST api/replication/execute/<key>`.
pub async fn execute(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ArtifactoryError> {
    let repo = super::repo(&state, &key).await?;
    let targets = store::list(&state.db, repo.id).await?;
    if targets.is_empty() {
        return Err(ArtifactoryError::bad_request(format!(
            "Could not find replication for repository '{key}'"
        )));
    }
    // An optional body `[{url}...]` restricts a push to those targets.
    let urls: Vec<String> = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|e| e["url"].as_str().map(str::to_string))
        .collect();
    let only = (!urls.is_empty()).then(|| {
        targets
            .iter()
            .filter(|t| {
                t.url
                    .as_deref()
                    .is_some_and(|u| urls.iter().any(|w| super::same_url(Some(u), Some(w))))
            })
            .map(|t| t.id)
            .collect::<Vec<_>>()
    });
    let count = only.as_ref().map_or(targets.len(), Vec::len);
    let bases = learn_bases(self_upstream::own_bases(
        &headers,
        &uri,
        &state.config.bind_address,
    ));
    let pull_run = repo.repo_type == RepositoryType::Remote;
    tokio::spawn(run(state.clone(), repo, only, bases));
    Ok((
        StatusCode::ACCEPTED,
        Json(scheduled_message(&key, pull_run, count)),
    ))
}

// ------------------------------------------------------------------ cron ----

/// Start the loop that runs enabled replications whose `cronExp` came due
/// (hook: one call in `main.rs`).
pub fn spawn_scheduler(state: SharedState) {
    tokio::spawn(async move {
        let mut last = Utc::now();
        loop {
            tokio::time::sleep(TICK).await;
            // Keep the previous cursor so a cooldown cannot skip a cron occurrence.
            if state.db.under_pressure() {
                continue;
            }
            let now = Utc::now();
            if let Err(e) = tick(&state, last, now).await {
                tracing::warn!(error = %e, "replication scheduler tick failed");
            }
            last = now;
        }
    });
}

async fn tick(
    state: &SharedState,
    after: DateTime<Utc>,
    now: DateTime<Utc>,
) -> crate::error::Result<()> {
    if state.db.registry_read_only().await? {
        return Ok(());
    }
    // Keep ownership across ticks so a second replica cannot dispatch the
    // same occurrence a few seconds later, after a short run has finished.
    if state.db.options().is_multi_node()
        && crate::services::cluster_work::try_acquire_scheduler_lease_quiet(
            &state.db,
            "compat_replication_schedule",
            2.5 * TICK.as_secs_f64(),
        )
        .await
        .is_none()
    {
        return Ok(());
    }
    let mut due: Vec<(String, Uuid)> = Vec::new();
    for l in store::list_all(&state.db).await? {
        let Some(c) = l.target.cron_exp.as_deref() else {
            continue;
        };
        if l.target.enabled && is_due(c, after, now) {
            due.push((l.repo_key, l.target.id));
        }
    }
    let mut keys: Vec<&String> = due.iter().map(|(k, _)| k).collect();
    keys.sort_unstable();
    keys.dedup();
    for key in keys {
        let Ok(repo) = state.create_repository_service().get_by_key(key).await else {
            continue;
        };
        let ids = due
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, id)| *id)
            .collect();
        tokio::spawn(run(state.clone(), repo, Some(ids), known_bases()));
    }
    Ok(())
}

// ----------------------------------------------------------------- event ----

/// Send a single uploaded file. A partial set may never drive reconciliation.
/// The scheduled pass covers an interrupted or failed event delivery.
async fn event_push(state: &SharedState, key: &str, path: &str, t: &Target, url: &str) -> Outcome {
    let mut out = Outcome::default();
    let Some(src) = repo_storage(state, key).await else {
        out.fail("Event source unavailable".into());
        return out;
    };
    let file = match file_at(&state.db, src.id, path).await {
        Ok(Some(file)) => file,
        Ok(None) => return out,
        Err(e) => {
            out.fail(format!("Event source read failed: {e}"));
            return out;
        }
    };
    match self_upstream::self_source(&known_bases(), url) {
        Some(dst) => push_self(state, &src, t, &dst, &[file], false).await,
        None => push_http(state, &src, t, url, &[file]).await,
    }
}

/// A deploy triggers matching pushes and cache fills for event pull targets.
/// Bound simultaneous file copies. A scheduled run reconciles missed events.
pub fn on_deploy(state: &SharedState, source_key: &str, path: &str) {
    static EVENTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let Ok(permit) = EVENTS.try_acquire() else {
        tracing::warn!(
            repo = source_key,
            path,
            "event replication busy, deferring to scheduled run"
        );
        return;
    };
    let state = state.clone();
    let source_key = source_key.to_string();
    let path = path.trim_matches('/').to_string();
    tokio::spawn(async move {
        let _permit = permit;
        if state.db.registry_read_only().await.unwrap_or(true) {
            return;
        }
        let listed = match store::list_all(&state.db).await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(error = %e, "event replication: targets not loaded");
                return;
            }
        };
        for row in listed.iter().filter(|l| {
            l.repo_key == source_key
                && l.target.enabled
                && l.target.enable_event_replication
                && selected(&l.target, &path)
        }) {
            if let Some(url) = row.target.url.as_deref() {
                let out = event_push(&state, &source_key, &path, &row.target, url).await;
                if let Some(error) = out.error {
                    let detail = json!({"event":path,"error":error});
                    if let Err(e) =
                        store::record_run(&state.db, row.target.id, ERROR, Utc::now(), &detail)
                            .await
                    {
                        tracing::warn!(error=%e, "could not record failed event replication");
                    }
                }
            }
        }
        for l in listed.iter().filter(|l| {
            l.target.url.is_none()
                && l.target.enabled
                && l.target.enable_event_replication
                && l.self_source.as_deref() == Some(source_key.as_str())
        }) {
            let Ok(remote) = state
                .create_repository_service()
                .get_by_key(&l.repo_key)
                .await
            else {
                continue;
            };
            let Some(s) = remote_source(&state, remote.id).await else {
                continue;
            };
            let Some(rel) = below_prefix(&s.prefix, &path) else {
                continue;
            };
            if !selected(&l.target, &rel) {
                continue;
            }
            if self_upstream::prepare(&state, &l.repo_key, &rel).await
                == self_upstream::Prepared::Missing
            {
                tracing::warn!(remote = %l.repo_key, path = %rel, "event replication: not copied");
            }
        }
    });
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[tokio::test]
    async fn listing_failure_is_not_an_empty_repository() {
        let db = crate::api::handlers::test_db_helpers::lazy_pool();
        db.close().await;
        assert!(files(&db, Uuid::nil(), "", 2).await.is_err());
    }

    #[tokio::test]
    async fn listing_includes_the_last_page_and_honours_the_prefix() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(fx) = tdh::Fixture::setup("local", "generic").await else {
            return;
        };
        for path in ["a/1", "a/2", "a/3", "b/1"] {
            arsenal_store::query("INSERT INTO artifacts (repository_id, path, name, size_bytes, storage_key, checksum_sha256, content_type) VALUES ($1, $2, $2, 1, $2, $3, 'application/octet-stream')")
                .bind(fx.repo_id).bind(path).bind("a".repeat(64)).execute(&fx.pool).await.unwrap();
        }
        let rows = files(&fx.pool, fx.repo_id, "a", 2).await.unwrap();
        assert_eq!(
            rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            ["a/1", "a/2", "a/3"]
        );
        assert_eq!(files(&fx.pool, fx.repo_id, "", 2).await.unwrap().len(), 4);
        assert!(files(&fx.pool, fx.repo_id, "c", 2)
            .await
            .unwrap()
            .is_empty());

        // The repository lookup still works, but its artifact listing fails.
        // No target operation, including deletion, is permitted in that case.
        let repo = fx
            .state
            .create_repository_service()
            .get_by_key(&fx.repo_key)
            .await
            .unwrap();
        let outage = tdh::TableQueryOutage::start(&fx.pool, &["artifacts"])
            .await
            .unwrap();
        let mut offline = (*fx.state).clone();
        offline.db = outage.pool.clone();
        let mut t = target(None, None);
        t.sync_deletes = true;
        t.url = Some("https://registry.test/artifactory/other".into());
        let out = push(
            &std::sync::Arc::new(offline),
            &repo,
            &t,
            &["https://registry.test/artifactory".into()],
        )
        .await;
        assert!(
            out.error
                .as_deref()
                .is_some_and(|msg| msg.starts_with("Source listing failed")),
            "{out:?}"
        );
        assert_eq!((out.copied, out.deleted), (0, 0));
        outage.end().await;
        fx.teardown().await;
    }

    fn target(include: Option<&str>, exclude: Option<&str>) -> Target {
        let mut t = Target::new(Uuid::nil());
        t.include_path_prefix_pattern = include.map(str::to_string);
        t.exclude_path_prefix_pattern = exclude.map(str::to_string);
        t
    }

    #[test]
    fn include_and_exclude_patterns_select_paths() {
        assert!(selected(&target(None, None), "a/b.txt"));
        let t = target(Some("d/, other/**"), Some("**/*.tmp"));
        assert!(selected(&t, "d/p.txt"));
        assert!(selected(&t, "other/x/y.jar"));
        assert!(!selected(&t, "e/p.txt"));
        assert!(!selected(&t, "d/p.tmp"));
        // a plain prefix without trailing slash still selects below it
        let t = target(Some("d"), None);
        assert!(selected(&t, "d/p.txt"));
        assert!(!selected(&t, "dd/p.txt"));
        let mut legacy = target(None, None);
        legacy.path_prefix = Some("lib".into());
        assert!(selected(&legacy, "lib/a"));
        assert!(!selected(&legacy, "bin/a"));
    }

    #[test]
    fn below_prefix_strips_the_source_prefix() {
        assert_eq!(below_prefix("", "a/b").as_deref(), Some("a/b"));
        assert_eq!(below_prefix("a", "a/b").as_deref(), Some("b"));
        assert_eq!(below_prefix("/a/", "a/b/c").as_deref(), Some("b/c"));
        assert_eq!(below_prefix("a", "ab/c"), None);
        assert_eq!(below_prefix("a", "a"), None);
    }

    #[test]
    fn cron_is_due_only_inside_the_window() {
        let at = |h, m, s| Utc.with_ymd_and_hms(2026, 12, 1, h, m, s).unwrap();
        assert!(is_due("0 0 12 * * ?", at(11, 59, 50), at(12, 0, 10)));
        assert!(!is_due("0 0 12 * * ?", at(12, 0, 0), at(12, 0, 30)));
        assert!(!is_due("not a cron", at(0, 0, 0), at(23, 0, 0)));
    }

    #[test]
    fn upstream_urls_split_into_base_key_and_prefix() {
        assert_eq!(
            split_upstream("https://h/artifactory/libs/"),
            Some(("https://h/artifactory".into(), "libs".into(), String::new()))
        );
        assert_eq!(
            split_upstream("https://h/x/artifactory/libs/a/b"),
            Some((
                "https://h/x/artifactory".into(),
                "libs".into(),
                "a/b".into()
            ))
        );
        assert_eq!(split_upstream("https://registry.npmjs.org/"), None);
        assert_eq!(split_upstream("https://h/artifactory/api/npm/x"), None);
    }

    #[test]
    fn messages_name_the_direction() {
        let m = scheduled_message("r", true, 1);
        assert!(m["messages"][0]["message"]
            .as_str()
            .unwrap()
            .contains("pull"));
        let m = scheduled_message("s", false, 2);
        assert!(m["messages"][0]["message"]
            .as_str()
            .unwrap()
            .contains("push replication of repository 's' to 2"));
    }

    #[test]
    fn helpers_encode_paths_and_credentials() {
        assert_eq!(encode_path("a b/c;d"), "a%20b/c%3Bd");
        assert!(basic_auth(None, Some("p")).is_none());
        assert_eq!(
            basic_auth(Some("u"), Some("p")).unwrap(),
            HeaderValue::from_static("Basic dTpw")
        );
        assert_eq!(
            loopback_bases("0.0.0.0:8480")[0],
            "http://127.0.0.1:8480/artifactory"
        );
        assert!(loopback_bases("bad").is_empty());
    }
}
