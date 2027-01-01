//! Federation engine reads, member queues and member administration of one
//! JPD (plan 11.7; REQ-FEDERATION-031, 036-039).
//!
//! This deployment runs no federation engine, so there is no event queue
//! towards a peer. A member *queue* is addressed by `{remoteUrl,
//! remoteRepoKey, repoKey}` and exists when `repoKey` is a federated
//! repository with that member in its stored list ([`super::members`]).
//!
//! - `GET api/federation/binaries/rtfs` (admin): `{enabled:false,
//!   active:false}`; `GET migration/status`: bare `MIGRATION_COMPLETED`;
//!   `GET migration/status/verbose`: `{repoMigrationStatuses:[]}`.
//!   `GET migration` is not a read route: `405`.
//! - `PUT queue/stop` and `POST queue/reset` (admin): `202` with a summary
//!   for an existing queue (nothing is queued, so nothing moves), `400`
//!   otherwise. A reset `state` outside the five tokens is a parse error.
//!   `PUT queue/state/<state>`: a JSON body is `415`, an unknown state `404`,
//!   a known one `204` for an existing queue (query `repoKey`, `remoteUrl`,
//!   `remoteRepoKey`). `PUT queue/deregister` is refused to users (`403`),
//!   as on the original.
//! - `POST updateMemberUrl` (admin): rewrites every stored member whose URL
//!   starts with `oldBaseUrl` to `newBaseUrl`, across all federated
//!   repositories, and answers the original's text. Non-HTTP(S) values are
//!   `400`; `{}` is the original's null-to-null no-op.
//! - `POST member/enable`, `POST disableRemoteMember` (admin, mirror-member
//!   JSON, query `repoKey`): toggle `enabled` on the addressed member of
//!   `repoKey` only; without a repository nothing changes. The answer is the
//!   original's text in either case.
//!
//! Writes hold the row lock of the repository config and leave a native
//! `SETTING_CHANGED` audit row. Anonymous callers get `401` from the
//! extractors.

use std::collections::HashMap;

use axum::{
    body::Bytes,
    extract::OriginalUri,
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::services::audit_service::{
    audit_fire_and_forget, AuditAction, AuditEntry, ResourceType,
};

use super::internal::{is_multipart, member_control_refusal, string_field};
use super::members::{self, Member};

const API: &str = "/artifactory/api/federation";

/// The member queue states of `queue/state/<s>` and `queue/reset`.
pub const QUEUE_STATES: [&str; 5] = [
    "HEALTHY",
    "PENDING_FS",
    "STOPPED",
    "ERROR",
    "DISABLED_BY_SYSTEM",
];
/// The migration state of an instance that never ran the legacy engine.
pub const MIGRATION_STATE: &str = "MIGRATION_COMPLETED";
pub const PARSE_ERROR: &str = "An error has occurred while attempting to parse the sent JSON";
pub const BAD_URLS: &str = "Replace URL is unavailable for these URLs, Urls incorrect";

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{API}/binaries/rtfs"), get(binaries_rtfs))
        .route(&format!("{API}/migration"), get(migration_read))
        .route(&format!("{API}/migration/status"), get(migration_status))
        .route(
            &format!("{API}/migration/status/verbose"),
            get(migration_verbose),
        )
        .route(&format!("{API}/queue/stop"), put(queue_stop))
        .route(&format!("{API}/queue/deregister"), put(queue_deregister))
        .route(&format!("{API}/queue/state/{{state}}"), put(queue_state))
        .route(&format!("{API}/queue/reset"), post(queue_reset))
        .route(&format!("{API}/updateMemberUrl"), post(update_member_url))
        .route(&format!("{API}/member/enable"), post(member_enable))
        .route(&format!("{API}/disableRemoteMember"), post(member_disable))
}

fn text(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain")], body).into_response()
}

fn internal(e: impl std::fmt::Display) -> ArtifactoryError {
    // The cause is only logged (review m6).
    tracing::error!(error = %e, "compat federation request failed");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

fn json_body(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

// ---------------------------------------------------------------- reads

async fn binaries_rtfs(_a: CompatAdmin) -> Json<Value> {
    Json(json!({ "enabled": false, "active": false }))
}

async fn migration_read(_a: CompatAdmin) -> ArtifactoryError {
    ArtifactoryError::new(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed")
}

async fn migration_status(_a: CompatAdmin) -> Response {
    text(StatusCode::OK, MIGRATION_STATE.into())
}

async fn migration_verbose(_a: CompatAdmin) -> Json<Value> {
    Json(json!({ "repoMigrationStatuses": [] }))
}

// --------------------------------------------------------------- queues

/// One member queue address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRef {
    pub remote_url: Option<String>,
    pub remote_repo_key: Option<String>,
    pub repo_key: Option<String>,
}

impl QueueRef {
    pub fn of(v: &Value) -> Self {
        let s = |f: &str| string_field(v, f).map(str::to_string);
        Self {
            remote_url: s("remoteUrl"),
            remote_repo_key: s("remoteRepoKey"),
            repo_key: s("repoKey"),
        }
    }

    fn of_query(q: &HashMap<String, String>) -> Self {
        let v = json!(q);
        Self::of(&v)
    }

    fn key_text(&self) -> &str {
        self.repo_key.as_deref().unwrap_or("null")
    }

    /// Whether `member` is the remote end of this queue: its URL is
    /// `remoteUrl`, or `remoteUrl` + `/` + `remoteRepoKey`.
    pub fn addresses(&self, member: &Member) -> bool {
        let Some(url) = self.remote_url.as_deref() else {
            return false;
        };
        let url = url.trim_end_matches('/');
        let m = member.url.trim_end_matches('/');
        m == url
            || self
                .remote_repo_key
                .as_deref()
                .is_some_and(|k| m == format!("{url}/{k}"))
    }
}

/// A queue `state` token, or `None` when it is not one of the five.
pub fn queue_state_of(s: &str) -> Option<&'static str> {
    QUEUE_STATES.iter().copied().find(|t| *t == s)
}

/// The refusal of a reset whose queue is not a federated repository's.
pub fn reset_refusal(key: &str) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!(
        "Failed to reset queue {key} due to: Repository {key} doesn't exists as federated repo"
    ))
}

/// The stored member list of federated repository `key`, `None` when the
/// repository is not federated.
async fn federation_members(
    state: &SharedState,
    key: &str,
) -> Result<Option<Vec<Member>>, ArtifactoryError> {
    let config: Option<Value> = arsenal_store::query_scalar(
        "SELECT c.config FROM compat_repo_config c \
         JOIN repositories r ON r.id = c.repository_id WHERE r.key = $1",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .map_err(internal)?;
    Ok(config.and_then(|c| super::status::federation_of(key.to_string(), &c).map(|f| f.members)))
}

/// Whether `q` names an existing member queue.
async fn queue_exists(state: &SharedState, q: &QueueRef) -> Result<bool, ArtifactoryError> {
    let Some(key) = q.repo_key.as_deref() else {
        return Ok(false);
    };
    Ok(federation_members(state, key)
        .await?
        .is_some_and(|ms| ms.iter().any(|m| q.addresses(m))))
}

fn summary(q: &QueueRef, op: &str) -> Value {
    json!({
        "repoKey": q.repo_key,
        "remoteUrl": q.remote_url,
        "remoteRepoKey": q.remote_repo_key,
        "operation": op,
        "remainingEvents": 0,
    })
}

async fn queue_stop(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ArtifactoryError> {
    let q = QueueRef::of(&json_body(&body));
    if !queue_exists(&state, &q).await? {
        return Err(ArtifactoryError::bad_request(format!(
            "Failed to stop queue {} due to: invalid queue or member data",
            q.key_text()
        )));
    }
    Ok((StatusCode::ACCEPTED, Json(summary(&q, "STOP"))))
}

async fn queue_deregister(_u: CompatUser) -> ArtifactoryError {
    ArtifactoryError::forbidden("Forbidden")
}

async fn queue_state(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    Path(s): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ArtifactoryError> {
    // The media type is checked before the route's state token.
    if !body.is_empty() || is_json_or_multipart(&headers) {
        return Err(ArtifactoryError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unsupported Media Type",
        ));
    }
    if queue_state_of(&s).is_none() {
        return Err(ArtifactoryError::not_found("Not Found"));
    }
    let q = QueueRef::of_query(&q);
    if !queue_exists(&state, &q).await? {
        return Err(ArtifactoryError::bad_request(format!(
            "Failed to move queue {} to {s}: invalid queue or member data",
            q.key_text()
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

fn is_json_or_multipart(headers: &HeaderMap) -> bool {
    is_multipart(headers)
        || headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.contains("json"))
}

/// The queue and state of a reset body, or its parse refusal.
pub fn parse_reset(body: &[u8]) -> Result<(QueueRef, Option<&'static str>), ArtifactoryError> {
    let v = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(body)
            .map_err(|_| ArtifactoryError::bad_request(PARSE_ERROR))?
    };
    let state = match v.get("state") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            Some(queue_state_of(s).ok_or_else(|| ArtifactoryError::bad_request(PARSE_ERROR))?)
        }
        Some(_) => return Err(ArtifactoryError::bad_request(PARSE_ERROR)),
    };
    Ok((QueueRef::of(&v), state))
}

async fn queue_reset(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ArtifactoryError> {
    let (q, to) = parse_reset(&body)?;
    let key = q.key_text().to_string();
    let Some(ms) = (match q.repo_key.as_deref() {
        Some(k) => federation_members(&state, k).await?,
        None => None,
    }) else {
        return Err(reset_refusal(&key));
    };
    if !ms.iter().any(|m| q.addresses(m)) {
        return Err(ArtifactoryError::bad_request(format!(
            "Failed to reset queue {key} due to: invalid queue or member data"
        )));
    }
    let mut doc = summary(&q, "RESET");
    doc["state"] = json!(to.unwrap_or("HEALTHY"));
    Ok((StatusCode::ACCEPTED, Json(doc)))
}

// ------------------------------------------------------ member rewrites

/// Whether `s` is an absolute HTTP(S) URL with a host.
pub fn is_http_url(s: &str) -> bool {
    url::Url::parse(s)
        .ok()
        .is_some_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
}

/// The `(old, new)` base URLs of an `updateMemberUrl` body: `None` for the
/// null-to-null no-op of `{}`, a refusal when either is not a URL.
pub fn parse_rebind(body: &[u8]) -> Result<Option<(String, String)>, ArtifactoryError> {
    let v = json_body(body);
    let old = string_field(&v, "oldBaseUrl");
    let new = string_field(&v, "newBaseUrl");
    match (old, new) {
        (None, None) => Ok(None),
        (Some(_), Some(n)) if members::has_userinfo(n) => {
            Err(ArtifactoryError::bad_request(members::USERINFO_REFUSED))
        }
        (Some(o), Some(n)) if is_http_url(o) && is_http_url(n) => {
            Ok(Some((o.to_string(), n.to_string())))
        }
        _ => Err(ArtifactoryError::bad_request(BAD_URLS)),
    }
}

/// `url` with the base `old` replaced by `new`, `None` when it does not
/// start with `old` at a path boundary.
pub fn rebind(url: &str, old: &str, new: &str) -> Option<String> {
    let old = old.trim_end_matches('/');
    // Scheme and host compare case-insensitively, as the member dedup does
    // (review M8). ASCII lowering keeps byte offsets.
    if !url.is_char_boundary(old.len().min(url.len()))
        || !url
            .to_ascii_lowercase()
            .starts_with(&old.to_ascii_lowercase())
    {
        return None;
    }
    let rest = &url[old.len()..];
    (rest.is_empty() || rest.starts_with('/'))
        .then(|| format!("{}{rest}", new.trim_end_matches('/')))
}

/// `members` with every URL under `old` rebound to `new`; `None` when no
/// member changed. `is_own` names this instance's own member, which is
/// never rewritten (review M8); a rebound member that duplicates another
/// (compared as the member dedup does) is dropped.
pub fn rebind_members(
    members: &[Member],
    old: &str,
    new: &str,
    is_own: impl Fn(&Member) -> bool,
) -> Option<Vec<Member>> {
    let mut changed = false;
    let mut out: Vec<Member> = Vec::with_capacity(members.len());
    for m in members {
        let next = match rebind(&m.url, old, new) {
            Some(url) if url != m.url && !is_own(m) => {
                changed = true;
                Member { url, ..m.clone() }
            }
            _ => m.clone(),
        };
        if out.iter().any(|o| members::same_url(&o.url, &next.url)) {
            changed = true;
            continue;
        }
        out.push(next);
    }
    changed.then_some(out)
}

/// `members` with the member `q` addresses set to `enabled`; `None` when
/// none matches.
pub fn toggle_members(members: &[Member], q: &QueueRef, enabled: bool) -> Option<Vec<Member>> {
    let mut hit = false;
    let out = members
        .iter()
        .map(|m| {
            if q.addresses(m) {
                hit = true;
                Member {
                    enabled,
                    ..m.clone()
                }
            } else {
                m.clone()
            }
        })
        .collect();
    hit.then_some(out)
}

/// Locked federated configs: every one, or only `key`'s.
async fn lock_configs(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    key: Option<&str>,
) -> Result<Vec<(Uuid, String, Value)>, ArtifactoryError> {
    arsenal_store::query_as(
        "SELECT c.repository_id, r.key, c.config FROM compat_repo_config c \
         JOIN repositories r ON r.id = c.repository_id \
         WHERE jsonb_typeof(c.config -> 'members') = 'array' \
           AND ($1::text IS NULL OR r.key = $1) \
         ORDER BY c.repository_id FOR UPDATE OF c",
    )
    .bind(key)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)
}

async fn store_members(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    id: Uuid,
    members: &[Member],
) -> Result<(), ArtifactoryError> {
    arsenal_store::query(
        "UPDATE compat_repo_config SET updated_at = now(), \
         config = jsonb_set(config, '{members}', $2) WHERE repository_id = $1",
    )
    .bind(id)
    .bind(members::to_value(members))
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(())
}

/// Apply `change` to the members of every locked config (or `key`'s);
/// returns the keys that changed.
async fn rewrite_members(
    state: &SharedState,
    key: Option<&str>,
    change: impl Fn(&str, &[Member]) -> Option<Vec<Member>>,
) -> Result<Vec<String>, ArtifactoryError> {
    let mut tx = state.db.begin().await.map_err(internal)?;
    let mut changed = Vec::new();
    for (id, k, config) in lock_configs(&mut tx, key).await? {
        let Some(fed) = super::status::federation_of(k.clone(), &config) else {
            continue;
        };
        if let Some(ms) = change(&k, &fed.members) {
            store_members(&mut tx, id, &ms).await?;
            changed.push(k);
        }
    }
    tx.commit().await.map_err(internal)?;
    Ok(changed)
}

async fn audit(state: &SharedState, user: &AuthExtension, details: Value) {
    audit_fire_and_forget(
        state.db.clone(),
        AuditEntry::for_principal(AuditAction::SettingChanged, ResourceType::Setting, user)
            .resource_name("compat.federation.members")
            .details(details),
    )
    .await;
}

async fn update_member_url(
    State(state): State<SharedState>,
    CompatAdmin(user): CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    body: Bytes,
) -> Result<Response, ArtifactoryError> {
    let Some((old, new)) = parse_rebind(&body)? else {
        return Ok(text(
            StatusCode::OK,
            "Binding URL from URL null to new null finished.".into(),
        ));
    };
    // The new base is an outbound target of every member it rebinds
    // (review M8): the same policy as a member added directly.
    let checked = new.clone();
    tokio::task::spawn_blocking(move || {
        crate::api::validation::validate_outbound_url(&checked, "New base URL")
    })
    .await
    .map_err(internal)?
    .map_err(|e| ArtifactoryError::bad_request(e.user_message()))?;
    let base = crate::compat::repos::handlers::artifactory_base(&headers, &uri);
    let repos = rewrite_members(&state, None, |key, ms| {
        rebind_members(ms, &old, &new, |m| members::is_self(&m.url, &base, key))
    })
    .await?;
    if !repos.is_empty() {
        audit(
            &state,
            &user,
            json!({ "op": "updateMemberUrl", "old": old, "new": new, "repositories": repos }),
        )
        .await;
    }
    Ok(text(
        StatusCode::OK,
        format!("Binding URL from URL {old} to new {new} finished."),
    ))
}

async fn member_toggle(
    state: SharedState,
    user: AuthExtension,
    repo: Option<String>,
    body: Bytes,
    enabled: bool,
) -> Result<Response, ArtifactoryError> {
    if let Some(e) = member_control_refusal(&body) {
        return Err(e);
    }
    let q = QueueRef::of(&json_body(&body));
    let remote = q.remote_url.clone().unwrap_or_default();
    let repo = repo.filter(|r| !r.trim().is_empty());
    if let Some(key) = repo.as_deref() {
        let q = QueueRef {
            remote_repo_key: string_field(&json_body(&body), "remoteKey").map(str::to_string),
            ..q
        };
        let changed = rewrite_members(&state, Some(key), |_, ms| {
            toggle_members(ms, &q, enabled).filter(|out| out != ms)
        })
        .await?;
        if !changed.is_empty() {
            audit(
                &state,
                &user,
                json!({ "op": "memberEnabled", "repository": key, "member": remote, "enabled": enabled }),
            )
            .await;
        }
    }
    let word = if enabled { "enabled" } else { "disabled" };
    Ok(text(
        StatusCode::OK,
        format!(
            "Member {remote} {word} for local repo {}",
            repo.as_deref().unwrap_or("null")
        ),
    ))
}

fn repo_param(q: &HashMap<String, String>) -> Option<String> {
    q.get("repoKey").or_else(|| q.get("repo")).cloned()
}

async fn member_enable(
    State(state): State<SharedState>,
    CompatAdmin(user): CompatAdmin,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Result<Response, ArtifactoryError> {
    member_toggle(state, user, repo_param(&q), body, true).await
}

async fn member_disable(
    State(state): State<SharedState>,
    CompatAdmin(user): CompatAdmin,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Result<Response, ArtifactoryError> {
    member_toggle(state, user, repo_param(&q), body, false).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn m(url: &str, enabled: bool) -> Member {
        Member {
            url: url.into(),
            enabled,
        }
    }

    #[test]
    fn queue_addresses_member_url_or_url_plus_key() {
        let q = QueueRef::of(&json!({
            "remoteUrl": "https://p/artifactory", "remoteRepoKey": "x", "repoKey": "k"
        }));
        assert!(q.addresses(&m("https://p/artifactory/x", true)));
        assert!(!q.addresses(&m("https://p/artifactory/y", true)));
        let q2 = QueueRef::of(&json!({ "remoteUrl": "https://p/artifactory/x/" }));
        assert!(q2.addresses(&m("https://p/artifactory/x", true)));
        assert!(!QueueRef::of(&json!({})).addresses(&m("https://p", true)));
    }

    #[test]
    fn reset_parsing() {
        let (q, s) = parse_reset(b"{}").unwrap();
        assert_eq!(q.key_text(), "null");
        assert_eq!(s, None);
        assert_eq!(
            reset_refusal("null").messages,
            vec!["Failed to reset queue null due to: Repository null doesn't exists as federated repo"]
        );
        let (q, s) = parse_reset(br#"{"repoKey":"k","state":"STOPPED"}"#).unwrap();
        assert_eq!(q.repo_key.as_deref(), Some("k"));
        assert_eq!(s, Some("STOPPED"));
        for b in [r#"{"state":"BOGUS"}"#, r#"{"state":1}"#, "not json"] {
            let e = parse_reset(b.as_bytes()).unwrap_err();
            assert_eq!(e.messages, vec![PARSE_ERROR], "{b}");
        }
        assert!(parse_reset(b"").is_ok());
    }

    #[test]
    fn queue_states() {
        for s in QUEUE_STATES {
            assert_eq!(queue_state_of(s), Some(s));
        }
        assert_eq!(queue_state_of("BOGUS"), None);
        assert_eq!(queue_state_of("healthy"), None);
    }

    #[test]
    fn rebind_body() {
        assert_eq!(parse_rebind(b"{}").unwrap(), None);
        assert_eq!(parse_rebind(b"").unwrap(), None);
        assert_eq!(
            parse_rebind(br#"{"oldBaseUrl":"https://a","newBaseUrl":"http://b:8"}"#).unwrap(),
            Some(("https://a".into(), "http://b:8".into()))
        );
        for b in [
            r#"{"oldBaseUrl":"notaurl","newBaseUrl":"alsonot"}"#,
            r#"{"oldBaseUrl":"https://a"}"#,
            r#"{"oldBaseUrl":"ftp://a","newBaseUrl":"https://b"}"#,
        ] {
            assert_eq!(
                parse_rebind(b.as_bytes()).unwrap_err().messages,
                vec![BAD_URLS],
                "{b}"
            );
        }
    }

    #[test]
    fn rebinding_respects_path_boundaries() {
        assert_eq!(
            rebind("https://a/artifactory/x", "https://a/", "https://b").as_deref(),
            Some("https://b/artifactory/x")
        );
        assert_eq!(
            rebind("https://a", "https://a", "https://b").as_deref(),
            Some("https://b")
        );
        assert_eq!(
            rebind("https://ab/artifactory/x", "https://a", "https://b"),
            None
        );
        let ms = vec![
            m("https://self/artifactory/k", true),
            m("https://a/artifactory/x", false),
        ];
        let out = rebind_members(&ms, "https://a", "https://c", |_| false).unwrap();
        assert_eq!(out[0], ms[0]);
        assert_eq!(out[1], m("https://c/artifactory/x", false));
        assert!(rebind_members(&ms, "https://none", "https://c", |_| false).is_none());
    }

    /// Review M8: the own member is never rebound, matching ignores the
    /// case of scheme and host, and a rebind that collides is deduplicated.
    #[test]
    fn rebinding_skips_the_own_member_and_dedups() {
        let ms = vec![
            m("https://self/artifactory/k", true),
            m("https://c/artifactory/x", true),
            m("HTTPS://A/artifactory/x", false),
        ];
        let own = |x: &Member| x.url == "https://self/artifactory/k";
        let out = rebind_members(&ms, "https://self", "https://evil", own);
        assert!(out.is_none(), "the own member stays: {out:?}");
        let out = rebind_members(&ms, "https://a", "https://C", own).unwrap();
        assert_eq!(out, vec![ms[0].clone(), ms[1].clone()]);
        assert_eq!(rebind("é", "https://a", "https://b"), None);
    }

    #[test]
    fn toggling_changes_only_the_addressed_member() {
        let ms = vec![
            m("https://self/artifactory/k", true),
            m("https://a/artifactory/x", true),
        ];
        let q =
            QueueRef::of(&json!({ "remoteUrl": "https://a/artifactory", "remoteRepoKey": "x" }));
        let out = toggle_members(&ms, &q, false).unwrap();
        assert_eq!(
            out,
            vec![ms[0].clone(), m("https://a/artifactory/x", false)]
        );
        let none = QueueRef::of(&json!({ "remoteUrl": "https://z" }));
        assert!(toggle_members(&ms, &none, false).is_none());
    }

    #[test]
    fn url_check() {
        assert!(is_http_url("https://x.invalid"));
        assert!(is_http_url("http://x:8080/a"));
        assert!(!is_http_url("notaurl"));
        assert!(!is_http_url("file:///etc"));
    }
}
