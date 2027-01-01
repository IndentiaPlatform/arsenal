//! `/v1/script` (REQ-NEXUS-SYSTEM-009): the script API, present but
//! disabled as in production (`nexus.scripts.allowCreation=false`).
//!
//! There is no script engine and no stored script: the list is always
//! empty, create and run answer `410` (including
//! its "disable" typo) and every by-name read, update or delete is the
//! generic Siesta `404`.

use axum::{
    body::Bytes,
    extract::Path,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json;

pub const SCRIPTS: &str = "/service/rest/v1/script";
pub const SCRIPT: &str = "/service/rest/v1/script/{name}";
pub const RUN: &str = "/service/rest/v1/script/{name}/run";

const CREATE_DISABLED: &str = "Creating and updating scripts is disable";
const RUN_DISABLED: &str = "Script execution is disabled";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(SCRIPTS, get(list).post(create))
        .route(SCRIPT, get(not_found).put(not_found).delete(not_found))
        .route(RUN, post(run))
}

/// `410 {"name":<name>,"result":<text>}`.
fn gone(name: Value, result: &str) -> Response {
    (
        StatusCode::GONE,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        json::to_pretty_string(&json!({ "name": name, "result": result })),
    )
        .into_response()
}

/// The `name` of a create body; `null` when the body has none.
fn body_name(body: &[u8]) -> Value {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("name").cloned())
        .unwrap_or(Value::Null)
}

async fn list() -> Response {
    json::pretty(&Vec::<Value>::new())
}

async fn create(body: Bytes) -> Response {
    gone(body_name(&body), CREATE_DISABLED)
}

async fn not_found() -> NexusResult<Response> {
    Err(NexusError::siesta(StatusCode::NOT_FOUND))
}

async fn run(Path(name): Path<String>) -> Response {
    gone(Value::String(name), RUN_DISABLED)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn body_json(resp: Response) -> (StatusCode, Value) {
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        let bytes = to_bytes(resp.into_body(), 4096).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn list_is_empty() {
        assert_eq!(body_json(list().await).await, (StatusCode::OK, json!([])));
    }

    #[tokio::test]
    async fn create_is_gone_with_the_body_name() {
        let body = Bytes::from_static(br#"{"name":"s1","content":"return 1","type":"groovy"}"#);
        assert_eq!(
            body_json(create(body).await).await,
            (
                StatusCode::GONE,
                json!({"name": "s1", "result": "Creating and updating scripts is disable"})
            )
        );
        let (status, v) = body_json(create(Bytes::from_static(b"not json")).await).await;
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(v["name"], Value::Null);
    }

    #[tokio::test]
    async fn run_is_gone_and_by_name_is_not_found() {
        assert_eq!(
            body_json(run(Path("s1".into())).await).await,
            (
                StatusCode::GONE,
                json!({"name": "s1", "result": "Script execution is disabled"})
            )
        );
        let err = not_found().await.unwrap_err();
        assert_eq!(err.status(), StatusCode::NOT_FOUND);
    }
}
