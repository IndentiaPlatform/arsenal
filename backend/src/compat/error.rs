//! Error envelopes of the three compat URL spaces.
//!
//! - [`ArtifactoryError`]: `/artifactory/api/...` answers
//!   `{"errors":[{"status":N,"message":".."}]}` (DEEP-REST-001/002).
//! - [`AccessError`]: `/access/api/...` answers
//!   `{"errors":[{"code":"NOT_FOUND","message":"..","detail":null}]}` as
//!   `application/json; charset=UTF-8` (DEEP-REST-003/004).
//! - [`XrayError`]: `/xray/api/...` answers `{"error":".."}`; per-item
//!   failures inside a `200` use [`xray_item_error`] (REQ-SCAN-004/022).
//!
//! Each converts from the fork's [`AppError`], so compat handlers can use `?`
//! on existing services and still answer in the envelope a client expects.

use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use crate::error::AppError;

/// Fixed public message of an Access `500`: the cause stays in the log.
pub const ACCESS_INTERNAL_MESSAGE: &str = "An internal error occurred";

/// Content type of every Access error body.
pub const ACCESS_CONTENT_TYPE: &str = "application/json; charset=UTF-8";

/// Status and public message of an [`AppError`], logged once on the way.
///
/// Shares the fork's own classification (`status_and_code`, `user_message`,
/// `log_level`) so a database, storage or pool failure gets the same status
/// and the same redacted wording it gets on the native API.
fn classify(err: &AppError) -> (StatusCode, String) {
    let (status, code) = err.status_and_code();
    match err.log_level() {
        tracing::Level::ERROR => tracing::error!(error = %err, code, "Compat request error"),
        tracing::Level::WARN => tracing::warn!(error = %err, code, "Compat request error"),
        _ => tracing::info!(error = %err, code, "Compat request error"),
    }
    (status, err.user_message())
}

/// A failed `/artifactory/api` request (DEEP-REST-001).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactoryError {
    pub status: StatusCode,
    /// One envelope entry per failure, in encounter order.
    pub messages: Vec<String>,
}

impl ArtifactoryError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            messages: vec![message.into()],
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    /// Add another failure; the envelope keeps them in order.
    pub fn and(mut self, message: impl Into<String>) -> Self {
        self.messages.push(message.into());
        self
    }

    pub fn body(&self) -> Value {
        let status = self.status.as_u16();
        let errors: Vec<Value> = self
            .messages
            .iter()
            .map(|m| json!({ "status": status, "message": m }))
            .collect();
        json!({ "errors": errors })
    }
}

/// DEEP-REST-002: invalid names, configuration and operations are `400`,
/// where the fork says `422`. Everything else keeps the fork's status, so a
/// `401` is never rewritten to `403`.
fn artifactory_status(status: StatusCode) -> StatusCode {
    match status {
        StatusCode::UNPROCESSABLE_ENTITY => StatusCode::BAD_REQUEST,
        other => other,
    }
}

impl From<AppError> for ArtifactoryError {
    fn from(err: AppError) -> Self {
        let (status, message) = classify(&err);
        Self::new(artifactory_status(status), message)
    }
}

impl IntoResponse for ArtifactoryError {
    fn into_response(self) -> Response {
        let mut resp = (self.status, Json(self.body())).into_response();
        if self.status == StatusCode::SERVICE_UNAVAILABLE {
            resp.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        }
        resp
    }
}

/// One entry of an Access error envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessErrorEntry {
    pub message: String,
    pub detail: Option<String>,
}

/// A failed `/access/api` request (DEEP-REST-003/004).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessError {
    pub status: StatusCode,
    pub entries: Vec<AccessErrorEntry>,
}

impl AccessError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            entries: vec![AccessErrorEntry {
                message: message.into(),
                detail: None,
            }],
        }
    }

    /// A `500` with the fixed public message; the cause is only logged
    /// (review m6).
    pub fn internal(cause: impl std::fmt::Display) -> Self {
        tracing::error!(error = %cause, "Compat Access request failed");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, ACCESS_INTERNAL_MESSAGE)
    }

    /// Attach a cause to the last entry. Dropped again on a `500`.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        if let Some(last) = self.entries.last_mut() {
            last.detail = Some(detail.into());
        }
        self
    }

    pub fn and(mut self, message: impl Into<String>) -> Self {
        self.entries.push(AccessErrorEntry {
            message: message.into(),
            detail: None,
        });
        self
    }

    pub fn body(&self) -> Value {
        let code = access_code(self.status);
        let internal = self.status == StatusCode::INTERNAL_SERVER_ERROR;
        let errors: Vec<Value> = self
            .entries
            .iter()
            .map(|e| {
                if internal {
                    json!({ "code": code, "message": ACCESS_INTERNAL_MESSAGE, "detail": null })
                } else {
                    json!({ "code": code, "message": e.message, "detail": e.detail })
                }
            })
            .collect();
        json!({ "errors": errors })
    }
}

/// Upper-case, status-derived code: `404` → `NOT_FOUND`,
/// `405` → `METHOD_NOT_ALLOWED`, `429` → `TOO_MANY_REQUESTS`.
pub fn access_code(status: StatusCode) -> String {
    status
        .canonical_reason()
        .map(|r| {
            r.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_uppercase()
                    } else {
                        '_'
                    }
                })
                .collect()
        })
        .unwrap_or_else(|| format!("HTTP_{}", status.as_u16()))
}

/// DEEP-REST-004: malformed input and constraint violations are `400`,
/// where the fork says `422`.
fn access_status(status: StatusCode) -> StatusCode {
    artifactory_status(status)
}

impl From<AppError> for AccessError {
    fn from(err: AppError) -> Self {
        let (status, message) = classify(&err);
        Self::new(access_status(status), message)
    }
}

/// The same failure in the Access envelope, for `/access` endpoints that
/// share logic with an `/artifactory` one.
impl From<ArtifactoryError> for AccessError {
    fn from(err: ArtifactoryError) -> Self {
        let mut messages = err.messages.into_iter();
        let first = messages.next().unwrap_or_default();
        messages.fold(Self::new(err.status, first), Self::and)
    }
}

impl IntoResponse for AccessError {
    fn into_response(self) -> Response {
        let mut resp = (self.status, Json(self.body())).into_response();
        let headers = resp.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(ACCESS_CONTENT_TYPE),
        );
        // DEEP-REST-004: duplicate and disabled-endpoint answers are not cached.
        if matches!(
            self.status,
            StatusCode::CONFLICT | StatusCode::METHOD_NOT_ALLOWED
        ) {
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        resp
    }
}

/// A failed `/xray/api` request: `{"error":".."}` (REQ-SCAN-004/005/022).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XrayError {
    pub status: StatusCode,
    pub message: String,
}

impl XrayError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// REQ-SCAN-004: no or bad credentials.
    pub fn bad_credentials() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Bad Credentials")
    }

    /// REQ-SCAN-005: authenticated but not allowed.
    pub fn permission_denied() -> Self {
        Self::new(StatusCode::FORBIDDEN, "Permission denied")
    }

    /// REQ-SCAN-022: the request body is not valid JSON.
    pub fn unparsable_json() -> Self {
        Self::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Failed to parse json.")
    }

    pub fn body(&self) -> Value {
        json!({ "error": self.message })
    }
}

impl From<AppError> for XrayError {
    fn from(err: AppError) -> Self {
        let (status, message) = classify(&err);
        match status {
            StatusCode::UNAUTHORIZED => Self::bad_credentials(),
            StatusCode::FORBIDDEN => Self::permission_denied(),
            _ => Self::new(status, message),
        }
    }
}

impl IntoResponse for XrayError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}

/// URL spaces that answer in the Access envelope: Access itself and the
/// platform services built on it (OneModel, evidence). `/lifecycle` keeps
/// the lifecycle wave's Artifactory envelope (its REQs observe that shape).
const ACCESS_ENVELOPE_PREFIXES: [&str; 3] = ["/access", "/onemodel", "/evidence"];

/// An error in the envelope of the compat URL space `path` belongs to:
/// `/access...`, `/onemodel...` and `/evidence...` get [`AccessError`],
/// `/xray...` gets [`XrayError`], and everything else (`/artifactory...`,
/// `/lifecycle...`, `/event...`, `/metadata...`) gets
/// [`ArtifactoryError`].
pub fn error_for_path(path: &str, status: StatusCode, message: impl Into<String>) -> Response {
    if ACCESS_ENVELOPE_PREFIXES.iter().any(|p| path.starts_with(p)) {
        AccessError::new(status, message).into_response()
    } else if path.starts_with("/xray") {
        XrayError::new(status, message).into_response()
    } else {
        ArtifactoryError::new(status, message).into_response()
    }
}

/// One entry of the `errors` array an Xray `200` carries for items it could
/// not answer (REQ-SCAN-022): `{"identifier":..,"error":..}`.
pub fn xray_item_error(identifier: &str, message: &str) -> Value {
    json!({ "identifier": identifier, "error": message })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn render(resp: Response) -> (StatusCode, axum::http::HeaderMap, Value) {
        let status = resp.status();
        let headers = resp.headers().clone();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, headers, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn artifactory_envelope_repeats_status_per_entry() {
        let err = ArtifactoryError::bad_request("first").and("second");
        let (status, headers, body) = render(err.into_response()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        assert_eq!(
            body,
            json!({"errors":[
                {"status":400,"message":"first"},
                {"status":400,"message":"second"}
            ]})
        );
    }

    #[test]
    fn artifactory_constructors_pick_their_status() {
        assert_eq!(
            ArtifactoryError::unauthorized("x").status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            ArtifactoryError::forbidden("x").status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            ArtifactoryError::not_found("x").status,
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn artifactory_maps_app_error_classes() {
        let cases = [
            (AppError::Authentication("bad".into()), 401),
            (AppError::Unauthorized("bad".into()), 401),
            (AppError::Authorization("no".into()), 403),
            (AppError::NotFound("gone".into()), 404),
            (AppError::Validation("bad".into()), 400),
            (AppError::UnprocessableEntity("bad".into()), 400),
            (AppError::Conflict("dup".into()), 409),
            (AppError::Internal("secret".into()), 500),
        ];
        for (err, want) in cases {
            let label = format!("{err:?}");
            let mapped = ArtifactoryError::from(err);
            assert_eq!(mapped.status.as_u16(), want, "{label}");
            assert_eq!(mapped.body()["errors"][0]["status"], want, "{label}");
        }
    }

    #[test]
    fn artifactory_hides_internal_details() {
        let mapped = ArtifactoryError::from(AppError::Database("SELECT 1 FROM users".into()));
        assert_eq!(mapped.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!mapped.messages[0].contains("SELECT"));
    }

    #[tokio::test]
    async fn artifactory_503_carries_retry_after() {
        let err = ArtifactoryError::from(AppError::ServiceUnavailable("busy".into()));
        let (status, headers, _) = render(err.into_response()).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(headers.contains_key(header::RETRY_AFTER));
    }

    #[test]
    fn access_codes_are_status_derived() {
        assert_eq!(access_code(StatusCode::BAD_REQUEST), "BAD_REQUEST");
        assert_eq!(access_code(StatusCode::UNAUTHORIZED), "UNAUTHORIZED");
        assert_eq!(access_code(StatusCode::FORBIDDEN), "FORBIDDEN");
        assert_eq!(access_code(StatusCode::NOT_FOUND), "NOT_FOUND");
        assert_eq!(access_code(StatusCode::CONFLICT), "CONFLICT");
        assert_eq!(
            access_code(StatusCode::INTERNAL_SERVER_ERROR),
            "INTERNAL_SERVER_ERROR"
        );
        assert_eq!(
            access_code(StatusCode::METHOD_NOT_ALLOWED),
            "METHOD_NOT_ALLOWED"
        );
        assert_eq!(access_code(StatusCode::from_u16(599).unwrap()), "HTTP_599");
    }

    #[tokio::test]
    async fn access_envelope_is_utf8_json_with_coded_entries() {
        let err = AccessError::new(StatusCode::NOT_FOUND, "no such token")
            .with_detail("token id 7")
            .and("second");
        let (status, headers, body) = render(err.into_response()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(headers[header::CONTENT_TYPE], ACCESS_CONTENT_TYPE);
        assert!(!headers.contains_key(header::CACHE_CONTROL));
        assert_eq!(
            body,
            json!({"errors":[
                {"code":"NOT_FOUND","message":"no such token","detail":"token id 7"},
                {"code":"NOT_FOUND","message":"second","detail":null}
            ]})
        );
    }

    #[tokio::test]
    async fn access_500_uses_fixed_message_and_null_detail() {
        let err = AccessError::from(AppError::Internal("db password=hunter2".into()))
            .with_detail("stack trace");
        let (status, _, body) = render(err.into_response()).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            body,
            json!({"errors":[{
                "code":"INTERNAL_SERVER_ERROR",
                "message":ACCESS_INTERNAL_MESSAGE,
                "detail":null
            }]})
        );
    }

    #[tokio::test]
    async fn access_conflict_and_disabled_endpoint_are_not_cached() {
        for status in [StatusCode::CONFLICT, StatusCode::METHOD_NOT_ALLOWED] {
            let (_, headers, _) = render(AccessError::new(status, "x").into_response()).await;
            assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{status}");
        }
    }

    #[test]
    fn access_maps_app_error_classes() {
        let cases = [
            (AppError::Unauthorized("x".into()), 401),
            (AppError::Authorization("x".into()), 403),
            (AppError::NotFound("x".into()), 404),
            (AppError::Conflict("x".into()), 409),
            (AppError::Validation("x".into()), 400),
            (AppError::UnprocessableEntity("x".into()), 400),
            (AppError::QuotaExceeded("x".into()), 403),
        ];
        for (err, want) in cases {
            let label = format!("{err:?}");
            assert_eq!(AccessError::from(err).status.as_u16(), want, "{label}");
        }
    }

    #[tokio::test]
    async fn xray_envelope_is_a_single_error_string() {
        let (status, _, body) = render(XrayError::bad_credentials().into_response()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, json!({"error":"Bad Credentials"}));
        let (status, _, body) = render(XrayError::unparsable_json().into_response()).await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(body, json!({"error":"Failed to parse json."}));
    }

    #[test]
    fn xray_maps_auth_failures_to_fixed_wording() {
        assert_eq!(
            XrayError::from(AppError::Authentication("Invalid API token".into())),
            XrayError::bad_credentials()
        );
        assert_eq!(
            XrayError::from(AppError::Authorization("nope".into())),
            XrayError::permission_denied()
        );
        let nf = XrayError::from(AppError::NotFound("no policy p1".into()));
        assert_eq!(nf.status, StatusCode::NOT_FOUND);
        assert_eq!(nf.message, "no policy p1");
    }

    #[test]
    fn xray_item_error_shape() {
        assert_eq!(
            xray_item_error("default/r/a.jar", "not indexed"),
            json!({"identifier":"default/r/a.jar","error":"not indexed"})
        );
    }
}
