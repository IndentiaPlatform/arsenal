//! Smart remotes: the `contentSynchronisation` block of a remote whose
//! upstream is a repository on an Artifactory-compatible server
//! (JVM-020..023, LANG-060, REQ-AF-REPOS-012/033). Format-agnostic: the
//! block is a remote default of every package type ([`default_block`]),
//! and the behaviour runs from the content read path for any remote.
//!
//! - **Config.** The block is stored as sent; a read fills the missing flags
//!   with `false` and reports `enabled:false` when the remote has no upstream
//!   credentials ([`read_back`]): a remote that cannot authenticate against a
//!   repository service is no smart remote (Maven Central, a remote created
//!   without credentials).
//! - **Origin absence / properties** ([`after_read`]). On the first read of
//!   a cached item and on every read after `retrievalCachePeriodSecs`, while
//!   the remote is online, the upstream item is checked: gone (`404`) marks
//!   the cached item `sourceDeleted` (with `source.originAbsenceDetection`),
//!   present removes the mark and, with `properties.enabled`, replaces the
//!   cached item's properties with the upstream set
//!   (`api/storage/<upstream repo>/<path>?properties`). The cached bytes are
//!   served either way.
//! - **Statistics.** Every `GET` of a file is counted per item
//!   (`compat_download_stats`, migration 900; `?stats` of the storage API,
//!   [`stats`]). Downloads a smart remote with `statistics.enabled` serves
//!   are pushed to the upstream in batches
//!   (`PUT api/storage/statistics/<upstream repo>`, [`receive_statistics`]),
//!   where they become `remoteDownloadCount` / `remoteLastDownloaded`.
//!   Reads that are themselves an upstream fetch of a remote of this server
//!   ([`selfupstream::in_upstream_fetch`]) are not downloads.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;

use super::hooks::{self, FmtRepo};
use super::selfupstream;

/// The config field.
pub const FIELD: &str = "contentSynchronisation";

/// The property an absent origin marks a cached item with.
pub const SOURCE_DELETED: &str = "sourceDeleted";
/// Its value.
pub const SOURCE_DELETED_TEXT: &str = "The source file of this replica has been deleted";

/// How often pending download statistics are pushed upstream.
const PUSH_INTERVAL: Duration = Duration::from_secs(10);

// ------------------------------------------------------------- config ----

/// The block of a remote created without one: every flag off.
pub fn default_block() -> Value {
    json!({
        "enabled": false,
        "statistics": {"enabled": false},
        "properties": {"enabled": false},
        "source": {"originAbsenceDetection": false},
    })
}

/// The four flags of a block (missing or non-boolean ones are `false`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    pub enabled: bool,
    pub statistics: bool,
    pub properties: bool,
    pub origin_absence: bool,
}

impl Flags {
    pub fn of(block: Option<&Value>) -> Self {
        let b = |p: &[&str]| {
            p.iter()
                .try_fold(block?, |v, k| v.get(k))
                .and_then(Value::as_bool)
        };
        Self {
            enabled: b(&["enabled"]).unwrap_or(false),
            statistics: b(&["statistics", "enabled"]).unwrap_or(false),
            properties: b(&["properties", "enabled"]).unwrap_or(false),
            origin_absence: b(&["source", "originAbsenceDetection"]).unwrap_or(false),
        }
    }

    fn to_block(self) -> Value {
        json!({
            "enabled": self.enabled,
            "statistics": {"enabled": self.statistics},
            "properties": {"enabled": self.properties},
            "source": {"originAbsenceDetection": self.origin_absence},
        })
    }
}

/// The block a config read shows: the stored flags, `enabled` only with
/// upstream credentials.
pub fn read_back(stored: Option<&Value>, has_credentials: bool) -> Value {
    let mut f = Flags::of(stored);
    f.enabled &= has_credentials;
    f.to_block()
}

/// `(artifactory base, repository key)` of an upstream URL on an
/// Artifactory-compatible server: `<base>/artifactory/<key>/...` or
/// `<base>/artifactory/api/<format>/<key>/...`.
pub fn upstream_repo(url: &str) -> Option<(String, String)> {
    let (head, rest) = url.split_once("/artifactory/")?;
    let mut segs = rest.split('/').filter(|s| !s.is_empty());
    let key = match segs.next()? {
        "api" => {
            segs.next()?;
            segs.next()?
        }
        k => k,
    };
    Some((format!("{head}/artifactory"), key.to_string()))
}

// ---------------------------------------------------------- smart repo ----

/// A remote with an effective smart block.
struct Smart {
    flags: Flags,
    /// The declared upstream URL.
    url: String,
    base: String,
    upstream_key: String,
}

/// The `on_upstream_not_found` policy (#4640) a remote's block implies:
/// with `source.originAbsenceDetection` a cached item whose upstream is gone
/// keeps being served (`keep`, JVM-021), otherwise the native default.
pub fn absence_policy(block: &Value) -> Option<&'static str> {
    let f = Flags::of(Some(block));
    (f.enabled && f.origin_absence).then_some("keep")
}

/// Store the policy of [`absence_policy`] for remote `repo_id` when the
/// request carried a `contentSynchronisation` block (`block`); no block
/// leaves a natively configured policy alone.
pub async fn apply_origin_absence(
    state: &SharedState,
    repo_id: Uuid,
    rclass: &str,
    block: Option<&Value>,
) -> Result<(), arsenal_store::Error> {
    let Some(block) = block.filter(|_| rclass == "remote") else {
        return Ok(());
    };
    use crate::services::upstream_not_found_policy::OnUpstreamNotFound;
    match absence_policy(block) {
        Some(value) => {
            arsenal_store::query(
                "INSERT INTO repository_config (repository_id, key, value) VALUES ($1, $2, $3) \
                 ON CONFLICT (repository_id, key) DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(repo_id)
            .bind(OnUpstreamNotFound::CONFIG_KEY)
            .bind(value)
            .execute(&state.db)
            .await?;
        }
        None => {
            arsenal_store::query(
                "DELETE FROM repository_config WHERE repository_id = $1 AND key = $2 \
                 AND value = 'keep'",
            )
            .bind(repo_id)
            .bind(OnUpstreamNotFound::CONFIG_KEY)
            .execute(&state.db)
            .await?;
        }
    }
    if let Some(proxy) = state.proxy_service.as_deref() {
        proxy.invalidate_upstream_not_found_policy(repo_id).await;
    }
    Ok(())
}

/// Whether `repo` is a smart remote (an enabled block and an upstream on an
/// Artifactory-compatible server).
pub(crate) async fn is_smart(state: &SharedState, repo: &FmtRepo) -> bool {
    smart_of(state, repo).await.is_some()
}

async fn smart_of(state: &SharedState, repo: &FmtRepo) -> Option<Smart> {
    if repo.rclass != "remote" {
        return None;
    }
    let flags = Flags::of(repo.config.get(FIELD));
    if !flags.enabled {
        return None;
    }
    let url = match repo.config.get("url").and_then(Value::as_str) {
        Some(u) => u.to_string(),
        None => arsenal_store::query_scalar::<_, Option<String>>(
            "SELECT upstream_url FROM repositories WHERE id = $1",
        )
        .bind(repo.id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()
        .flatten()?,
    };
    let (base, upstream_key) = upstream_repo(&url)?;
    let creds = crate::services::upstream_auth::get_upstream_auth_type(&state.db, repo.id)
        .await
        .ok()
        .flatten()
        .is_some();
    creds.then_some(Smart {
        flags,
        url,
        base,
        upstream_key,
    })
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        crate::services::http_client::base_client_builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default()
    })
}

/// One upstream request with the remote's credentials: in process for a
/// self-origin, else through the guarded upstream client.
async fn upstream(
    state: &SharedState,
    repo_id: Uuid,
    method: Method,
    url: &str,
    body: Option<Vec<u8>>,
) -> Option<(StatusCode, Vec<u8>)> {
    let mut b = client().request(method, url);
    if let Ok(Some(auth)) =
        crate::services::upstream_auth::load_upstream_auth(&state.db, repo_id).await
    {
        b = crate::services::upstream_auth::apply_upstream_auth(b, &auth);
    }
    if let Some(body) = body {
        b = b
            .header(header::CONTENT_TYPE, "application/json")
            .body(body);
    }
    let req = b.build().ok()?;
    let resp = match selfupstream::intercept(req) {
        Ok(local) => local.await,
        Err(req) => client().execute(req).await.ok()?,
    };
    let status = StatusCode::from_u16(resp.status().as_u16()).ok()?;
    let mut resp = resp;
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if body.len() + chunk.len() > UPSTREAM_JSON_CAP {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some((status, body))
}

/// Largest upstream answer (a properties or statistics document) read into memory.
const UPSTREAM_JSON_CAP: usize = 1024 * 1024;

fn join(url: &str, path: &str) -> String {
    format!(
        "{}/{}",
        url.trim_end_matches('/'),
        path.split('/')
            .map(|s| urlencoding::encode(s).into_owned())
            .collect::<Vec<_>>()
            .join("/")
    )
}

// ------------------------------------------------------------ the read ----

fn last_checks() -> &'static Mutex<HashMap<(Uuid, String), Instant>> {
    static M: OnceLock<Mutex<HashMap<(Uuid, String), Instant>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// Whether a check of `(repo, path)` is due after `period` (`None`: never
/// checked), recording `now` when it is.
fn check_due(repo: Uuid, path: &str, period: Duration) -> bool {
    let mut m = last_checks().lock().unwrap_or_else(|e| e.into_inner());
    let k = (repo, path.to_string());
    match m.get(&k) {
        Some(at) if at.elapsed() < period => false,
        _ => {
            m.insert(k, Instant::now());
            true
        }
    }
}

async fn retrieval_period(state: &SharedState, repo: &FmtRepo) -> Duration {
    let native: Option<String> = arsenal_store::query_scalar(
        "SELECT value FROM repository_config WHERE repository_id = $1 AND key = 'cache_ttl_secs'",
    )
    .bind(repo.id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let secs = native
        .and_then(|v| v.parse::<u64>().ok())
        .or_else(|| {
            repo.config
                .get("retrievalCachePeriodSecs")
                .and_then(Value::as_u64)
        })
        .unwrap_or(7200);
    Duration::from_secs(secs)
}

async fn offline(state: &SharedState, repo_id: Uuid) -> bool {
    matches!(
        crate::services::upstream_mode::effective_upstream_mode(&state.db, repo_id).await,
        Ok(crate::services::upstream_mode::UpstreamMode::CacheOnly)
    )
}

/// Whether `path` names a file a download count applies to.
fn countable(path: &str, response: &Response) -> bool {
    if path.is_empty() || path.ends_with('/') {
        return false;
    }
    let html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/html"));
    let last = path.rsplit('/').next().unwrap_or(path);
    !(html && !last.contains('.'))
}

/// H14 for every repository: download statistics and the smart-remote
/// synchronisation of a cached item.
pub async fn after_read(
    state: &SharedState,
    key: &str,
    method: &Method,
    path: &str,
    response: Response,
) -> Response {
    if response.status() != StatusCode::OK
        || selfupstream::in_upstream_fetch()
        || !countable(path, &response)
    {
        return response;
    }
    let Some(repo) = hooks::repo(state, key).await else {
        return response;
    };
    if repo.rclass == "virtual" {
        return response;
    }
    let path = path.trim_start_matches('/');
    let smart = smart_of(state, &repo).await;
    if let Some(s) = &smart {
        if s.flags.properties || s.flags.origin_absence {
            let period = retrieval_period(state, &repo).await;
            if !offline(state, repo.id).await && check_due(repo.id, path, period) {
                synchronise(state, &repo, s, path).await;
            }
        }
    }
    if *method == Method::GET {
        let now = chrono::Utc::now().timestamp_millis();
        if let Err(e) = count_download(state, repo.id, path, now).await {
            tracing::warn!(error = %e, key, path, "download not counted");
        }
        if smart.as_ref().is_some_and(|s| s.flags.statistics) {
            queue_push(state, repo.id, path, now);
        }
    }
    response
}

/// Check the upstream item of a cached `path` and apply the result.
async fn synchronise(state: &SharedState, repo: &FmtRepo, s: &Smart, path: &str) {
    let Some((status, _)) = upstream(state, repo.id, Method::HEAD, &join(&s.url, path), None).await
    else {
        return;
    };
    if status == StatusCode::NOT_FOUND {
        if s.flags.origin_absence {
            let _ = replace_props(
                state,
                repo.id,
                path,
                Some(&[(SOURCE_DELETED.into(), vec![SOURCE_DELETED_TEXT.into()])]),
                false,
            )
            .await;
        }
        return;
    }
    if !status.is_success() {
        return;
    }
    if s.flags.origin_absence {
        let _ = delete_key(state, repo.id, path, SOURCE_DELETED).await;
    }
    if s.flags.properties {
        let url = format!(
            "{}?properties",
            join(&format!("{}/api/storage/{}", s.base, s.upstream_key), path)
        );
        let props = match upstream(state, repo.id, Method::GET, &url, None).await {
            Some((StatusCode::OK, body)) => serde_json::from_slice::<Value>(&body)
                .ok()
                .map(|v| upstream_properties(&v)),
            Some((StatusCode::NOT_FOUND, _)) => Some(vec![]),
            _ => None,
        };
        if let Some(props) = props {
            if let Err(e) = replace_props(state, repo.id, path, Some(&props), true).await {
                tracing::warn!(error = %e, key = %repo.key, path, "properties not synchronised");
            }
        }
    }
}

/// The properties of a storage `?properties` answer.
pub fn upstream_properties(doc: &Value) -> Vec<(String, Vec<String>)> {
    doc.get("properties")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter(|(k, _)| k.as_str() != SOURCE_DELETED)
                .map(|(k, v)| {
                    let values = match v {
                        Value::Array(a) => a
                            .iter()
                            .map(|x| x.as_str().map(str::to_string).unwrap_or(x.to_string()))
                            .collect(),
                        Value::String(s) => vec![s.clone()],
                        other => vec![other.to_string()],
                    };
                    (k.clone(), values)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Set `props` on a cached item; with `all` every other key (but the
/// `sourceDeleted` mark) goes first.
async fn replace_props(
    state: &SharedState,
    repo_id: Uuid,
    path: &str,
    props: Option<&[(String, Vec<String>)]>,
    all: bool,
) -> Result<(), arsenal_store::Error> {
    let props = props.unwrap_or_default();
    let mut tx = state.db.begin().await?;
    if all {
        arsenal_store::query(
            "DELETE FROM compat_properties WHERE repository_id = $1 AND path = $2 AND key <> $3",
        )
        .bind(repo_id)
        .bind(path)
        .bind(SOURCE_DELETED)
        .execute(&mut *tx)
        .await?;
    }
    for (k, values) in props {
        arsenal_store::query(
            "DELETE FROM compat_properties WHERE repository_id = $1 AND path = $2 AND key = $3",
        )
        .bind(repo_id)
        .bind(path)
        .bind(k)
        .execute(&mut *tx)
        .await?;
        for v in values {
            arsenal_store::query(
                "INSERT INTO compat_properties (repository_id, path, key, value) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
            )
            .bind(repo_id)
            .bind(path)
            .bind(k)
            .bind(v)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await
}

async fn delete_key(
    state: &SharedState,
    repo_id: Uuid,
    path: &str,
    key: &str,
) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "DELETE FROM compat_properties WHERE repository_id = $1 AND path = $2 AND key = $3",
    )
    .bind(repo_id)
    .bind(path)
    .bind(key)
    .execute(&state.db)
    .await
    .map(|_| ())
}

// --------------------------------------------------------- statistics ----

async fn count_download(
    state: &SharedState,
    repo_id: Uuid,
    path: &str,
    at_ms: i64,
) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "INSERT INTO compat_download_stats (repository_id, path, download_count, last_downloaded) \
         VALUES ($1, $2, 1, $3) ON CONFLICT (repository_id, path) DO UPDATE SET \
           download_count = compat_download_stats.download_count + 1, \
           last_downloaded = GREATEST(compat_download_stats.last_downloaded, $3)",
    )
    .bind(repo_id)
    .bind(path)
    .bind(at_ms)
    .execute(&state.db)
    .await
    .map(|_| ())
}

/// Pending pushes: remote id → path → (downloads, last download ms).
type Pending = HashMap<Uuid, HashMap<String, (i64, i64)>>;

fn pending() -> &'static Mutex<Pending> {
    static P: OnceLock<Mutex<Pending>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// Add one download to the batch of `repo`, add `(count, last)` pairs.
pub fn add_pending(batch: &mut HashMap<String, (i64, i64)>, path: &str, at_ms: i64) {
    let e = batch.entry(path.to_string()).or_insert((0, 0));
    e.0 += 1;
    e.1 = e.1.max(at_ms);
}

fn queue_push(state: &SharedState, repo_id: Uuid, path: &str, at_ms: i64) {
    {
        let mut p = pending().lock().unwrap_or_else(|e| e.into_inner());
        add_pending(p.entry(repo_id).or_default(), path, at_ms);
    }
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_ok() {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(PUSH_INTERVAL).await;
                flush(&state).await;
            }
        });
    }
}

/// The batch with each path's last download time taken from the counters
/// the cache's `?stats` reports (`storage_ext::stats`, the native download
/// recorder), so the upstream's `remoteLastDownloaded` equals the cache's
/// `lastDownloaded` (REQ-AF-FORMATS-JVM-023). Paths without a recorded
/// download keep the time [`after_read`] saw.
async fn with_recorded_times(
    state: &SharedState,
    repo_id: Uuid,
    batch: HashMap<String, (i64, i64)>,
) -> HashMap<String, (i64, i64)> {
    let keys: Vec<crate::compat::storage_ext::stats::ItemKey> =
        batch.keys().map(|p| (repo_id, p.clone())).collect();
    let recorded: HashMap<String, i64> =
        match crate::compat::storage_ext::stats::load(&state.db, &keys).await {
            Ok(stats) => stats
                .into_iter()
                .filter_map(|((_, p), s)| Some((p, s.last_downloaded?.timestamp_millis())))
                .collect(),
            Err(e) => {
                tracing::warn!(error = %e, "download times not loaded for the statistics push");
                HashMap::new()
            }
        };
    restamp(batch, &recorded)
}

/// `batch` with the last download time of every path `recorded` knows
/// replaced by the recorded one.
pub fn restamp(
    mut batch: HashMap<String, (i64, i64)>,
    recorded: &HashMap<String, i64>,
) -> HashMap<String, (i64, i64)> {
    for (path, (_, last)) in batch.iter_mut() {
        let key = crate::compat::storage_ext::stats::stored_path(path);
        if let Some(at) = recorded.get(&key) {
            *last = *at;
        }
    }
    batch
}

/// The push body of one batch.
pub fn push_entries(batch: &HashMap<String, (i64, i64)>) -> Value {
    let mut entries: Vec<Value> = batch
        .iter()
        .map(|(path, (count, last))| {
            json!({"path": path, "downloadCount": count, "lastDownloaded": last})
        })
        .collect();
    entries.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Value::Array(entries)
}

async fn flush(state: &SharedState) {
    let batches: Pending =
        std::mem::take(&mut *pending().lock().unwrap_or_else(|e| e.into_inner()));
    for (repo_id, batch) in batches {
        let key: Option<String> =
            arsenal_store::query_scalar("SELECT key FROM repositories WHERE id = $1")
                .bind(repo_id)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten();
        let Some(repo) = (match key {
            Some(k) => hooks::repo(state, &k).await,
            None => None,
        }) else {
            continue;
        };
        let Some(s) = smart_of(state, &repo).await.filter(|s| s.flags.statistics) else {
            continue;
        };
        let batch = with_recorded_times(state, repo_id, batch).await;
        let url = format!(
            "{}/api/storage/statistics/{}",
            s.base,
            urlencoding::encode(&s.upstream_key)
        );
        let body = serde_json::to_vec(&push_entries(&batch)).unwrap_or_default();
        match upstream(state, repo_id, Method::PUT, &url, Some(body)).await {
            Some((st, _)) if st.is_success() => {}
            other => tracing::warn!(
                key = %repo.key,
                status = ?other.map(|o| o.0),
                "download statistics not pushed upstream"
            ),
        }
    }
}

/// `PUT api/storage/statistics/<repo>[/<prefix>]` (REQ-AF-STORAGE-023/043):
/// a JSON array of download-statistics entries; each entry's `path` (or
/// `repoPath`) below the route path gets its remote counters raised by the
/// entry's `downloadCount` (and `remoteDownloadCount`). `rest` is the
/// decoded route path after `statistics/`.
pub async fn receive_statistics(
    state: &SharedState,
    user: &AuthExtension,
    rest: &str,
    body: &[u8],
) -> Response {
    let entries = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Array(a)) => a,
        Ok(_) => {
            return ArtifactoryError::bad_request(
                "Could not process JSON: expected an array of statistics entries",
            )
            .into_response()
        }
        Err(e) => {
            return ArtifactoryError::bad_request(format!("Could not process JSON: {e}"))
                .into_response()
        }
    };
    let rest = rest.trim_matches('/');
    let (key, prefix) = rest.split_once('/').unwrap_or((rest, ""));
    let repo_id: Option<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM repositories WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some(repo_id) = repo_id else {
        return StatusCode::OK.into_response();
    };
    match crate::compat::auth::may_access_repo(state, user, repo_id, "read").await {
        Ok(true) => {}
        _ => {
            return ArtifactoryError::forbidden("Not enough permissions to read the item")
                .into_response()
        }
    }
    for e in entries {
        let Some(p) = entry_path(&e, prefix) else {
            continue;
        };
        let n = |k: &str| e.get(k).and_then(Value::as_i64).unwrap_or(0);
        let count = n("downloadCount") + n("remoteDownloadCount");
        let last = n("lastDownloaded").max(n("remoteLastDownloaded"));
        let by = e
            .get("lastDownloadedBy")
            .and_then(Value::as_str)
            .map(str::to_string);
        if count <= 0 {
            continue;
        }
        let r = arsenal_store::query(
            "INSERT INTO compat_download_stats (repository_id, path, remote_download_count, \
                 remote_last_downloaded, remote_last_downloaded_by) VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (repository_id, path) DO UPDATE SET \
               remote_download_count = compat_download_stats.remote_download_count + $3, \
               remote_last_downloaded = GREATEST(compat_download_stats.remote_last_downloaded, $4), \
               remote_last_downloaded_by = COALESCE($5, compat_download_stats.remote_last_downloaded_by)",
        )
        .bind(repo_id)
        .bind(&p)
        .bind(count)
        .bind(last)
        .bind(by)
        .execute(&state.db)
        .await;
        if let Err(err) = r {
            tracing::warn!(error = %err, key, path = %p, "statistics entry not applied");
        }
    }
    StatusCode::OK.into_response()
}

/// The repository path an entry names below the route `prefix`.
pub fn entry_path(entry: &Value, prefix: &str) -> Option<String> {
    let p = entry
        .get("path")
        .or_else(|| entry.get("repoPath"))
        .and_then(Value::as_str)?
        .trim_matches('/');
    let full = match (prefix.trim_matches('/'), p) {
        ("", p) => p.to_string(),
        (pre, "") => pre.to_string(),
        (pre, p) => format!("{pre}/{p}"),
    };
    (!full.is_empty()
        && full
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != ".."))
    .then_some(full)
}

/// The `?stats` document of `path` in repository `repo_id` (`uri` is the
/// storage URI).
pub async fn stats(state: &SharedState, repo_id: Uuid, path: &str, uri: &str) -> Value {
    type Row = (i64, i64, Option<String>, i64, i64, Option<String>);
    let row: Option<Row> = arsenal_store::query_as(
        "SELECT download_count, last_downloaded, last_downloaded_by, remote_download_count, \
                remote_last_downloaded, remote_last_downloaded_by \
         FROM compat_download_stats WHERE repository_id = $1 AND path = $2",
    )
    .bind(repo_id)
    .bind(path.trim_matches('/'))
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let (dc, ld, by, rdc, rld, rby) = row.unwrap_or((0, 0, None, 0, 0, None));
    let mut m = Map::new();
    m.insert("uri".into(), json!(uri));
    m.insert("downloadCount".into(), json!(dc));
    m.insert("lastDownloaded".into(), json!(ld));
    if let Some(by) = by {
        m.insert("lastDownloadedBy".into(), json!(by));
    }
    m.insert("remoteDownloadCount".into(), json!(rdc));
    m.insert("remoteLastDownloaded".into(), json!(rld));
    if let Some(by) = rby {
        m.insert("remoteLastDownloadedBy".into(), json!(by));
    }
    Value::Object(m)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {

    #[test]
    fn origin_absence_keeps_cached_items() {
        let block = |enabled: bool, absence: bool| json!({"enabled": enabled, "source": {"originAbsenceDetection": absence}});
        assert_eq!(super::absence_policy(&block(true, true)), Some("keep"));
        assert_eq!(super::absence_policy(&block(true, false)), None);
        assert_eq!(super::absence_policy(&block(false, true)), None);
        assert_eq!(super::absence_policy(&json!({})), None);
    }

    use super::*;

    const ALL: &str = r#"{"enabled":true,"statistics":{"enabled":true},"properties":{"enabled":true},"source":{"originAbsenceDetection":true}}"#;

    #[test]
    fn read_back_fills_and_needs_credentials() {
        let all: Value = serde_json::from_str(ALL).unwrap();
        assert_eq!(read_back(Some(&all), true), all);
        let mut off = all.clone();
        off["enabled"] = json!(false);
        assert_eq!(read_back(Some(&all), false), off);
        assert_eq!(read_back(None, true), default_block());
        let partial = json!({"enabled": true, "statistics": {"enabled": "x"}});
        let f = Flags::of(Some(&read_back(Some(&partial), true)));
        assert_eq!(
            f,
            Flags {
                enabled: true,
                ..Flags::default()
            }
        );
    }

    #[test]
    fn upstream_repositories_of_urls() {
        assert_eq!(
            upstream_repo("http://h:8/artifactory/src/"),
            Some(("http://h:8/artifactory".into(), "src".into()))
        );
        assert_eq!(
            upstream_repo("http://h/artifactory/api/nuget/src"),
            Some(("http://h/artifactory".into(), "src".into()))
        );
        assert_eq!(upstream_repo("https://repo1.maven.org/maven2/"), None);
        assert_eq!(upstream_repo("http://h/artifactory/api/nuget"), None);
    }

    #[test]
    fn properties_of_a_storage_answer() {
        let doc =
            json!({"properties": {"color": ["red"], "sourceDeleted": ["x"], "n": "1"}, "uri": "u"});
        let mut p = upstream_properties(&doc);
        p.sort();
        assert_eq!(
            p,
            vec![
                ("color".into(), vec!["red".into()]),
                ("n".into(), vec!["1".into()])
            ]
        );
        assert!(upstream_properties(&json!({})).is_empty());
    }

    #[test]
    fn restamp_takes_the_recorded_download_time() {
        let mut batch = std::collections::HashMap::new();
        super::add_pending(&mut batch, "a/x.jar", 5);
        super::add_pending(&mut batch, "a/x.jar", 9);
        super::add_pending(&mut batch, "b/y.jar", 7);
        let recorded = [("a/x.jar".to_string(), 8)].into_iter().collect();
        let out = super::restamp(batch, &recorded);
        assert_eq!(out["a/x.jar"], (2, 8));
        assert_eq!(out["b/y.jar"], (1, 7));
    }

    #[test]
    fn batches_and_entries() {
        let mut b = HashMap::new();
        add_pending(&mut b, "a/b.jar", 5);
        add_pending(&mut b, "a/b.jar", 3);
        add_pending(&mut b, "c.jar", 9);
        assert_eq!(b["a/b.jar"], (2, 5));
        let e = push_entries(&b);
        assert_eq!(e[0]["path"], "a/b.jar");
        assert_eq!(e[0]["downloadCount"], 2);
        assert_eq!(e[1]["lastDownloaded"], 9);
        assert_eq!(entry_path(&e[0], ""), Some("a/b.jar".into()));
        assert_eq!(entry_path(&e[0], "x/"), Some("x/a/b.jar".into()));
        assert_eq!(entry_path(&json!({"path": "../x"}), ""), None);
        assert_eq!(entry_path(&json!({}), "p"), None);
    }

    #[test]
    fn checks_are_due_once_per_period() {
        let id = Uuid::new_v4();
        assert!(check_due(id, "p", Duration::from_secs(60)));
        assert!(!check_due(id, "p", Duration::from_secs(60)));
        assert!(check_due(id, "p", Duration::ZERO));
    }
}
