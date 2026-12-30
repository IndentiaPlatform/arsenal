//! Member-to-member and federation-internal routes of one JPD (plan 11.6;
//! REQ-FEDERATION-015, 016, 029, 030).
//!
//! This deployment never syncs with a peer, so none of these routes has an
//! effect:
//!
//! - `POST api/mirror/{event,events,statuses,sync,update}/message`: the
//!   messages a peer member sends. An empty message is `400` "Message is
//!   empty"; any other message is refused too, since no peer is paired with
//!   this instance. The error body is gzip-encoded (`Content-Encoding: gzip`)
//!   whatever the caller offered, as on the original.
//! - Routes reserved for the federation service's internal-scope tokens
//!   (`fullsync/running`, `fullsync/cleanup/checkIfFullSyncActiveOnFile`,
//!   `retention/proxy/v1/federation/request-tunnel`,
//!   `federation/binary/provider/v2/check`): no user credential carries that
//!   scope, so every authenticated caller, admins included, gets `403`.
//! - Member control without its input: `member/enable` and
//!   `disableRemoteMember` (routed in [`super::admin`]) without `remoteUrl`
//!   are `400` "The URL cannot be empty"; `dryfullsync/repo/<name>` refuses a JSON document (it takes an
//!   archive upload); `queue/remaining` without `eventId` is `400`.
//! - `fullsync/systemRepo` (admin): the original creates its federation
//!   system repository; here there is none to create, and the answer is the
//!   original's idempotent success text.
//!
//! Anonymous callers get `401` "Authentication is required" from the
//! extractors (REQ-FEDERATION-030).

use std::io::Write;

use axum::{
    body::Bytes,
    extract::Path,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use flate2::{write::GzEncoder, Compression};
use serde_json::Value;

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;

const AF: &str = "/artifactory/api";

/// The mirror message kinds a peer member sends.
pub const MIRROR_KINDS: [&str; 5] = ["event", "events", "statuses", "sync", "update"];

pub const EMPTY_MESSAGE: &str = "Message is empty";
pub const NO_PEER: &str = "No federation member is paired with this instance";
pub const URL_EMPTY: &str = "The URL cannot be empty";
pub const DRY_FULL_SYNC_UPLOAD: &str =
    "Dry full sync expects an archive upload, not a JSON document";
pub const EVENT_ID_NULL: &str = "Cannot resolve the queue position: eventId is null";
pub const SYSTEM_REPO: &str = "Successfully created system repo";

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    let mut r = Router::new();
    for kind in MIRROR_KINDS {
        r = r.route(&format!("{AF}/mirror/{kind}/message"), post(mirror_message));
    }
    r.route(&format!("{AF}/fullsync/running"), get(internal_only))
        .route(
            &format!("{AF}/fullsync/cleanup/checkIfFullSyncActiveOnFile"),
            post(internal_only),
        )
        .route(
            &format!("{AF}/retention/proxy/v1/federation/request-tunnel"),
            post(internal_only),
        )
        .route(
            &format!("{AF}/federation/binary/provider/v2/check"),
            get(internal_only),
        )
        .route(
            &format!("{AF}/federation/dryfullsync/repo/{{name}}"),
            post(dry_full_sync),
        )
        .route(&format!("{AF}/federation/queue/remaining"), post(remaining))
        .route(
            &format!("{AF}/federation/fullsync/systemRepo"),
            post(system_repo),
        )
}

/// Whether a mirror message carries nothing: no body, `null`, `{}` or `[]`.
pub fn is_empty_message(body: &[u8]) -> bool {
    if body.iter().all(u8::is_ascii_whitespace) {
        return true;
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Null) => true,
        Ok(Value::Object(m)) => m.is_empty(),
        Ok(Value::Array(a)) => a.is_empty(),
        _ => false,
    }
}

/// The refusal of a mirror message: `Message is empty` or no paired peer.
pub fn mirror_refusal(body: &[u8]) -> ArtifactoryError {
    if is_empty_message(body) {
        ArtifactoryError::bad_request(EMPTY_MESSAGE)
    } else {
        ArtifactoryError::bad_request(NO_PEER)
    }
}

/// `err` as a JSON response whose body is gzip-encoded
/// (`Content-Encoding: gzip`), as the original sends mirror refusals.
pub fn gzipped(err: &ArtifactoryError) -> Response {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    let encoded = serde_json::to_vec(&err.body())
        .map_err(std::io::Error::from)
        .and_then(|json| enc.write_all(&json))
        .and_then(|()| enc.finish());
    match encoded {
        Ok(bytes) => (
            err.status,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                ),
                (header::CONTENT_ENCODING, HeaderValue::from_static("gzip")),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => err.clone().into_response(),
    }
}

async fn mirror_message(_u: CompatUser, body: Bytes) -> Response {
    gzipped(&mirror_refusal(&body))
}

/// A route only the federation service's internal-scope tokens may call.
async fn internal_only(_u: CompatUser) -> ArtifactoryError {
    ArtifactoryError::forbidden("Forbidden")
}

/// The non-empty string `field` of a JSON body.
pub fn string_field<'a>(body: &'a Value, field: &str) -> Option<&'a str> {
    body.get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn json_body(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

/// Refusal of a member-control request, `None` when it names its member.
pub fn member_control_refusal(body: &[u8]) -> Option<ArtifactoryError> {
    string_field(&json_body(body), "remoteUrl")
        .is_none()
        .then(|| ArtifactoryError::bad_request(URL_EMPTY))
}

/// Whether a request body is a multipart archive upload.
pub fn is_multipart(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.trim_start().starts_with("multipart/"))
}

async fn dry_full_sync(_a: CompatAdmin, Path(_name): Path<String>, headers: HeaderMap) -> Response {
    if !is_multipart(&headers) {
        return ArtifactoryError::bad_request(DRY_FULL_SYNC_UPLOAD).into_response();
    }
    // The upload itself is REQ-FEDERATION-040 (binary inventory, not tested).
    ArtifactoryError::new(
        StatusCode::NOT_IMPLEMENTED,
        "Dry full sync is not implemented",
    )
    .into_response()
}

/// The number of events still queued up to `eventId`, or the refusal of a
/// body without one. Nothing is ever queued for a peer here.
pub fn remaining_events(body: &[u8]) -> Result<u64, ArtifactoryError> {
    let body = json_body(body);
    match body.get("eventId") {
        Some(v) if !v.is_null() => Ok(0),
        _ => Err(ArtifactoryError::bad_request(EVENT_ID_NULL)),
    }
}

async fn remaining(_a: CompatAdmin, body: Bytes) -> Response {
    match remaining_events(&body) {
        Ok(n) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain")],
            n.to_string(),
        )
            .into_response(),
        Err(e) => e.into_response(),
    }
}

async fn system_repo(_a: CompatAdmin) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain")],
        SYSTEM_REPO,
    )
        .into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use flate2::read::GzDecoder;
    use std::io::Read;

    #[test]
    fn empty_messages() {
        for b in ["", "  ", "{}", "[]", "null"] {
            assert!(is_empty_message(b.as_bytes()), "{b:?}");
        }
        for b in [r#"{"a":1}"#, "[1]", "not json"] {
            assert!(!is_empty_message(b.as_bytes()), "{b:?}");
        }
        assert_eq!(mirror_refusal(b"{}").status, StatusCode::BAD_REQUEST);
        assert_eq!(mirror_refusal(b"{}").messages, vec![EMPTY_MESSAGE]);
        assert_eq!(mirror_refusal(br#"{"x":1}"#).messages, vec![NO_PEER]);
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)] // test: a small bounded error body
    async fn refusal_is_gzipped() {
        let resp = gzipped(&mirror_refusal(b"{}"));
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(resp.headers()[header::CONTENT_ENCODING], "gzip");
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        let mut s = String::new();
        GzDecoder::new(&bytes[..]).read_to_string(&mut s).unwrap();
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["errors"][0]["status"], 400);
        assert_eq!(v["errors"][0]["message"], EMPTY_MESSAGE);
    }

    #[test]
    fn member_control_needs_remote_url() {
        for b in ["", "{}", r#"{"url":"http://x"}"#, r#"{"remoteUrl":" "}"#] {
            let e = member_control_refusal(b.as_bytes()).expect(b);
            assert_eq!(e.messages, vec![URL_EMPTY]);
        }
        assert!(member_control_refusal(br#"{"remoteUrl":"http://x"}"#).is_none());
    }

    #[test]
    fn remaining_needs_event_id() {
        assert!(remaining_events(b"").is_err());
        assert!(remaining_events(b"{}").is_err());
        assert!(remaining_events(br#"{"eventId":null}"#).is_err());
        assert_eq!(remaining_events(br#"{"eventId":"e1"}"#).unwrap(), 0);
    }

    #[test]
    fn multipart_detection() {
        let mut h = HeaderMap::new();
        assert!(!is_multipart(&h));
        h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        assert!(!is_multipart(&h));
        h.insert(
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=x".parse().unwrap(),
        );
        assert!(is_multipart(&h));
    }
}
