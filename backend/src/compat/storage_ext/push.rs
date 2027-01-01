//! `PUT /artifactory/api/storage/statistics/<repo>/<path>` (plan 3.4,
//! REQ-AF-STORAGE-023): the smart-remote download-statistics push.
//!
//! A JSON array of statistics entries is accepted with `200` and an empty
//! body, also for a path that holds no item. Anything else (an object, a
//! scalar, unparsable bytes) is a `400` naming the JSON parse failure. The
//! push never changes the item's local `?stats` counters; a valid array is
//! handed to the formats wave's smart-remote receiver
//! ([`crate::compat::formats::smart::receive_statistics`]), which applies
//! the entries to the `remote*` counters (REQ-AF-STORAGE-043,
//! REQ-AF-FORMATS-JVM-023) that [`super::stats::load`] reports.

use axum::{
    body::Bytes,
    extract::{OriginalUri, State},
    response::{IntoResponse, Response},
    routing::put,
    Router,
};
use serde_json::Value;

use crate::api::SharedState;

use super::super::auth::CompatUser;
use super::super::error::ArtifactoryError;

/// The push route. Registered ahead of the storage wildcard so a push never
/// reaches the storage multiplexer as a property update.
pub fn routes() -> Router<SharedState> {
    Router::new().route("/artifactory/api/storage/statistics/{*rest}", put(push))
}

async fn push(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    OriginalUri(uri): OriginalUri,
    body: Bytes,
) -> Response {
    if let Err(e) = parse_entries(&body) {
        return e.into_response();
    }
    let rest = uri
        .path()
        .strip_prefix("/artifactory/api/storage/statistics/")
        .unwrap_or_default();
    let rest = urlencoding::decode(rest)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    crate::compat::formats::smart::receive_statistics(&state, &user, &rest, &body).await
}

/// The pushed entries: the body must be a JSON array.
pub fn parse_entries(body: &[u8]) -> Result<Vec<Value>, ArtifactoryError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|e| ArtifactoryError::bad_request(format!("Unable to parse JSON body: {e}")))?;
    match value {
        Value::Array(entries) => Ok(entries),
        other => Err(ArtifactoryError::bad_request(format!(
            "Unable to parse JSON body: expected an array of statistics entries, got {}",
            kind(&other)
        ))),
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn arrays_are_accepted() {
        assert!(parse_entries(b"[]").unwrap().is_empty());
        let e = parse_entries(br#"[{"downloadCount":3,"path":"s/f.txt"}]"#).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0]["downloadCount"], 3);
    }

    #[test]
    fn objects_scalars_and_garbage_are_a_json_400() {
        for body in [
            &br#"{"downloadCount":5}"#[..],
            b"5",
            b"null",
            b"not json",
            b"",
        ] {
            let err = parse_entries(body).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST);
            let msg = err.body()["errors"][0]["message"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(msg.contains("JSON"), "{msg}");
        }
        let err = parse_entries(b"{}").unwrap_err();
        assert!(err.messages[0].ends_with("an object"));
    }

    /// The push route sits next to the storage wildcard without a router
    /// conflict (matchit panics at registration otherwise).
    #[test]
    fn push_route_coexists_with_the_storage_wildcard() {
        let _ = super::super::super::storage::routes();
    }
}
