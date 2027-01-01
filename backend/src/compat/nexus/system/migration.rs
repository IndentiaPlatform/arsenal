//! The migration configuration API (N5.8, REQ-NEXUS-SYSTEM-023):
//! `GET /v1/configuration`, `POST|DELETE /v1/configuration/cipher` and
//! `POST /v1/configuration/transfer-complete`.
//!
//! Every call carries `X-Nexus-Migration-Protocol-Version: 2` (the check is
//! shared with the asset listing in
//! [`crate::compat::nexus::content::migration_assets`], which also serves
//! REQ-NEXUS-SYSTEM-024). The configuration export needs a cipher password set
//! at startup (`nexus.migrator.cipher.password`); this server has no such
//! property, so the export always answers the 400 that names it, and a
//! password posted to `/configuration/cipher` does not unlock it. The posted
//! password is therefore acknowledged but not kept. A transfer-complete
//! notification is acknowledged and nothing else happens.

use axum::{
    body::Bytes,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::nexus::content::migration_assets::{protocol_check, with_protocol};
use crate::compat::nexus::error::NexusError;

const V1: &str = "/service/rest/v1";

const EXPORT_NEEDS_PASSWORD: &str = "Migration cipher export password must be configured \
     before exporting configuration. Set the password using the nexus.migrator.cipher.password \
     property at startup.";
const CIPHER_SET: &str = "Cipher password set successfully";
const CIPHER_CLEARED: &str = "Cipher password cleared successfully";
const TRANSFER_RECEIVED: &str = "Transfer complete notification received";
const NOTIFICATION_REQUIRED: &str = "Notification data is required";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{V1}/configuration"), get(export))
        .route(
            &format!("{V1}/configuration/cipher"),
            post(set_cipher).delete(clear_cipher),
        )
        .route(
            &format!("{V1}/configuration/transfer-complete"),
            post(transfer_complete),
        )
}

/// The migration endpoints' `{"error": text}` 400, with the echoed header.
fn error_400(text: &str) -> Response {
    with_protocol(NexusError::error_obj(StatusCode::BAD_REQUEST, text).into_response())
}

/// `200 {"message": text}` with the echoed header.
fn message(text: &str) -> Response {
    with_protocol(Json(json!({ "message": text })).into_response())
}

/// `GET /v1/configuration`: no startup cipher password exists, so the export
/// is always refused.
async fn export(headers: HeaderMap) -> Response {
    if let Err(resp) = protocol_check(&headers) {
        return resp;
    }
    error_400(EXPORT_NEEDS_PASSWORD)
}

/// `POST /v1/configuration/cipher` (`text/plain` password).
async fn set_cipher(headers: HeaderMap) -> Response {
    if let Err(resp) = protocol_check(&headers) {
        return resp;
    }
    message(CIPHER_SET)
}

/// `DELETE /v1/configuration/cipher` (idempotent).
async fn clear_cipher(headers: HeaderMap) -> Response {
    if let Err(resp) = protocol_check(&headers) {
        return resp;
    }
    message(CIPHER_CLEARED)
}

/// Nexus's `TransferCompleteXO`; only its presence matters.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct TransferComplete {
    successful: Option<bool>,
    repository_name: Option<String>,
    message: Option<String>,
    timestamp: Option<i64>,
    #[serde(flatten)]
    counts: serde_json::Map<String, Value>,
}

/// How a transfer-complete body reads: present, absent (`""`, blanks or
/// `null`) or not a notification at all.
#[derive(Debug, PartialEq, Eq)]
enum Notification {
    Present,
    Missing,
    Malformed,
}

fn read_notification(body: &[u8]) -> Notification {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Notification::Missing;
    }
    match serde_json::from_slice::<Option<TransferComplete>>(body) {
        Ok(Some(_)) => Notification::Present,
        Ok(None) => Notification::Missing,
        Err(_) => Notification::Malformed,
    }
}

/// `POST /v1/configuration/transfer-complete`.
async fn transfer_complete(headers: HeaderMap, body: Bytes) -> Response {
    if let Err(resp) = protocol_check(&headers) {
        return resp;
    }
    match read_notification(&body) {
        Notification::Present => message(TRANSFER_RECEIVED),
        Notification::Missing => error_400(NOTIFICATION_REQUIRED),
        Notification::Malformed => NexusError::siesta(StatusCode::BAD_REQUEST).into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::nexus::content::migration_assets::PROTOCOL_HEADER;
    use axum::body::to_bytes;
    use axum::http::HeaderValue;

    fn hdr(v: Option<&'static str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(v) = v {
            h.insert(PROTOCOL_HEADER, HeaderValue::from_static(v));
        }
        h
    }

    async fn body_json(resp: Response) -> Value {
        // bounded test read of a small JSON body
        #[allow(clippy::disallowed_methods)]
        let b = to_bytes(resp.into_body(), 4096).await.unwrap();
        serde_json::from_slice(&b).unwrap()
    }

    #[tokio::test]
    async fn every_call_needs_protocol_two() {
        for h in [hdr(None), hdr(Some("1"))] {
            assert_eq!(export(h.clone()).await.status(), StatusCode::BAD_REQUEST);
            assert_eq!(
                set_cipher(h.clone()).await.status(),
                StatusCode::BAD_REQUEST
            );
            assert_eq!(
                clear_cipher(h.clone()).await.status(),
                StatusCode::BAD_REQUEST
            );
            let r = transfer_complete(h, Bytes::from_static(b"{}")).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        }
        let r = set_cipher(hdr(None)).await;
        assert_eq!(
            body_json(r).await,
            json!({"error": "Missing required header: X-Nexus-Migration-Protocol-Version"})
        );
    }

    #[tokio::test]
    async fn export_needs_a_startup_password() {
        let r = export(hdr(Some("2"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(r.headers()[PROTOCOL_HEADER], "2");
        assert_eq!(body_json(r).await, json!({"error": EXPORT_NEEDS_PASSWORD}));
    }

    #[tokio::test]
    async fn cipher_set_and_clear() {
        let r = set_cipher(hdr(Some("2"))).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(body_json(r).await, json!({"message": CIPHER_SET}));
        let r = clear_cipher(hdr(Some("2"))).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(body_json(r).await, json!({"message": CIPHER_CLEARED}));
    }

    #[test]
    fn notification_bodies() {
        assert_eq!(read_notification(b""), Notification::Missing);
        assert_eq!(read_notification(b"  \n"), Notification::Missing);
        assert_eq!(read_notification(b"null"), Notification::Missing);
        assert_eq!(read_notification(b"{"), Notification::Malformed);
        assert_eq!(
            read_notification(br#"{"successful":true,"repositoryName":"x","assetCount":2}"#),
            Notification::Present
        );
    }

    #[tokio::test]
    async fn transfer_complete_answers() {
        let ok = transfer_complete(
            hdr(Some("2")),
            Bytes::from_static(br#"{"successful":true,"timestamp":1795300000000}"#),
        )
        .await;
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(body_json(ok).await, json!({"message": TRANSFER_RECEIVED}));
        let empty = transfer_complete(hdr(Some("2")), Bytes::new()).await;
        assert_eq!(
            body_json(empty).await,
            json!({"error": NOTIFICATION_REQUIRED})
        );
        let bad = transfer_complete(hdr(Some("2")), Bytes::from_static(b"[")).await;
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    }
}
