//! Repository evaluation enrolment (N2.4, REQ-NEXUS-REPOS-147):
//! `PATCH /service/rest/v1/evaluation/repositories`.
//!
//! Enrolling needs Sonatype IQ, which the fork does not have (nor does a CE
//! oracle), so only the request validation is real: every answer is the
//! 5-key result object, nothing is stored. No ids → 400 `"*"`; an id that is
//! not a UUID → 400 `Invalid repository ID format: <id>`; a UUID → 200 with
//! `success:false` and `Failed to enable monitoring`, as the oracle answers.

use axum::{
    body::Bytes,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{any, patch},
    Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::error::NexusResult;
use crate::compat::nexus::json as nexus_json;

pub const EVALUATION_REPOSITORIES: &str = "/service/rest/v1/evaluation/repositories";

const NO_IDS: &str = "At least one of addRepositoryIds or removeRepositoryIds must be provided";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(EVALUATION_REPOSITORIES, patch(enrol))
        .route(
            &format!("{}/{{name}}/evaluation-settings", super::REPOSITORIES),
            any(not_supported),
        )
}

/// Per-repository evaluation settings (REQ-NEXUS-REPOS-148) are a licensed
/// feature: every method answers 405 `Feature not supported.` like the CE
/// oracle (the test skips on exactly this answer).
pub fn feature_not_supported() -> (StatusCode, Value) {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        json!({"message": "Feature not supported."}),
    )
}

async fn not_supported(_user: NexusUser) -> Response {
    let (status, doc) = feature_not_supported();
    (status, Json(doc)).into_response()
}

/// The ids of one list (non-string entries are skipped, a non-array is no list).
fn ids(body: &Map<String, Value>, key: &str) -> Vec<String> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The status and result object for a request body (pure).
pub fn evaluate(body: &[u8]) -> NexusResult<(StatusCode, Value)> {
    let body: Map<String, Value> = if body.iter().all(u8::is_ascii_whitespace) {
        Map::new()
    } else {
        nexus_json::parse(body)?
    };
    let add = ids(&body, "addRepositoryIds");
    let remove = ids(&body, "removeRepositoryIds");
    let mut failed = Map::new();
    let mut invalid = false;
    if add.is_empty() && remove.is_empty() {
        failed.insert("*".into(), NO_IDS.into());
        invalid = true;
    }
    for (list, text) in [
        (&add, "Failed to enable monitoring"),
        (&remove, "Failed to disable monitoring"),
    ] {
        for id in list {
            if Uuid::parse_str(id).is_err() {
                failed.insert(
                    id.clone(),
                    format!("Invalid repository ID format: {id}").into(),
                );
                invalid = true;
            } else {
                failed.entry(id.clone()).or_insert_with(|| text.into());
            }
        }
    }
    let status = if invalid {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        json!({
            "success": false,
            "settingsUpdated": false,
            "repositoriesAdded": 0,
            "repositoriesRemoved": 0,
            "failed": failed,
        }),
    ))
}

/// `PATCH /v1/evaluation/repositories` (authenticated; anonymous is 401 via `NexusUser`).
async fn enrol(_user: NexusUser, body: Bytes) -> Response {
    match evaluate(&body) {
        Ok((status, doc)) => (status, Json(doc)).into_response(),
        Err(e) => e.into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn eval(body: &str) -> (StatusCode, Value) {
        evaluate(body.as_bytes()).unwrap()
    }

    fn result(failed: Value) -> Value {
        json!({"success": false, "settingsUpdated": false, "repositoriesAdded": 0,
               "repositoriesRemoved": 0, "failed": failed})
    }

    #[test]
    fn no_ids_is_star() {
        for b in [
            "",
            "{}",
            r#"{"addRepositoryIds":[]}"#,
            r#"{"addRepositoryIds":[],"removeRepositoryIds":[]}"#,
        ] {
            assert_eq!(
                eval(b),
                (StatusCode::BAD_REQUEST, result(json!({"*": NO_IDS})))
            );
        }
    }

    #[test]
    fn non_uuid_is_invalid_format() {
        assert_eq!(
            eval(r#"{"addRepositoryIds":["raw-a"]}"#),
            (
                StatusCode::BAD_REQUEST,
                result(json!({"raw-a": "Invalid repository ID format: raw-a"}))
            )
        );
        assert_eq!(
            eval(r#"{"removeRepositoryIds":["x"]}"#).1["failed"],
            json!({"x": "Invalid repository ID format: x"})
        );
    }

    #[test]
    fn uuid_is_200_without_monitoring() {
        let id = "0b7c8a5e-3f6d-4a1b-9c2d-1e2f3a4b5c6d";
        assert_eq!(
            eval(&format!(r#"{{"addRepositoryIds":["{id}"]}}"#)),
            (
                StatusCode::OK,
                result(json!({id: "Failed to enable monitoring"}))
            )
        );
        let (st, doc) = eval(&format!(
            r#"{{"addRepositoryIds":["{id}"],"removeRepositoryIds":["bad"]}}"#
        ));
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(doc["failed"]["bad"], "Invalid repository ID format: bad");
        assert_eq!(doc["failed"][id], "Failed to enable monitoring");
    }

    #[test]
    fn evaluation_settings_are_not_supported() {
        let (st, doc) = feature_not_supported();
        assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(doc, json!({"message": "Feature not supported."}));
    }

    #[test]
    fn malformed_json_is_an_error() {
        assert!(evaluate(b"{nope").is_err());
    }
}
