//! Two small Artifactory-side helpers of the release lifecycle:
//!
//! - `POST /artifactory/ui/permissiontargets/releaseBundles {"repoKeys":[..]}`
//!   (task 6.4, REQ-LIFECYCLE-049): the permission-target editor's list of
//!   every live bundle name stored in the given bundle repositories,
//!   `{"bundles":[names]}`;
//! - `POST /artifactory/api/release/target/retention/propagate` (task 6.5,
//!   REQ-LIFECYCLE-069): consumes `text/plain` only (anything else is `415`
//!   "Unsupported Media Type", checked before authorization) and is reserved
//!   to the distributing service, so a user's call, admin or not, is `403`.

use arsenal_store::StorePool;
use axum::{
    extract::State,
    http::{header::CONTENT_TYPE, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;

/// The permission-target editor helper.
pub const PERMISSION_TARGET_PATH: &str = "/artifactory/ui/permissiontargets/releaseBundles";
/// The retention propagation receiver.
pub const PROPAGATE_PATH: &str = "/artifactory/api/release/target/retention/propagate";

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(PERMISSION_TARGET_PATH, post(permission_target_bundles))
        .route(PROPAGATE_PATH, post(propagate))
}

/// The `repoKeys[]` of the editor's body; a missing or malformed list is
/// `400`, non-string entries are skipped.
pub fn repo_keys(body: &[u8]) -> Result<Vec<String>, ArtifactoryError> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| ArtifactoryError::bad_request("Unable to parse the request body"))?;
    let keys = v
        .get("repoKeys")
        .and_then(Value::as_array)
        .ok_or_else(|| ArtifactoryError::bad_request("repoKeys is required"))?;
    let mut out: Vec<String> = keys
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// Every live bundle name in `repo_keys`, sorted and distinct.
async fn bundle_names(
    db: &StorePool,
    repo_keys: &[String],
) -> Result<Vec<String>, arsenal_store::Error> {
    if repo_keys.is_empty() {
        return Ok(Vec::new());
    }
    arsenal_store::query_scalar(
        "SELECT DISTINCT name FROM compat_lc_bundles \
         WHERE repository_key = ANY($1) AND deleted_at IS NULL ORDER BY name",
    )
    .bind(repo_keys)
    .fetch_all(db)
    .await
}

async fn permission_target_bundles(
    State(s): State<SharedState>,
    CompatUser(user): CompatUser,
    body: axum::body::Bytes,
) -> Response {
    let keys = match repo_keys(&body) {
        Ok(k) => k,
        Err(e) => return e.into_response(),
    };
    // Only bundle repositories the caller may read (finding 5 of the wave
    // review).
    let keys: Vec<String> =
        match crate::compat::lifecycle::authz::readable_keys(&s, &user, &keys).await {
            Ok(r) => r.into_iter().collect(),
            Err(e) => return e.into_response(),
        };
    match bundle_names(&s.db, &keys).await {
        Ok(names) => Json(json!({ "bundles": names })).into_response(),
        Err(e) => {
            ArtifactoryError::from(crate::error::AppError::Database(e.to_string())).into_response()
        }
    }
}

/// Whether the request's `Content-Type` is `text/plain` (parameters such as
/// a charset allowed).
pub fn is_text_plain(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/plain"))
}

/// The answer of `propagate` before any authorization: `415` unless the body
/// is `text/plain`, then `403` for every user (the route serves the
/// distributing service only, which this instance has none of).
pub fn propagate_answer(headers: &HeaderMap) -> ArtifactoryError {
    if !is_text_plain(headers) {
        return ArtifactoryError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Unsupported Media Type");
    }
    ArtifactoryError::forbidden(
        "Retention propagation is accepted only from the distributing service",
    )
}

async fn propagate(headers: HeaderMap) -> Response {
    propagate_answer(&headers).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn ct(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(CONTENT_TYPE, HeaderValue::from_str(v).unwrap());
        h
    }

    #[test]
    fn repo_keys_reads_sorted_distinct_strings() {
        assert_eq!(
            repo_keys(br#"{"repoKeys":["b","a","b",1]}"#).unwrap(),
            ["a", "b"]
        );
        assert!(repo_keys(br#"{"repoKeys":[]}"#).unwrap().is_empty());
    }

    #[test]
    fn repo_keys_refuses_a_missing_list_or_bad_json() {
        for body in [&b"{}"[..], b"{\"repoKeys\":\"x\"}", b"nope"] {
            assert_eq!(repo_keys(body).unwrap_err().status, StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn text_plain_detection() {
        assert!(is_text_plain(&ct("text/plain")));
        assert!(is_text_plain(&ct("Text/Plain; charset=utf-8")));
        assert!(!is_text_plain(&ct("application/json")));
        assert!(!is_text_plain(&HeaderMap::new()));
    }

    #[test]
    fn propagate_is_415_before_403() {
        let e = propagate_answer(&ct("application/json"));
        assert_eq!(e.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(e.body()["errors"][0]["message"], "Unsupported Media Type");
        assert_eq!(
            propagate_answer(&HeaderMap::new()).status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            propagate_answer(&ct("text/plain")).status,
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn routes_build() {
        let _: Router<SharedState> = routes();
    }
}
