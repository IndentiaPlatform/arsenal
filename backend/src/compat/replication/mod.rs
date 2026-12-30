//! Replication configuration API (PLAN-core 2.6.2; REQ-AF-REPOS-018 020 021
//! 036 042).
//!
//! - `PUT|GET|POST|DELETE api/replications/<key>`: one target (`DELETE
//!   ?url=` removes one target of a multi-push);
//! - `PUT|POST api/replications/multiple/<key>`: several push targets sharing
//!   `cronExp`;
//! - `POST api/replications/{enable,disable}`: by target URL;
//! - `GET api/replications`: every replication, without credentials;
//! - `GET api/replications/channels[/<key>]`: event pull channels;
//! - `GET api/replication/<key>`: run status;
//! - `POST api/replication/replicate/file[/streaming]/...`: the receiver
//!   routes, which need the `X-Auth-Token-Delegate` header of a source
//!   instance and refuse without it.
//!
//! A local repository pushes to target URLs; a remote repository pulls from
//! its own upstream and is stored with `url IS NULL`. Virtual repositories
//! cannot replicate. Passwords are kept encrypted (the fork's
//! [`encrypt_credentials`]) and only rendered as ciphertext.
//!
//! [`encrypt_credentials`]: crate::services::encryption::encrypt_credentials

use axum::{
    body::Bytes,
    extract::{Path, RawQuery, State},
    http::{HeaderMap, StatusCode, Uri},
    routing::{get, post, put},
    Json, Router,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::SharedState;
use crate::models::repository::{Repository, RepositoryType};

use super::auth::CompatAdmin;
use super::error::ArtifactoryError;

pub mod exec;
pub mod model;
pub mod store;

use model::{IncludeBody, MultipleBody, Target, TargetBody};

type ApiResult<T> = Result<T, ArtifactoryError>;

const P: &str = "/artifactory/api/replications";

/// Every route of this module, reached through [`super::yielded`] behind
/// compat auth.
pub fn routes() -> Router<SharedState> {
    receiver_routes()
        .route(P, get(list_all))
        .route(&format!("{P}/channels"), get(channels_all))
        .route(&format!("{P}/channels/{{key}}"), get(channels_of))
        .route(&format!("{P}/enable"), post(enable))
        .route(&format!("{P}/disable"), post(disable))
        .route(
            &format!("{P}/multiple/{{key}}"),
            put(put_multiple).post(post_multiple),
        )
        .route(
            &format!("{P}/{{key}}"),
            get(get_one).put(put_one).post(post_one).delete(delete_one),
        )
        .route("/artifactory/api/replication/{key}", get(status))
        .route(
            "/artifactory/api/replication/execute/{key}",
            post(exec::execute),
        )
}

/// The receiver routes; generic so tests can build them bare.
fn receiver_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(
            "/artifactory/api/replication/replicate/file/streaming/{*path}",
            post(receiver),
        )
        .route(
            "/artifactory/api/replication/replicate/file/{*path}",
            post(receiver),
        )
}

async fn receiver(headers: HeaderMap) -> ArtifactoryError {
    if headers.contains_key(model::DELEGATE_HEADER) {
        ArtifactoryError::new(
            StatusCode::NOT_IMPLEMENTED,
            "Inbound replication from another instance is not supported",
        )
    } else {
        ArtifactoryError::bad_request(format!(
            "Missing required header {}",
            model::DELEGATE_HEADER
        ))
    }
}

// ---------------------------------------------------------------- helpers

fn parse<T: DeserializeOwned>(body: &[u8]) -> ApiResult<T> {
    serde_json::from_slice(body)
        .map_err(|e| ArtifactoryError::bad_request(format!("Invalid replication body: {e}")))
}

fn encrypt(password: &str) -> Vec<u8> {
    crate::services::encryption::encrypt_credentials(
        password,
        &crate::services::auth_config_service::encryption_key(),
    )
}

fn validate(t: &Target) -> ApiResult<()> {
    model::validate_target(t).map_err(|(code, msg)| {
        ArtifactoryError::new(
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
            msg,
        )
    })
}

/// The repository named `key`, refused when it cannot replicate.
async fn repo(state: &SharedState, key: &str) -> ApiResult<Repository> {
    let repo = match state.create_repository_service().get_by_key(key).await {
        Ok(r) => r,
        Err(crate::error::AppError::NotFound(_)) => {
            return Err(ArtifactoryError::bad_request(format!(
                "Could not find repository '{key}'"
            )))
        }
        Err(e) => return Err(e.into()),
    };
    if repo.repo_type == RepositoryType::Virtual {
        return Err(ArtifactoryError::bad_request(format!(
            "Repository '{key}' is a virtual repository: replication is supported for local \
             and remote repositories only"
        )));
    }
    Ok(repo)
}

fn is_pull(repo: &Repository) -> bool {
    repo.repo_type == RepositoryType::Remote
}

fn same_url(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.trim_end_matches('/') == b.trim_end_matches('/'),
        (None, None) => true,
        _ => false,
    }
}

/// The URL a target of `repo` is stored with: required for a push, none for
/// a pull (a remote replicates from its own upstream).
fn target_url(repo: &Repository, body: &TargetBody) -> ApiResult<Option<String>> {
    if is_pull(repo) {
        return Ok(None);
    }
    match body.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        Some(u) => Ok(Some(u.to_string())),
        None => Err(ArtifactoryError::bad_request(
            "url is required for a push replication of a local repository",
        )),
    }
}

/// `existing` target with the same URL (kept: id, key, run state) or a new
/// one, with `body` applied.
fn merged(repo: &Repository, existing: &[Target], body: &TargetBody) -> ApiResult<Target> {
    let url = target_url(repo, body)?;
    let mut t = existing
        .iter()
        .find(|t| same_url(t.url.as_deref(), url.as_deref()))
        .cloned()
        .unwrap_or_else(|| Target::new(repo.id));
    t.url = url;
    t.apply(body, encrypt);
    Ok(t)
}

// ----------------------------------------------------------- single target

async fn get_one(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    let repo = repo(&state, &key).await?;
    let targets = store::list(&state.db, repo.id).await?;
    if targets.is_empty() {
        return Err(ArtifactoryError::not_found(format!(
            "Could not find replication for repository '{key}'"
        )));
    }
    Ok(Json(read_body(
        targets
            .iter()
            .map(|t| model::render_target(&key, t))
            .collect(),
        is_pull(&repo),
    )))
}

/// The `GET .../replications/<key>` body: push targets as a JSON array
/// (REQ-AF-REPOS-018); the single pull replication of a remote as an
/// object, which is what the Terraform remote-replication resource decodes
/// (REQ-TF-109; ported from wave-tools `replications.rs`).
pub fn read_body(mut targets: Vec<Value>, pull: bool) -> Value {
    if pull && targets.len() == 1 {
        return targets.pop().unwrap_or(Value::Null);
    }
    Value::Array(targets)
}

async fn put_one(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> ApiResult<StatusCode> {
    exec::learn_bases(super::self_upstream::own_bases(
        &headers,
        &uri,
        &state.config.bind_address,
    ));
    crate::compat::later::replication_budget::check_bytes(&body, &key)?; // H8 (wave rest)
    let repo = repo(&state, &key).await?;
    let body: TargetBody = parse(&body)?;
    let existing = store::list(&state.db, repo.id).await?;
    let t = merged(&repo, &existing, &body)?;
    validate(&t)?;
    store::replace(&state.db, repo.id, &[t]).await?;
    Ok(StatusCode::CREATED)
}

async fn post_one(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> ApiResult<StatusCode> {
    exec::learn_bases(super::self_upstream::own_bases(
        &headers,
        &uri,
        &state.config.bind_address,
    ));
    crate::compat::later::replication_budget::check_bytes(&body, &key)?; // H8 (wave rest)
    let repo = repo(&state, &key).await?;
    let body: TargetBody = parse(&body)?;
    let existing = store::list(&state.db, repo.id).await?;
    let mut t = match (&body.url, existing.len()) {
        (Some(u), _) if !is_pull(&repo) => existing
            .iter()
            .find(|t| same_url(t.url.as_deref(), Some(u)))
            .cloned(),
        _ if existing.len() == 1 => existing.first().cloned(),
        _ => None,
    }
    .ok_or_else(|| {
        ArtifactoryError::bad_request(format!(
            "Could not find replication for repository '{key}' to update"
        ))
    })?;
    t.apply(&body, encrypt);
    validate(&t)?;
    store::update(&state.db, &[t]).await?;
    Ok(StatusCode::OK)
}

async fn delete_one(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
    RawQuery(q): RawQuery,
) -> ApiResult<StatusCode> {
    let repo = repo(&state, &key).await?;
    let url = query_value(q.as_deref(), "url");
    match store::delete(&state.db, repo.id, url.as_deref()).await? {
        0 => Err(ArtifactoryError::not_found(format!(
            "Could not find replication for repository '{key}'"
        ))),
        _ => Ok(StatusCode::OK),
    }
}

/// The first value of `name` in a raw query string, percent-decoded.
pub fn query_value(q: Option<&str>, name: &str) -> Option<String> {
    q?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == name).then(|| {
            urlencoding::decode(&v.replace('+', " "))
                .map(|d| d.into_owned())
                .unwrap_or_else(|_| v.to_string())
        })
    })
}

// ------------------------------------------------------------ multi-push

/// Apply the shared top-level fields of a multi-push body.
fn apply_shared(t: &mut Target, body: &MultipleBody) {
    if let Some(c) = body.cron_exp.as_deref().filter(|c| !c.is_empty()) {
        t.cron_exp = Some(c.to_string());
    }
    if let Some(e) = body.enable_event_replication {
        t.enable_event_replication = e;
    }
}

async fn multi_repo(state: &SharedState, key: &str) -> ApiResult<Repository> {
    let repo = repo(state, key).await?;
    if is_pull(&repo) {
        return Err(ArtifactoryError::bad_request(format!(
            "Multi-push replication is supported for local repositories only: '{key}' is remote"
        )));
    }
    Ok(repo)
}

async fn put_multiple(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> ApiResult<StatusCode> {
    exec::learn_bases(super::self_upstream::own_bases(
        &headers,
        &uri,
        &state.config.bind_address,
    ));
    let repo = multi_repo(&state, &key).await?;
    let body: MultipleBody = parse(&body)?;
    if body.replications.is_empty() {
        return Err(ArtifactoryError::bad_request(
            "replications must list at least one target",
        ));
    }
    let existing = store::list(&state.db, repo.id).await?;
    let mut out: Vec<Target> = Vec::with_capacity(body.replications.len());
    for r in &body.replications {
        let mut t = merged(&repo, &existing, r)?;
        apply_shared(&mut t, &body);
        validate(&t)?;
        if out
            .iter()
            .any(|o| same_url(o.url.as_deref(), t.url.as_deref()))
        {
            return Err(ArtifactoryError::bad_request(format!(
                "Duplicate replication url '{}'",
                t.url.unwrap_or_default()
            )));
        }
        out.push(t);
    }
    store::replace(&state.db, repo.id, &out).await?;
    Ok(StatusCode::CREATED)
}

async fn post_multiple(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> ApiResult<StatusCode> {
    exec::learn_bases(super::self_upstream::own_bases(
        &headers,
        &uri,
        &state.config.bind_address,
    ));
    let repo = multi_repo(&state, &key).await?;
    let body: MultipleBody = parse(&body)?;
    let mut targets = store::list(&state.db, repo.id).await?;
    if targets.is_empty() {
        return Err(ArtifactoryError::bad_request(format!(
            "Could not find replication for repository '{key}' to update"
        )));
    }
    for r in &body.replications {
        let url = target_url(&repo, r)?;
        let t = targets
            .iter_mut()
            .find(|t| same_url(t.url.as_deref(), url.as_deref()))
            .ok_or_else(|| {
                ArtifactoryError::bad_request(format!(
                    "Repository '{key}' has no replication to '{}'",
                    url.unwrap_or_default()
                ))
            })?;
        t.apply(r, encrypt);
    }
    for t in &mut targets {
        apply_shared(t, &body);
        validate(t)?;
    }
    store::update(&state.db, &targets).await?;
    Ok(StatusCode::OK)
}

// ----------------------------------------------------- instance-wide views

async fn enable(state: State<SharedState>, a: CompatAdmin, body: Bytes) -> ApiResult<StatusCode> {
    set_enabled(state, a, body, true).await
}

async fn disable(state: State<SharedState>, a: CompatAdmin, body: Bytes) -> ApiResult<StatusCode> {
    set_enabled(state, a, body, false).await
}

async fn set_enabled(
    State(state): State<SharedState>,
    _: CompatAdmin,
    body: Bytes,
    on: bool,
) -> ApiResult<StatusCode> {
    let body: IncludeBody = parse(&body)?;
    store::set_enabled(&state.db, &body.include, &body.exclude, on).await?;
    Ok(StatusCode::CREATED)
}

async fn list_all(State(state): State<SharedState>, _: CompatAdmin) -> ApiResult<Json<Value>> {
    let all = store::list_all(&state.db).await?;
    Ok(Json(Value::Array(
        all.iter()
            .map(|l| model::render_global(&l.repo_key, &l.target, l.upstream.as_deref()))
            .collect(),
    )))
}

/// The channels of event pull replications, optionally only those whose
/// self upstream is `source`.
async fn channels(
    state: &SharedState,
    headers: &HeaderMap,
    uri: &Uri,
    source: Option<&str>,
) -> ApiResult<Json<Value>> {
    let base = super::repos::handlers::artifactory_base(headers, uri);
    let all = store::list_all(&state.db).await?;
    Ok(Json(Value::Array(
        all.iter()
            .filter(|l| l.target.url.is_none() && l.target.enable_event_replication)
            .filter(|l| match (source, l.self_source.as_deref()) {
                (_, None) => false,
                (None, Some(_)) => true,
                (Some(s), Some(src)) => s == src,
            })
            .map(|l| Value::String(model::channel(&base, &l.repo_key)))
            .collect(),
    )))
}

async fn channels_all(
    State(state): State<SharedState>,
    _: CompatAdmin,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    channels(&state, &headers, &uri, None).await
}

async fn channels_of(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    channels(&state, &headers, &uri, Some(&key)).await
}

async fn status(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    let repo = repo(&state, &key).await?;
    let targets = store::list(&state.db, repo.id).await?;
    Ok(Json(model::render_status(&targets)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    async fn call(path: &str, delegate: bool) -> (StatusCode, String) {
        let app: Router = receiver_routes();
        let mut req = Request::builder().method("POST").uri(path);
        if delegate {
            req = req.header(model::DELEGATE_HEADER, "t");
        }
        let resp = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    #[test]
    fn remote_reads_back_as_an_object_local_as_an_array() {
        let t = serde_json::json!({"cronExp": "0 0 5 * * ?"});
        assert_eq!(read_body(vec![t.clone()], true), t);
        assert_eq!(read_body(vec![t.clone()], false), serde_json::json!([t]));
        assert_eq!(
            read_body(vec![t.clone(), t.clone()], true),
            serde_json::json!([t, t])
        );
    }

    #[tokio::test]
    async fn receiver_routes_name_the_missing_delegate_header() {
        for p in [
            "/artifactory/api/replication/replicate/file/t/x.txt",
            "/artifactory/api/replication/replicate/file/streaming/t/x.txt",
        ] {
            let (s, b) = call(p, false).await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{p}");
            assert!(b.contains("X-Auth-Token-Delegate"), "{b}");
            assert_eq!(call(p, true).await.0, StatusCode::NOT_IMPLEMENTED);
        }
    }

    #[test]
    fn query_value_decodes_the_url() {
        let q = "url=http%3A%2F%2Fh%2Fartifactory%2Fb&x=1";
        assert_eq!(
            query_value(Some(q), "url").as_deref(),
            Some("http://h/artifactory/b")
        );
        assert_eq!(query_value(Some("x=1"), "url"), None);
        assert_eq!(query_value(None, "url"), None);
    }

    #[test]
    fn urls_compare_without_trailing_slash() {
        assert!(same_url(Some("http://h/a/"), Some("http://h/a")));
        assert!(same_url(None, None));
        assert!(!same_url(Some("http://h/a"), None));
    }
}
