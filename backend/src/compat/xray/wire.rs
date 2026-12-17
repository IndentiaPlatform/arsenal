//! Shared wire helpers of the Xray surface (plan task 0.2).
//!
//! - [`parse_json`] / [`BodyError`]: the original's body-binding failures.
//!   Most routes answer `415 {"error":"Failed to parse json."}`; some name
//!   their own text (`400 Failed to parse request`), and the routes that
//!   check the media type first answer `415 Content-Type is wrong or
//!   missing` ([`require_json_type`]).
//! - [`Page`]: the `page_num`/`num_of_rows` query pair; missing or not a
//!   positive number gives `400 Failed to parse request pagination params`
//!   (REQ-XRAY-DATA-045).
//! - [`info`] / [`error`]: the `{"info":..}` and `{"error":..}` envelopes.
//! - [`XrayAdmin`]: an instance-wide admin; anyone else authenticated gets
//!   `403 {"error":"Permission denied"}` (REQ-SCAN-005).
//! - [`ReportsUser`]: the Manage Reports guard; a non-admin gets `403` with
//!   an empty body (REQ-XRAY-DATA-089).

use std::collections::HashMap;

use axum::async_trait;
use axum::extract::FromRequestParts;
use axum::http::{header, request::Parts, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::compat::auth::{is_unscoped_admin, CompatUser};
use crate::compat::error::XrayError;
use crate::compat::later::edge::empty;

pub const PARSE_JSON: &str = "Failed to parse json.";
pub const PARSE_REQUEST: &str = "Failed to parse request";
pub const CONTENT_TYPE: &str = "Content-Type is wrong or missing";
pub const PAGINATION: &str = "Failed to parse request pagination params";

/// How a route reports a body that does not bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyError {
    /// `415 Failed to parse json.` (the common case).
    Json,
    /// `400 Failed to parse request`.
    Request,
    /// `415 Failed to parse request` (policy `actions.webhooks` objects,
    /// XRAY-POLICIES-075).
    Request415,
    /// A route-specific `415` text (License Studio style).
    Custom415(&'static str),
    /// A route-specific `400` text.
    Custom400(&'static str),
}

impl BodyError {
    pub fn to_error(self) -> XrayError {
        match self {
            Self::Json => XrayError::unparsable_json(),
            Self::Request => XrayError::new(StatusCode::BAD_REQUEST, PARSE_REQUEST),
            Self::Request415 => XrayError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, PARSE_REQUEST),
            Self::Custom415(m) => XrayError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, m),
            Self::Custom400(m) => XrayError::new(StatusCode::BAD_REQUEST, m),
        }
    }
}

/// Binds `body` to `T`; anything that does not bind (not JSON, wrong
/// shape) is reported as `on_error` says.
pub fn parse_json<T: DeserializeOwned>(body: &[u8], on_error: BodyError) -> Result<T, XrayError> {
    serde_json::from_slice(body).map_err(|_| on_error.to_error())
}

/// Like [`parse_json`] but only accepts a JSON object.
pub fn parse_object(
    body: &[u8],
    on_error: BodyError,
) -> Result<serde_json::Map<String, Value>, XrayError> {
    match parse_json::<Value>(body, on_error)? {
        Value::Object(m) => Ok(m),
        _ => Err(on_error.to_error()),
    }
}

/// Whether the request declares a JSON body (`application/json`, any
/// parameters, any case).
pub fn is_json_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().eq_ignore_ascii_case("application/json"))
        .unwrap_or(false)
}

/// `415 Content-Type is wrong or missing` unless the body is declared JSON
/// (REQ-XRAY-DATA-100 and the other routes that check the type first).
pub fn require_json_type(headers: &HeaderMap) -> Result<(), XrayError> {
    if is_json_type(headers) {
        Ok(())
    } else {
        Err(XrayError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            CONTENT_TYPE,
        ))
    }
}

/// One page of a listing: `page_num` is 1-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub page_num: u32,
    pub num_of_rows: u32,
}

impl Page {
    /// Both parameters are required and must be positive integers.
    pub fn required(query: &HashMap<String, String>) -> Result<Self, XrayError> {
        let num = |k: &str| {
            query
                .get(k)
                .and_then(|v| v.trim().parse::<u32>().ok())
                .filter(|n| *n > 0)
        };
        match (num("page_num"), num("num_of_rows")) {
            (Some(page_num), Some(num_of_rows)) => Ok(Self {
                page_num,
                num_of_rows,
            }),
            _ => Err(XrayError::new(StatusCode::BAD_REQUEST, PAGINATION)),
        }
    }

    /// Rows to skip before this page.
    pub fn offset(&self) -> usize {
        (self.page_num as usize - 1) * self.num_of_rows as usize
    }

    /// This page of `rows`.
    pub fn slice<'a, T>(&self, rows: &'a [T]) -> &'a [T] {
        let start = self.offset().min(rows.len());
        let end = (start + self.num_of_rows as usize).min(rows.len());
        &rows[start..end]
    }
}

/// `{"info":"<message>"}` with `status`.
pub fn info(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "info": message.into() }))).into_response()
}

/// `{"error":"<message>"}` with `status`.
pub fn error(status: StatusCode, message: impl Into<String>) -> Response {
    XrayError::new(status, message).into_response()
}

/// An authenticated instance-wide admin. Anonymous gets `401 Bad
/// Credentials` (from [`CompatUser`]); a non-admin `403 Permission denied`.
#[derive(Debug, Clone)]
pub struct XrayAdmin(pub AuthExtension);

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for XrayAdmin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let CompatUser(ext) = CompatUser::from_request_parts(parts, state).await?;
        if is_unscoped_admin(&ext) {
            Ok(Self(ext))
        } else {
            Err(XrayError::permission_denied().into_response())
        }
    }
}

/// A caller with the Manage Reports permission (admins). Anyone else
/// authenticated gets `403` with an empty body (REQ-XRAY-DATA-089).
#[derive(Debug, Clone)]
pub struct ReportsUser(pub AuthExtension);

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for ReportsUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let CompatUser(ext) = CompatUser::from_request_parts(parts, state).await?;
        if is_unscoped_admin(&ext) {
            Ok(Self(ext))
        } else {
            Err(empty(StatusCode::FORBIDDEN))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::auth::CompatPrincipal;
    use crate::models::access_scope::AccessScope;
    use axum::http::{HeaderValue, Request};
    use serde::Deserialize;

    async fn split(resp: Response) -> (StatusCode, String) {
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    #[derive(Debug, Deserialize)]
    struct Named {
        name: String,
    }

    #[test]
    fn body_binding_failures_use_the_route_kind() {
        let ok: Named = parse_json(br#"{"name":"p1"}"#, BodyError::Json).unwrap();
        assert_eq!(ok.name, "p1");
        let cases = [
            (BodyError::Json, 415, PARSE_JSON),
            (BodyError::Request, 400, PARSE_REQUEST),
            (BodyError::Request415, 415, PARSE_REQUEST),
            (BodyError::Custom415("x415"), 415, "x415"),
            (BodyError::Custom400("x400"), 400, "x400"),
        ];
        for (kind, status, msg) in cases {
            for body in [&b"not json"[..], br#"{"name":1}"#] {
                let err = parse_json::<Named>(body, kind).unwrap_err();
                assert_eq!((err.status.as_u16(), err.message.as_str()), (status, msg));
            }
        }
    }

    #[test]
    fn object_parser_refuses_arrays_and_scalars() {
        assert!(parse_object(br#"{"a":1}"#, BodyError::Json).is_ok());
        for body in [&b"[]"[..], b"1", b"\"s\"", b""] {
            let err = parse_object(body, BodyError::Request).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn json_content_type_check() {
        let mut h = HeaderMap::new();
        assert_eq!(
            require_json_type(&h).unwrap_err(),
            XrayError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, CONTENT_TYPE)
        );
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        assert!(require_json_type(&h).is_err());
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("Application/JSON; charset=utf-8"),
        );
        assert!(require_json_type(&h).is_ok());
    }

    fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn pagination_is_required_and_positive() {
        let page = Page::required(&q(&[("page_num", "2"), ("num_of_rows", "3")])).unwrap();
        assert_eq!(page.offset(), 3);
        let rows: Vec<u32> = (0..7).collect();
        assert_eq!(page.slice(&rows), &[3, 4, 5]);
        let last = Page::required(&q(&[("page_num", "3"), ("num_of_rows", "3")])).unwrap();
        assert_eq!(last.slice(&rows), &[6]);
        let past = Page::required(&q(&[("page_num", "9"), ("num_of_rows", "3")])).unwrap();
        assert!(past.slice(&rows).is_empty());
        for bad in [
            q(&[]),
            q(&[("page_num", "1")]),
            q(&[("num_of_rows", "1")]),
            q(&[("page_num", "0"), ("num_of_rows", "1")]),
            q(&[("page_num", "x"), ("num_of_rows", "1")]),
            q(&[("page_num", "1"), ("num_of_rows", "-1")]),
        ] {
            let err = Page::required(&bad).unwrap_err();
            assert_eq!(
                (err.status, err.message.as_str()),
                (StatusCode::BAD_REQUEST, PAGINATION),
                "{bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn envelopes() {
        let (s, b) = split(info(StatusCode::OK, "done")).await;
        assert_eq!((s, b.as_str()), (StatusCode::OK, r#"{"info":"done"}"#));
        let (s, b) = split(error(StatusCode::NOT_FOUND, "nope")).await;
        assert_eq!(
            (s, b.as_str()),
            (StatusCode::NOT_FOUND, r#"{"error":"nope"}"#)
        );
    }

    fn parts(principal: Option<CompatPrincipal>) -> Parts {
        let mut req = Request::builder().uri("/xray/api/v1/x").body(()).unwrap();
        if let Some(p) = principal {
            req.extensions_mut().insert(p);
        }
        req.into_parts().0
    }

    fn user(is_admin: bool) -> CompatPrincipal {
        CompatPrincipal::User(AuthExtension {
            username: "u1".into(),
            is_admin,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn admin_guard() {
        assert!(
            XrayAdmin::from_request_parts(&mut parts(Some(user(true))), &())
                .await
                .is_ok()
        );
        let (s, b) = split(
            XrayAdmin::from_request_parts(&mut parts(Some(user(false))), &())
                .await
                .unwrap_err(),
        )
        .await;
        assert_eq!(
            (s, b.as_str()),
            (StatusCode::FORBIDDEN, r#"{"error":"Permission denied"}"#)
        );
        let (s, _) = split(
            XrayAdmin::from_request_parts(&mut parts(None), &())
                .await
                .unwrap_err(),
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn reports_guard_refuses_with_an_empty_body() {
        assert!(
            ReportsUser::from_request_parts(&mut parts(Some(user(true))), &())
                .await
                .is_ok()
        );
        let (s, b) = split(
            ReportsUser::from_request_parts(&mut parts(Some(user(false))), &())
                .await
                .unwrap_err(),
        )
        .await;
        assert_eq!((s, b.as_str()), (StatusCode::FORBIDDEN, ""));
        let (s, _) = split(
            ReportsUser::from_request_parts(&mut parts(None), &())
                .await
                .unwrap_err(),
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
}
