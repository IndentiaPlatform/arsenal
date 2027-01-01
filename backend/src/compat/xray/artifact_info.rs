//! Read-only artifact status calls (plan task 2.4; REQ-XRAY-DATA-013, 107,
//! 112).
//!
//! - `POST /xray/api/v1/scan/status/artifact`
//!   `{"repository_pkg_type","path":"<repo>/<path>","sha256"}`: `{"status":
//!   "scanned"|...}`; a missing field gives `400 Some fields are missing or
//!   not valid`.
//! - `POST /xray/api/v1/artifactDetails` `{"repo","path"}`: the status text,
//!   the download decision and `artifact_processed`.
//! - `POST /xray/api/v1/artifactBlockedStatus` `{"repo","path",...}`: the
//!   download decision, in the documented (`download_blocked`) and the
//!   Artifactory-side (`blocked`/`blockedReason`) spellings. Nothing blocks
//!   until the policy run of phase 4 records blocking violations.
//! - `POST /xray/api/v1/unblockArtifact` (admin): `200 Artifact unblocked
//!   successfully` for any non-empty `repo`/`path`, known or not.
//! - `POST /xray/api/v1/cancelRepositoryIndex/<repo>`: `415` without a JSON
//!   type, `500 Failed to fetch repository state from Artifactory` for a
//!   repository the caller cannot see, else `200`. Native scans finish in
//!   seconds and are not interrupted.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::{readable_repos_named, CompatUser};
use crate::compat::error::XrayError;
use crate::compat::scan::state::{self, Missing, Status};
use crate::compat::xray::scan_status::split_repo_path;
use crate::compat::xray::wire::{parse_object, require_json_type, BodyError, XrayAdmin};

pub const FIELDS_INVALID: &str = "Some fields are missing or not valid";
pub const PARAMS_INVALID: &str = "One or more parameter values are not valid";
pub const UNBLOCKED: &str = "Artifact unblocked successfully";
pub const REPO_STATE: &str = "Failed to fetch repository state from Artifactory";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/scan/status/artifact", post(scan_status))
        .route("/xray/api/v1/artifactDetails", post(artifact_details))
        .route("/xray/api/v1/artifactBlockedStatus", post(blocked_status))
        .route("/xray/api/v1/unblockArtifact", post(unblock))
        .route(
            "/xray/api/v1/cancelRepositoryIndex/{repo}",
            post(cancel_repository_index),
        )
}

fn internal(e: impl std::fmt::Display) -> XrayError {
    tracing::warn!(error = %e, "compat xray artifact info failed");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

/// A non-empty string field of `body`.
fn text<'a>(body: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The `repo` and `path` of a body, both non-empty.
pub fn repo_and_path(body: &Map<String, Value>) -> Option<(&str, &str)> {
    let repo = text(body, "repo")?;
    let path = text(body, "path")?.trim_matches('/');
    (!path.is_empty()).then_some((repo, path))
}

/// The status word of an artifact: `scanned` once its SCA scan is done.
pub fn status_text(found: &Result<Status, Missing>) -> &'static str {
    match found {
        Ok(Status::Done) => "scanned",
        Ok(Status::Failed) => "failed",
        Ok(Status::NotSupported) => "not supported",
        Ok(Status::Pending | Status::Scanning | Status::NotScanned) => "in progress",
        Err(Missing::NotIndexed) => "not indexed",
        Err(Missing::NotFound) => "not found",
    }
}

/// The download decision in both spellings the clients read.
pub fn blocked_doc(reason: Option<&str>) -> Value {
    let blocked = reason.is_some();
    let reason = reason.unwrap_or_default();
    json!({
        "download_blocked": blocked,
        "download_blocked_reason": reason,
        "blocked": blocked,
        "blockedReason": reason,
    })
}

/// The `artifactDetails` document.
pub fn details_doc(found: &Result<Status, Missing>, reason: Option<&str>) -> Value {
    let mut decision = blocked_doc(reason);
    if let Value::Object(m) = &mut decision {
        m.remove("blocked");
        m.remove("blockedReason");
    }
    json!({
        "status": status_text(found),
        "artifact_download_status": decision,
        "artifact_processed": matches!(found, Ok(s) if s.is_final()),
    })
}

/// The SCA status of `repo`/`path`, or why it has none.
async fn sca_of(
    state: &SharedState,
    repo: &str,
    path: &str,
) -> Result<Result<Status, Missing>, XrayError> {
    let target = match state::resolve(&state.db, repo, path)
        .await
        .map_err(internal)?
    {
        Ok(t) => t,
        Err(m) => return Ok(Err(m)),
    };
    let runs = state::latest_runs(&state.db, &[target.artifact_id])
        .await
        .map_err(internal)?
        .remove(&target.artifact_id)
        .unwrap_or_default();
    Ok(Ok(state::sca(&runs)))
}

async fn scan_status(State(state): State<SharedState>, _u: CompatUser, body: Bytes) -> Response {
    let run = async {
        let invalid = || XrayError::new(StatusCode::BAD_REQUEST, FIELDS_INVALID);
        let body = parse_object(&body, BodyError::Custom400(FIELDS_INVALID))?;
        let full = text(&body, "path").ok_or_else(invalid)?;
        text(&body, "repository_pkg_type").ok_or_else(invalid)?;
        text(&body, "sha256").ok_or_else(invalid)?;
        let (repo, path) = split_repo_path(full).ok_or_else(invalid)?;
        let found = sca_of(&state, repo, path).await?;
        Ok::<_, XrayError>(Json(json!({ "status": status_text(&found) })).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn artifact_details(
    State(state): State<SharedState>,
    _u: CompatUser,
    body: Bytes,
) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Custom400(PARAMS_INVALID))?;
        let (repo, path) = repo_and_path(&body)
            .ok_or_else(|| XrayError::new(StatusCode::BAD_REQUEST, PARAMS_INVALID))?;
        let found = sca_of(&state, repo, path).await?;
        Ok::<_, XrayError>(Json(details_doc(&found, None)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn blocked_status(_u: CompatUser, body: Bytes) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Custom400(PARAMS_INVALID))?;
        repo_and_path(&body)
            .ok_or_else(|| XrayError::new(StatusCode::BAD_REQUEST, PARAMS_INVALID))?;
        Ok::<_, XrayError>(Json(blocked_doc(None)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn unblock(_a: XrayAdmin, headers: HeaderMap, body: Bytes) -> Response {
    let run = async {
        require_json_type(&headers)?;
        let body = parse_object(&body, BodyError::Custom400(PARAMS_INVALID))?;
        repo_and_path(&body)
            .ok_or_else(|| XrayError::new(StatusCode::BAD_REQUEST, PARAMS_INVALID))?;
        Ok::<_, XrayError>(Json(json!({ "info": UNBLOCKED })).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn cancel_repository_index(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    Path(repo): Path<String>,
    headers: HeaderMap,
) -> Response {
    let run = async {
        require_json_type(&headers)?;
        let mut keys = vec![repo.clone()];
        keys.extend(state::stored_key(&repo).map(str::to_string));
        let seen = readable_repos_named(&state, Some(&auth), &keys)
            .await
            .map_err(internal)?;
        if seen.is_empty() {
            return Err(XrayError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                REPO_STATE,
            ));
        }
        Ok::<_, XrayError>(
            Json(json!({ "info": format!("Index of repository {repo} was canceled") }))
                .into_response(),
        )
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::{test_native, test_state};
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use tower::ServiceExt;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn repo_and_path_must_both_be_non_empty() {
        assert_eq!(
            repo_and_path(&obj(json!({"repo": "r", "path": "/a/b.tgz"}))),
            Some(("r", "a/b.tgz"))
        );
        for b in [
            json!({}),
            json!({"repo": "x"}),
            json!({"path": "y"}),
            json!({"repo": "", "path": "y"}),
            json!({"repo": "x", "path": ""}),
            json!({"repo": "x", "path": "/"}),
            json!({"repo": 1, "path": "y"}),
        ] {
            assert_eq!(repo_and_path(&obj(b.clone())), None, "{b}");
        }
    }

    #[test]
    fn status_words_follow_the_sca_status() {
        assert_eq!(status_text(&Ok(Status::Done)), "scanned");
        assert_eq!(status_text(&Ok(Status::Failed)), "failed");
        assert_eq!(status_text(&Ok(Status::NotSupported)), "not supported");
        assert_eq!(status_text(&Ok(Status::Pending)), "in progress");
        assert_eq!(status_text(&Ok(Status::Scanning)), "in progress");
        assert_eq!(status_text(&Err(Missing::NotIndexed)), "not indexed");
        assert_eq!(status_text(&Err(Missing::NotFound)), "not found");
    }

    #[test]
    fn decisions_carry_both_spellings() {
        assert_eq!(
            blocked_doc(None),
            json!({"download_blocked": false, "download_blocked_reason": "",
                   "blocked": false, "blockedReason": ""})
        );
        let d = blocked_doc(Some("policy p"));
        assert_eq!(d["download_blocked"], true);
        assert_eq!(d["blockedReason"], "policy p");
    }

    #[test]
    fn details_report_processing_and_the_decision() {
        let d = details_doc(&Ok(Status::Done), None);
        assert_eq!(
            d,
            json!({"status": "scanned", "artifact_processed": true,
                   "artifact_download_status": {"download_blocked": false, "download_blocked_reason": ""}})
        );
        assert_eq!(
            details_doc(&Ok(Status::Pending), None)["artifact_processed"],
            false
        );
        assert_eq!(
            details_doc(&Err(Missing::NotFound), None)["artifact_processed"],
            false
        );
    }

    async fn send(method: Method, path: &str, ct: Option<&str>, body: &str) -> (StatusCode, Value) {
        let app = crate::compat::router(&test_state(), test_native()).with_state(test_state());
        let mut req = Request::builder().method(method).uri(path);
        if let Some(ct) = ct {
            req = req.header(header::CONTENT_TYPE, ct);
        }
        let resp = app
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn the_routes_need_credentials() {
        for p in [
            "/xray/api/v1/scan/status/artifact",
            "/xray/api/v1/artifactDetails",
            "/xray/api/v1/artifactBlockedStatus",
            "/xray/api/v1/unblockArtifact",
            "/xray/api/v1/cancelRepositoryIndex/r",
        ] {
            let (status, body) = send(Method::POST, p, Some("application/json"), "{}").await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{p}");
            assert_eq!(body["error"], crate::compat::auth::AUTH_REQUIRED, "{p}");
        }
    }
}
