//! Release bundle evidence by selector (task 5.4, REQ-LIFECYCLE-048):
//! `/artifactory/api/v1/evidence/release_bundle/<n>/<v>[/<selector>]`.
//!
//! - `GET .../<n>/<v>/<selector>` answers `{predicate_type, predicate}` of
//!   the version's evidence `<selector>.json.evd`; `release-bundle` is the
//!   creation evidence. An unknown version or selector is `404`.
//! - `POST .../<n>/<v>` validates `predicate_type`/`predicate` (`400`) and
//!   then refuses users and admins alike (`403`), as does `DELETE
//!   .../<selector>`: these writes are reserved to platform-internal callers
//!   (the `evidence:admin` scope), which this instance does not issue.

use axum::{
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};

use super::store;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::bundles::{model::decode_segment, query, read::ReadQuery};

/// Prefix of the bundle evidence routes.
pub const PREFIX: &str = "/artifactory/api/v1/evidence/release_bundle";

/// Why writes are refused to every user credential.
pub const WRITE_REFUSED: &str =
    "Release bundle evidence can only be written by platform-internal callers (evidence:admin)";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{PREFIX}/{{name}}/{{version}}"), post(create))
        .route(
            &format!("{PREFIX}/{{name}}/{{version}}/{{selector}}"),
            get(read).delete(remove),
        )
}

/// The body of an evidence read.
pub fn evidence_body(predicate_type: &str, predicate: &Value) -> Value {
    json!({ "predicate_type": predicate_type, "predicate": predicate })
}

/// Validate a `POST` body: a non-empty `predicate_type` string and an
/// object `predicate`.
pub fn validate_create(body: &[u8]) -> Result<(), String> {
    let v: Value =
        serde_json::from_slice(body).map_err(|_| "Failed to parse the sent JSON".to_string())?;
    let ok_type = v
        .get("predicate_type")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !ok_type {
        return Err("predicate_type is required".into());
    }
    if !v.get("predicate").is_some_and(Value::is_object) {
        return Err("predicate is required and must be a JSON object".into());
    }
    Ok(())
}

async fn read(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version, selector)): Path<(String, String, String)>,
    uri: Uri,
) -> Response {
    let repo_key = ReadQuery::parse(uri.query()).repo_key();
    // The bundle repository's read rule (review 2026-12-06, finding 10).
    match crate::compat::lifecycle::authz::readable_keys(
        &state,
        &user,
        std::slice::from_ref(&repo_key),
    )
    .await
    {
        Ok(ok) if ok.contains(&repo_key) => {}
        Ok(_) => {
            return ArtifactoryError::not_found(format!(
                "Release bundle {name}/{version} not found in {repo_key}"
            ))
            .into_response()
        }
        Err(e) => return e.into_response(),
    }
    let version = decode_segment(&version);
    let selector = decode_segment(&selector);
    let selector = selector.trim_end_matches(".json.evd");
    let found = match query::version(&state.db, &repo_key, &name, &version).await {
        Ok(Some(row)) => store::by_selector(&state.db, row.id, selector).await,
        Ok(None) => Ok(None),
        Err(e) => Err(e),
    };
    match found {
        Ok(Some((t, p))) => Json(evidence_body(&t, &p)).into_response(),
        Ok(None) => ArtifactoryError::not_found(format!(
            "Evidence {selector} of release bundle {name}/{version} not found in {repo_key}"
        ))
        .into_response(),
        Err(e) => ArtifactoryError::from(e).into_response(),
    }
}

async fn create(CompatUser(_user): CompatUser, body: axum::body::Bytes) -> Response {
    match validate_create(&body) {
        Err(m) => ArtifactoryError::bad_request(m).into_response(),
        Ok(()) => refused(),
    }
}

async fn remove(CompatUser(_user): CompatUser) -> Response {
    refused()
}

fn refused() -> Response {
    ArtifactoryError::new(StatusCode::FORBIDDEN, WRITE_REFUSED).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_the_two_fields() {
        let p = json!({"a": 1});
        assert_eq!(
            evidence_body("https://x/v1", &p),
            json!({"predicate_type": "https://x/v1", "predicate": {"a": 1}})
        );
    }

    #[test]
    fn create_needs_a_type_and_an_object_predicate() {
        assert!(validate_create(b"not json").is_err());
        assert!(validate_create(b"{}").is_err());
        assert!(validate_create(br#"{"predicate_type":" ","predicate":{}}"#).is_err());
        assert!(validate_create(br#"{"predicate_type":"t","predicate":[1]}"#).is_err());
        assert!(validate_create(br#"{"predicate_type":"t"}"#).is_err());
        assert!(validate_create(br#"{"predicate_type":"t","predicate":{"a":1}}"#).is_ok());
    }

    #[tokio::test]
    async fn writes_are_refused_with_403() {
        assert_eq!(refused().status(), StatusCode::FORBIDDEN);
    }
}
