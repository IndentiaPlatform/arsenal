//! Scan state and re-indexing (plan task 2.2; REQ-SCAN-012, 013, 015, 016).
//!
//! - `POST /xray/api/v1/artifact/status` `{"repo","path"}`: the artifact's
//!   overall and per-feature status ([`crate::compat::scan::state`]); a
//!   caller needs read access to the repository.
//! - `POST /xray/api/v1/stats/indexStatus` `{"repo_key"}`: integer counters.
//! - `POST /xray/api/v2/index` `{"repo_path"}` and
//!   `POST /xray/api/v1/forceReindex` `{"artifactory_id","artifacts"}`:
//!   queue native re-scans (admin).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::{readable_repos_named, CompatUser};
use crate::compat::error::XrayError;
use crate::compat::scan::cache;
use crate::compat::scan::state::{self, Missing};
use crate::compat::xray::binmgr::BIN_MGR_ID;
use crate::compat::xray::wire::{parse_object, BodyError, XrayAdmin};

/// The most entities one `forceReindex` may name.
pub const REINDEX_MAX: usize = 1000;

pub const STATUS_FIELDS: &str = "repo and path are required";
pub const REPO_KEY_MISSING: &str = "repo_key is required";
pub const REPO_PATH_MISSING: &str = "repo_path is required";
pub const ARTIFACTS_MISSING: &str = "artifacts are required";
pub const TOO_MANY: &str = "too many entities: the limit is 1000";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/artifact/status", post(artifact_status))
        .route("/xray/api/v1/stats/indexStatus", post(index_status))
        .route("/xray/api/v2/index", post(index_v2))
        .route("/xray/api/v1/forceReindex", post(force_reindex))
}

fn bad(msg: &str) -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, msg)
}

fn internal(e: impl std::fmt::Display) -> XrayError {
    tracing::warn!(error = %e, "compat xray scan state failed");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

/// A non-empty string field of `body`.
fn text<'a>(body: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// `<repo>/<path>` split at the first slash; both parts non-empty.
pub fn split_repo_path(s: &str) -> Option<(&str, &str)> {
    let (repo, path) = s.trim_start_matches('/').split_once('/')?;
    let path = path.trim_matches('/');
    (!repo.is_empty() && !path.is_empty()).then_some((repo, path))
}

/// The `(repository, path)` pairs of a `forceReindex` body.
pub fn reindex_targets(body: &Map<String, Value>) -> Result<Vec<(String, String)>, &'static str> {
    let list = body
        .get("artifacts")
        .and_then(Value::as_array)
        .ok_or(ARTIFACTS_MISSING)?;
    if list.len() > REINDEX_MAX {
        return Err(TOO_MANY);
    }
    Ok(list
        .iter()
        .map(|a| {
            let f = |k: &str| {
                a.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            (f("repository"), f("path"))
        })
        .collect())
}

/// The re-index answer: what was queued and what was not, with why.
pub fn reindex_doc(sent: &[(String, String)], failed: &[(String, String, String)]) -> Value {
    let sent: Vec<Value> = sent
        .iter()
        .map(|(r, p)| json!({ "repository": r, "path": p }))
        .collect();
    let failed: Vec<Value> = failed
        .iter()
        .map(|(r, p, e)| json!({ "repository": r, "path": p, "error": e }))
        .collect();
    let mut doc = json!({ "sent_to_reindex": { "artifacts": sent } });
    if !failed.is_empty() {
        doc["failed_send_to_reindex"] = json!({ "artifacts": failed });
    }
    doc
}

async fn artifact_status(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    body: Bytes,
) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Request)?;
        let (Some(repo), Some(path)) = (text(&body, "repo"), text(&body, "path")) else {
            return Err(bad(STATUS_FIELDS));
        };
        let path = path.trim_matches('/');
        let target = state::resolve(&state.db, repo, path)
            .await
            .map_err(internal)?;
        // An unreadable repository reads like an unknown artifact.
        let readable = match &target {
            Ok(t) => !readable_repos_named(&state, Some(&auth), std::slice::from_ref(&t.repo_key))
                .await
                .map_err(internal)?
                .is_empty(),
            Err(_) => true,
        };
        let target = match target {
            Ok(t) if readable => t,
            Ok(_) => return Err(not_found(&Missing::NotFound, repo, path)),
            Err(m) => {
                return match cached_status(&state, &auth, repo, path).await? {
                    Some(doc) => Ok(Json(doc).into_response()),
                    None => Err(not_found(&m, repo, path)),
                }
            }
        };
        let doc = state::status_of(&state.db, &target)
            .await
            .map_err(internal)?;
        // A DONE scan has its findings derived: readers that act on the
        // status next (impact triggers, reports) must not race the worker.
        if doc.pointer("/details/sca/status") == Some(&json!(state::Status::Done.as_str())) {
            crate::compat::scan::findings::ensure(
                &state.db,
                Some(&state.storage_registry),
                target.artifact_id,
            )
            .await
            .map_err(internal)?;
        }
        Ok::<_, XrayError>(Json(doc).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// The status of an indexed remote's cached item the caller can read
/// (REQ-XRAY-DATA-095); `None` when there is none.
async fn cached_status(
    state: &SharedState,
    auth: &crate::api::middleware::auth::AuthExtension,
    repo: &str,
    path: &str,
) -> Result<Option<Value>, XrayError> {
    let Some(c) = cache::find(&state.db, repo, path).await.map_err(internal)? else {
        return Ok(None);
    };
    if readable_repos_named(state, Some(auth), std::slice::from_ref(&c.remote_key))
        .await
        .map_err(internal)?
        .is_empty()
    {
        return Ok(None);
    }
    let doc = cache::status(&state.db, &c).await.map_err(internal)?;
    Ok(Some(doc.unwrap_or_else(|| {
        cache::status_doc(state::Status::NotSupported, chrono::Utc::now())
    })))
}

fn not_found(m: &Missing, repo: &str, path: &str) -> XrayError {
    XrayError::new(StatusCode::NOT_FOUND, state::missing_text(m, repo, path))
}

async fn index_status(State(state): State<SharedState>, _a: XrayAdmin, body: Bytes) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Request)?;
        let key = text(&body, "repo_key").ok_or_else(|| bad(REPO_KEY_MISSING))?;
        let doc = state::index_status(&state.db, key)
            .await
            .map_err(internal)?
            .ok_or_else(|| {
                XrayError::new(
                    StatusCode::NOT_FOUND,
                    format!("repository {key} does not exist"),
                )
            })?;
        Ok::<_, XrayError>(Json(doc).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// Queues each `(repository, path)`; returns the queued ones and the
/// failures with their reason.
async fn reindex(
    state: &SharedState,
    targets: Vec<(String, String)>,
) -> (Vec<(String, String)>, Vec<(String, String, String)>) {
    let mut sent = Vec::new();
    let mut failed = Vec::new();
    for (repo, path) in targets {
        let path = path.trim_matches('/').to_string();
        let outcome = match state::resolve(&state.db, &repo, &path).await {
            Ok(Ok(t)) => state::rescan(state, t.artifact_id)
                .await
                .map_err(|e| e.to_string()),
            Ok(Err(m)) => Err(state::missing_text(&m, &repo, &path)),
            Err(e) => Err(e.to_string()),
        };
        match outcome {
            Ok(()) => sent.push((repo, path)),
            Err(e) => failed.push((repo, path, e)),
        }
    }
    (sent, failed)
}

async fn index_v2(State(state): State<SharedState>, _a: XrayAdmin, body: Bytes) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Request)?;
        let (repo, path) = text(&body, "repo_path")
            .and_then(split_repo_path)
            .ok_or_else(|| bad(REPO_PATH_MISSING))?;
        let (sent, failed) = reindex(&state, vec![(repo.to_string(), path.to_string())]).await;
        Ok::<_, XrayError>(Json(reindex_doc(&sent, &failed)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn force_reindex(State(state): State<SharedState>, _a: XrayAdmin, body: Bytes) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Request)?;
        if let Some(id) = text(&body, "artifactory_id").filter(|id| *id != BIN_MGR_ID) {
            return Err(XrayError::new(
                StatusCode::NOT_FOUND,
                format!("Failed to retrive Artifactory {id}"),
            ));
        }
        let targets = reindex_targets(&body).map_err(bad)?;
        let (sent, failed) = reindex(&state, targets).await;
        Ok::<_, XrayError>(Json(reindex_doc(&sent, &failed)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn repo_paths_split_at_the_first_slash() {
        assert_eq!(
            split_repo_path("r/lodash/-/lodash-4.17.15.tgz"),
            Some(("r", "lodash/-/lodash-4.17.15.tgz"))
        );
        assert_eq!(split_repo_path("/r/a/"), Some(("r", "a")));
        assert_eq!(split_repo_path("r"), None);
        assert_eq!(split_repo_path("r/"), None);
        assert_eq!(split_repo_path("/a"), None);
    }

    #[test]
    fn reindex_bodies_name_their_artifacts() {
        let b = obj(json!({"artifacts": [{"repository": "r", "path": "p"}, {"path": "q"}]}));
        assert_eq!(
            reindex_targets(&b).unwrap(),
            vec![("r".into(), "p".into()), (String::new(), "q".into())]
        );
        assert_eq!(reindex_targets(&obj(json!({}))), Err(ARTIFACTS_MISSING));
        let many: Vec<Value> = (0..=REINDEX_MAX)
            .map(|i| json!({"repository": "r", "path": i.to_string()}))
            .collect();
        assert_eq!(
            reindex_targets(&obj(json!({ "artifacts": many }))),
            Err(TOO_MANY)
        );
    }

    #[test]
    fn reindex_doc_lists_sent_and_failed() {
        let d = reindex_doc(&[("r".into(), "p".into())], &[]);
        assert_eq!(
            d,
            json!({"sent_to_reindex": {"artifacts": [{"repository": "r", "path": "p"}]}})
        );
        let d = reindex_doc(&[], &[("r".into(), "q".into(), "gone".into())]);
        assert_eq!(d["sent_to_reindex"]["artifacts"], json!([]));
        assert_eq!(
            d["failed_send_to_reindex"]["artifacts"][0],
            json!({"repository": "r", "path": "q", "error": "gone"})
        );
    }

    #[test]
    fn text_fields_must_be_non_empty_strings() {
        let b = obj(json!({"a": " x ", "b": "", "c": 1}));
        assert_eq!(text(&b, "a"), Some("x"));
        assert_eq!(text(&b, "b"), None);
        assert_eq!(text(&b, "c"), None);
        assert_eq!(text(&b, "d"), None);
    }
}
