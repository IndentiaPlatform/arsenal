//! Event-driven workers on repository content (REQ-WORKERS-024, 033): the
//! one-line hook `H31` in `compat/content` calls [`before_content`] for a
//! download or deploy once the caller's access is granted.
//!
//! - `BEFORE_UPLOAD` / `BEFORE_DOWNLOAD` run inline; a worker answering
//!   `UPLOAD_STOP` / `DOWNLOAD_STOP` stops the operation with `403` and its
//!   message. A failing before-worker (crash, limit, backoff, no runtime
//!   slot) does not stop it: content workers fail open, on purpose, so a
//!   broken or overloaded worker cannot take downloads and deploys down
//!   ([`stop_of`]).
//! - `AFTER_DOWNLOAD` runs detached: it cannot change the download, its run
//!   is recorded like any other.

use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::exec::{self, Trigger};
use super::{model, store};
use crate::api::SharedState;
use crate::compat::auth::CompatPrincipal;
use crate::compat::error::ArtifactoryError;
use crate::compat::later::settings;

/// The stop status a before-worker answers for `action`.
pub fn stop_status(action: &str) -> &'static str {
    match action {
        "BEFORE_UPLOAD" => "UPLOAD_STOP",
        _ => "DOWNLOAD_STOP",
    }
}

/// The stop message when `answer` (a before-worker's result) stops `action`.
pub fn stop_message(action: &str, answer: &Value) -> Option<String> {
    (answer["status"] == stop_status(action)).then(|| {
        answer["message"]
            .as_str()
            .unwrap_or("Stopped by a worker")
            .to_string()
    })
}

/// The `403` message when before-worker run `out` stops `action`: only a
/// successful run answering the stop status stops it (fail open).
pub fn stop_of(action: &str, out: &super::runtime::Outcome) -> Option<String> {
    if out.success {
        stop_message(action, &out.data)
    } else {
        None
    }
}

/// The event payload of a content operation.
pub fn payload(repo: &str, path: &str, user: &str) -> Value {
    let name = path.rsplit('/').next().unwrap_or(path);
    json!({
        "metadata": {
            "repoPath": {"key": repo, "path": path, "id": format!("{repo}:{path}"), "isRoot": path.is_empty(), "isFolder": false},
            "name": name,
        },
        "repoPath": {"key": repo, "path": path, "id": format!("{repo}:{path}")},
        "userContext": {"id": user, "isToken": false, "realm": "internal"},
    })
}

async fn matching(
    state: &SharedState,
    action: &str,
    repo: &str,
    repo_type: &str,
    path: &str,
) -> Vec<store::Worker> {
    store::enabled_of(&state.db, action)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|w| model::filter_matches(&w.stored, repo, repo_type, path))
        .collect()
}

/// Run the content workers of a request; `Some` stops it. The request is
/// read before the returned future (which does not borrow it) runs.
pub fn before_content<'a>(
    state: &'a SharedState,
    request: &Request,
    repo_type: Option<&'a str>,
    repo: &'a str,
    path: &'a str,
) -> impl std::future::Future<Output = Option<Response>> + Send + 'a {
    let kind = match *request.method() {
        Method::GET => Some(("BEFORE_DOWNLOAD", Some("AFTER_DOWNLOAD"))),
        Method::PUT => Some(("BEFORE_UPLOAD", None)),
        _ => None,
    };
    let user = request
        .extensions()
        .get::<CompatPrincipal>()
        .map(|p| p.username().to_string())
        .unwrap_or_else(|| "anonymous".to_string());
    async move {
        let (before, after) = kind?;
        run_content_workers(state, before, after, repo_type?, repo, path, user).await
    }
}

async fn run_content_workers(
    state: &SharedState,
    before: &str,
    after: Option<&str>,
    repo_type: &str,
    repo: &str,
    path: &str,
    user: String,
) -> Option<Response> {
    if !settings::workers_enabled(&state.db).await {
        return None;
    }
    let data = payload(repo, path, &user);
    for w in matching(state, before, repo, repo_type, path).await {
        if exec::in_backoff(&w.key, std::time::Instant::now()) {
            continue;
        }
        let (out, _) = exec::execute(state, &w, data.clone(), &Trigger::user(&user, None)).await;
        if let Some(msg) = stop_of(before, &out) {
            return Some(ArtifactoryError::new(StatusCode::FORBIDDEN, msg).into_response());
        }
    }
    if let Some(after) = after {
        let workers = matching(state, after, repo, repo_type, path).await;
        if !workers.is_empty() {
            let state = state.clone();
            tokio::spawn(async move {
                for w in workers {
                    let _ =
                        exec::execute(&state, &w, data.clone(), &Trigger::user(&user, None)).await;
                }
            });
        }
    }
    None
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_answers_are_recognised_per_action() {
        let dl = json!({"status": "DOWNLOAD_STOP", "message": "no"});
        assert_eq!(stop_message("BEFORE_DOWNLOAD", &dl).as_deref(), Some("no"));
        assert_eq!(stop_message("BEFORE_UPLOAD", &dl), None);
        let up = json!({"status": "UPLOAD_STOP"});
        assert_eq!(
            stop_message("BEFORE_UPLOAD", &up).as_deref(),
            Some("Stopped by a worker")
        );
        assert_eq!(
            stop_message("BEFORE_DOWNLOAD", &json!({"status": "DOWNLOAD_PROCEED"})),
            None
        );
    }

    /// A before-worker that failed (crash, limit, busy runtime) lets the
    /// operation through even if its data looks like a stop answer.
    #[test]
    fn failing_before_workers_fail_open() {
        use super::super::runtime::{Outcome, RUNTIME_BUSY, TIME_LIMIT};
        let stop = json!({"status": "DOWNLOAD_STOP", "message": "no"});
        let ok = Outcome {
            success: true,
            data: stop.clone(),
            state: None,
            logs: vec![],
            error_code: None,
            duration_ms: 1,
        };
        assert_eq!(stop_of("BEFORE_DOWNLOAD", &ok).as_deref(), Some("no"));
        for code in [Some(TIME_LIMIT), Some(RUNTIME_BUSY), None] {
            let failed = Outcome {
                success: false,
                error_code: code,
                ..ok.clone()
            };
            assert_eq!(stop_of("BEFORE_DOWNLOAD", &failed), None);
        }
    }

    #[test]
    fn payload_names_the_repo_path() {
        let p = payload("r", "a/b.txt", "u");
        assert_eq!(p["metadata"]["repoPath"]["id"], "r:a/b.txt");
        assert_eq!(p["metadata"]["name"], "b.txt");
        assert_eq!(p["userContext"]["id"], "u");
    }
}
