//! `GET|POST|DELETE /v1/system/license` (REQ-NEXUS-SYSTEM-021).
//!
//! Community Edition has no licence: GET is always 402, an uploaded
//! `application/octet-stream` body never verifies (400), any other content
//! type is Siesta's generic 415, and DELETE is an idempotent 204. Nothing is
//! stored.

use axum::{
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};

pub const LICENSE: &str = "/service/rest/v1/system/license";

const MISSING: &str = "Missing or invalid license";
const UNVERIFIED: &str = "Unable to verify license";

pub fn routes() -> Router<SharedState> {
    Router::new().route(
        LICENSE,
        get(get_license).post(post_license).delete(delete_license),
    )
}

/// Whether the request body is declared as `application/octet-stream`
/// (parameters such as `; charset=` are ignored).
fn is_octet_stream(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().eq_ignore_ascii_case("application/octet-stream"))
        .unwrap_or(false)
}

fn upload_error(headers: &HeaderMap) -> NexusError {
    if is_octet_stream(headers) {
        NexusError::star(StatusCode::BAD_REQUEST, UNVERIFIED)
    } else {
        NexusError::siesta(StatusCode::UNSUPPORTED_MEDIA_TYPE)
    }
}

async fn get_license() -> NexusResult<Response> {
    Err(NexusError::star(StatusCode::PAYMENT_REQUIRED, MISSING))
}

async fn post_license(headers: HeaderMap) -> NexusResult<Response> {
    Err(upload_error(&headers))
}

async fn delete_license() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn with_type(ct: Option<&'static str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(ct) = ct {
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
        }
        h
    }

    #[test]
    fn octet_stream_is_unverifiable() {
        for ct in ["application/octet-stream", "Application/Octet-Stream; x=1"] {
            let e = upload_error(&with_type(Some(ct)));
            assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn other_types_are_unsupported() {
        for ct in [Some("application/json"), Some("text/plain"), None] {
            let e = upload_error(&with_type(ct));
            assert_eq!(e.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
    }

    #[tokio::test]
    async fn get_is_payment_required_and_delete_no_content() {
        let e = get_license().await.unwrap_err();
        assert_eq!(e.status(), StatusCode::PAYMENT_REQUIRED);
        assert_eq!(delete_license().await.status(), StatusCode::NO_CONTENT);
    }
}
