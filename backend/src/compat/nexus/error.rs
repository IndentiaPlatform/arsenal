//! Every error body the Nexus URL space answers with.
//!
//! Clients and the conformance suite compare these bodies byte for byte, so
//! handlers never format an error by hand: they return a [`NexusError`] built
//! by one of the constructors below, one per shape Nexus 3 uses.
//!
//! | constructor | status | content type | body |
//! |---|---|---|---|
//! | [`NexusError::validation`] | 400 | `application/vnd.siesta-validation-errors-v1+json` | `[{"id":"<id>","message":"<msg>"}]` |
//! | [`NexusError::star`] | any | `application/json` | `{"id":"*","message":"\"<msg>\""}` |
//! | [`NexusError::star_raw`] | any | `application/json` | `{"id":"*","message":"<msg>"}` |
//! | [`NexusError::siesta`] | any | `application/json` | `{"status-code":N,"status-message":"<NAME>","siesta-faultid":"<uuid>"}` |
//! | [`NexusError::xo_text`] | any | `text/plain` | `ValidationErrorXO{id='*', message='<msg>'}` |
//! | [`NexusError::server_text`] | 500 | `text/plain` | `ERROR: (ID <uuid>) <msg>` |
//! | [`NexusError::error_obj`] | any | `application/json` | `{"error":"<msg>"}` |
//! | [`NexusError::plain`] | any | `text/plain` | `<text>` (content paths) |
//! | [`NexusError::empty`] | any | none | no body |
//! | [`NexusError::unauthorized`] | 401 | none | no body, Nexus `WWW-Authenticate` challenge |
//! | [`NexusError::html`] | any | `text/html;charset=utf-8` | the Nexus HTML error page, `no-store` |

use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Serialize;

use crate::error::AppError;

/// Content type of a Siesta bean-validation error array.
pub const VALIDATION_CONTENT_TYPE: &str = "application/vnd.siesta-validation-errors-v1+json";
/// The realm of every Nexus-compatible Basic challenge.
pub const REALM: &str = "Arsenal";
/// `WWW-Authenticate` on `/service/rest/...`.
pub const REST_CHALLENGE: &str = "Basic realm=\"Arsenal\"";
/// `WWW-Authenticate` on `/repository/...` and the docker connectors.
pub const CONTENT_CHALLENGE: &str = "BASIC realm=\"Arsenal\"";
/// Content type of the HTML error page.
pub const HTML_CONTENT_TYPE: &str = "text/html;charset=utf-8";
/// `Cache-Control` of the HTML error page.
pub const HTML_CACHE_CONTROL: &str = "no-cache, no-store, max-age=0, must-revalidate";

/// One `{"id","message"}` entry of a validation array or a star object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationEntry {
    pub id: String,
    pub message: String,
}

impl ValidationEntry {
    pub fn new(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            message: message.into(),
        }
    }
}

/// Which URL space a 401 is answered in (the challenge differs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengeScope {
    Rest,
    Content,
}

/// The shape of a Nexus error response (see the module table).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shape {
    Validation(Vec<ValidationEntry>),
    Star(String),
    Siesta,
    XoText(String),
    ServerText(String),
    PoolExhausted,
    ErrorObj(String),
    Plain(String),
    Empty,
    Unauthorized(ChallengeScope),
    /// The HTML error page; `None` shows the status reason as the detail.
    Html(Option<String>),
}

/// An error in one of the Nexus body shapes. Build it with a constructor;
/// it renders through [`IntoResponse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NexusError {
    status: StatusCode,
    shape: Shape,
}

pub type NexusResult<T> = Result<T, NexusError>;

impl NexusError {
    /// 400 bean-validation array. `entries` are `(id, message)` pairs.
    pub fn validation<I, K, M>(entries: I) -> Self
    where
        I: IntoIterator<Item = (K, M)>,
        K: Into<String>,
        M: Into<String>,
    {
        Self::validation_entries(
            entries
                .into_iter()
                .map(|(id, msg)| ValidationEntry::new(id, msg))
                .collect(),
        )
    }

    /// 400 bean-validation array from ready entries.
    pub fn validation_entries(entries: Vec<ValidationEntry>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            shape: Shape::Validation(entries),
        }
    }

    /// Business-rule error `{"id":"*","message":"\"<msg>\""}`: the message is
    /// itself a quoted JSON string.
    pub fn star(status: StatusCode, msg: impl AsRef<str>) -> Self {
        let quoted = serde_json::to_string(msg.as_ref()).unwrap_or_default();
        Self {
            status,
            shape: Shape::Star(quoted),
        }
    }

    /// `{"id":"*","message":"<msg>"}` without the inner quotes (blob-store
    /// lookups, `Could not process the input: ...`).
    pub fn star_raw(status: StatusCode, msg: impl Into<String>) -> Self {
        Self {
            status,
            shape: Shape::Star(msg.into()),
        }
    }

    /// Siesta's generic fault body with a fresh fault id.
    pub fn siesta(status: StatusCode) -> Self {
        Self {
            status,
            shape: Shape::Siesta,
        }
    }

    /// `text/plain` body `ValidationErrorXO{id='*', message='<msg>'}`.
    pub fn xo_text(status: StatusCode, msg: impl Into<String>) -> Self {
        Self {
            status,
            shape: Shape::XoText(msg.into()),
        }
    }

    /// 500 `text/plain` body `ERROR: (ID <uuid>) <msg>`.
    pub fn server_text(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            shape: Shape::ServerText(msg.into()),
        }
    }

    /// `{"error":"<msg>"}` (the newer endpoints: migration, usage history,
    /// the evaluation scheduler).
    pub fn error_obj(status: StatusCode, msg: impl Into<String>) -> Self {
        Self {
            status,
            shape: Shape::ErrorObj(msg.into()),
        }
    }

    /// A `text/plain` body exactly `text` (content paths).
    pub fn plain(status: StatusCode, text: impl Into<String>) -> Self {
        Self {
            status,
            shape: Shape::Plain(text.into()),
        }
    }

    /// A status with no body (PUT/DELETE of an unknown repository).
    pub fn empty(status: StatusCode) -> Self {
        Self {
            status,
            shape: Shape::Empty,
        }
    }

    /// 401 with the Nexus challenge of `scope` and no body.
    pub fn unauthorized(scope: ChallengeScope) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            shape: Shape::Unauthorized(scope),
        }
    }

    /// The Nexus HTML error page (`<title>{code} - Sonatype Nexus
    /// Repository</title>`) with the status reason as its message. Nexus
    /// answers with it outside the REST API: unknown content paths, a proxy
    /// path never fetched (503), `/error.html`, `/throw.html`.
    pub fn html(status: StatusCode) -> Self {
        Self {
            status,
            shape: Shape::Html(None),
        }
    }

    /// The HTML error page with `detail` as its message (HTML-escaped).
    pub fn html_with(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            shape: Shape::Html(Some(detail.into())),
        }
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The `{id, message}` entries of a validation array or a star object
    /// (empty for the other shapes), to merge or inspect violations.
    pub fn into_entries(self) -> Vec<ValidationEntry> {
        match self.shape {
            Shape::Validation(entries) => entries,
            Shape::Star(msg) => vec![ValidationEntry::new("*", msg)],
            _ => Vec::new(),
        }
    }
}

/// The header carrying a Siesta fault's id (the body's `siesta-faultid`).
pub const SIESTA_FAULT_ID: &str = "x-siesta-faultid";

/// The text the two `ERROR: (ID ...)` / Siesta shapes put around a fresh
/// fault id.
fn fault_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// `NOT_FOUND`, `BAD_REQUEST`, ...: the upper-snake reason phrase.
fn status_name(status: StatusCode) -> String {
    status
        .canonical_reason()
        .unwrap_or("UNKNOWN")
        .to_ascii_uppercase()
        .replace([' ', '-'], "_")
}

fn with_type(
    status: StatusCode,
    ctype: &'static str,
    body: impl Into<axum::body::Body>,
) -> Response {
    let mut resp = (status, body.into()).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    resp
}

/// Minimal HTML text escaping for the error page detail.
fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The body of the Nexus HTML error page for `status`.
pub fn html_page(status: StatusCode, detail: Option<&str>) -> String {
    let code = status.as_u16();
    let reason = status.canonical_reason().unwrap_or("Error");
    let message = escape_html(detail.unwrap_or(reason));
    format!(
        "<!DOCTYPE html>\n\
<html lang=\"en\">\n\
<head>\n\
  <title>{code} - Arsenal</title>\n\
  <meta charset=\"UTF-8\"/>\n\
  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/>\n\
</head>\n\
<body>\n\
<div class=\"nexus-header\">\n\
  <div class=\"product-id\">\n\
    <div class=\"product-id__line-1\"><span class=\"product-name\">Arsenal</span></div>\n\
  </div>\n\
</div>\n\
<div class=\"error-page\">\n\
  <div class=\"error-page-header\">\n\
    <div class=\"error-title\">Error <span class=\"error-code\">{code}</span></div>\n\
  </div>\n\
  <div class=\"error-message\">{message}</div>\n\
</div>\n\
</body>\n\
</html>\n"
    )
}

fn json_body(status: StatusCode, ctype: &'static str, value: &impl Serialize) -> Response {
    with_type(status, ctype, serde_json::to_vec(value).unwrap_or_default())
}

impl IntoResponse for NexusError {
    fn into_response(self) -> Response {
        let status = self.status;
        match self.shape {
            Shape::Validation(entries) => json_body(status, VALIDATION_CONTENT_TYPE, &entries),
            Shape::Star(message) => json_body(
                status,
                "application/json",
                &ValidationEntry::new("*", message),
            ),
            Shape::Siesta => {
                let id = fault_id();
                let mut resp = json_body(
                    status,
                    "application/json",
                    &serde_json::json!({
                        "status-code": status.as_u16(),
                        "status-message": status_name(status),
                        "siesta-faultid": id,
                    }),
                );
                if let Ok(v) = HeaderValue::from_str(&id) {
                    resp.headers_mut().insert(SIESTA_FAULT_ID, v);
                }
                resp
            }
            Shape::XoText(message) => with_type(
                status,
                "text/plain",
                format!("ValidationErrorXO{{id='*', message='{message}'}}"),
            ),
            Shape::ServerText(message) => with_type(
                status,
                "text/plain",
                format!("ERROR: (ID {}) {message}", fault_id()),
            ),
            Shape::PoolExhausted => {
                AppError::Store(arsenal_store::Error::PoolTimedOut).into_response()
            }
            Shape::ErrorObj(message) => json_body(
                status,
                "application/json",
                &serde_json::json!({ "error": message }),
            ),
            Shape::Plain(text) => with_type(status, "text/plain", text),
            Shape::Empty => status.into_response(),
            Shape::Html(detail) => {
                let mut resp = with_type(
                    status,
                    HTML_CONTENT_TYPE,
                    html_page(status, detail.as_deref()),
                );
                resp.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static(HTML_CACHE_CONTROL),
                );
                resp
            }
            Shape::Unauthorized(scope) => {
                let challenge = match scope {
                    ChallengeScope::Rest => REST_CHALLENGE,
                    ChallengeScope::Content => CONTENT_CHALLENGE,
                };
                let mut resp = status.into_response();
                resp.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    HeaderValue::from_static(challenge),
                );
                resp
            }
        }
    }
}

/// A native error surfacing through a Nexus REST handler. Client errors keep
/// their (already client-safe) message in the business-rule shape; a missing
/// object is Siesta's 404; server faults are the `ERROR: (ID ...)` text with
/// the generic message (the detail is logged, never sent).
impl From<AppError> for NexusError {
    fn from(err: AppError) -> Self {
        if err.is_pool_timeout() {
            return Self {
                status: StatusCode::SERVICE_UNAVAILABLE,
                shape: Shape::PoolExhausted,
            };
        }
        let (status, code) = err.status_and_code();
        let message = err.user_message();
        if status.is_server_error() {
            tracing::error!(error = %err, code, "Nexus request error");
            return Self::server_text(message);
        }
        match status {
            StatusCode::UNAUTHORIZED => Self::unauthorized(ChallengeScope::Rest),
            StatusCode::FORBIDDEN => Self::siesta(StatusCode::FORBIDDEN),
            StatusCode::NOT_FOUND => Self::siesta(StatusCode::NOT_FOUND),
            _ => Self::star(status, message),
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn render(
        err: NexusError,
    ) -> (StatusCode, Option<String>, axum::http::HeaderMap, String) {
        let resp = err.into_response();
        let status = resp.status();
        let headers = resp.headers().clone();
        let ctype = headers
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string());
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (
            status,
            ctype,
            headers,
            String::from_utf8(body.to_vec()).unwrap(),
        )
    }

    /// Replaces the one uuid in `body` with `<uuid>`.
    fn mask_uuid(body: &str) -> String {
        let re = regex::Regex::new("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
            .unwrap();
        assert_eq!(re.find_iter(body).count(), 1, "{body}");
        re.replace(body, "<uuid>").into_owned()
    }

    #[tokio::test]
    async fn validation_is_the_siesta_array() {
        let err = NexusError::validation([
            (
                "ApiCreateUser.createUser.arg0.emailAddress",
                "must be a well-formed email address",
            ),
            ("name", "must not be empty"),
        ]);
        let (status, ctype, _, body) = render(err).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(ctype.as_deref(), Some(VALIDATION_CONTENT_TYPE));
        assert_eq!(
            body,
            r#"[{"id":"ApiCreateUser.createUser.arg0.emailAddress","message":"must be a well-formed email address"},{"id":"name","message":"must not be empty"}]"#
        );
    }

    #[tokio::test]
    async fn database_pool_timeouts_keep_the_retryable_response() {
        for error in [
            AppError::Store(arsenal_store::Error::PoolTimedOut),
            AppError::Database(arsenal_store::Error::PoolTimedOut.to_string()),
        ] {
            let (status, _, headers, body) = render(NexusError::from(error)).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                headers[header::RETRY_AFTER],
                crate::error::RETRY_AFTER_SECS_ON_503
            );
            let error: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(error["code"], "POOL_EXHAUSTED");
        }
    }

    #[tokio::test]
    async fn star_quotes_the_message_and_star_raw_does_not() {
        let (status, ctype, _, body) = render(NexusError::star(
            StatusCode::BAD_REQUEST,
            "Blob store not found",
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(ctype.as_deref(), Some("application/json"));
        assert_eq!(body, r#"{"id":"*","message":"\"Blob store not found\""}"#);

        // Inner quotes and newlines are escaped twice, like Jackson does.
        let (_, _, _, body) = render(NexusError::star(
            StatusCode::BAD_REQUEST,
            "Failed; 1 failure\nRole 'x' \"y\"",
        ))
        .await;
        assert_eq!(
            body,
            r#"{"id":"*","message":"\"Failed; 1 failure\\nRole 'x' \\\"y\\\"\""}"#
        );

        let (status, _, _, body) = render(NexusError::star_raw(
            StatusCode::NOT_FOUND,
            "Unable to find blob store 'x'",
        ))
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(
            body,
            r#"{"id":"*","message":"Unable to find blob store 'x'"}"#
        );
    }

    #[tokio::test]
    async fn siesta_has_the_three_keys_and_the_upper_snake_name() {
        for (status, name) in [
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            (StatusCode::BAD_REQUEST, "BAD_REQUEST"),
            (StatusCode::METHOD_NOT_ALLOWED, "METHOD_NOT_ALLOWED"),
        ] {
            let (got, ctype, headers, body) = render(NexusError::siesta(status)).await;
            assert_eq!(got, status);
            let id = headers[SIESTA_FAULT_ID].to_str().unwrap().to_string();
            assert!(body.contains(&format!(r#""siesta-faultid":"{id}""#)));
            assert_eq!(ctype.as_deref(), Some("application/json"));
            assert_eq!(
                mask_uuid(&body),
                format!(
                    r#"{{"siesta-faultid":"<uuid>","status-code":{},"status-message":"{name}"}}"#,
                    status.as_u16()
                )
            );
        }
    }

    #[tokio::test]
    async fn xo_text_and_server_text_are_plain_text() {
        let (status, ctype, _, body) = render(NexusError::xo_text(
            StatusCode::BAD_REQUEST,
            "Asset search returned no results",
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(ctype.as_deref(), Some("text/plain"));
        assert_eq!(
            body,
            "ValidationErrorXO{id='*', message='Asset search returned no results'}"
        );

        let (status, ctype, _, body) = render(NexusError::server_text(
            "java.lang.NullPointerException: 'enabled' is required",
        ))
        .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(ctype.as_deref(), Some("text/plain"));
        assert_eq!(
            mask_uuid(&body),
            "ERROR: (ID <uuid>) java.lang.NullPointerException: 'enabled' is required"
        );
    }

    #[tokio::test]
    async fn error_obj_plain_and_empty() {
        let (status, ctype, _, body) = render(NexusError::error_obj(
            StatusCode::NOT_FOUND,
            "Scheduler task not found",
        ))
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(ctype.as_deref(), Some("application/json"));
        assert_eq!(body, r#"{"error":"Scheduler task not found"}"#);

        let (status, ctype, _, body) = render(NexusError::plain(
            StatusCode::NOT_FOUND,
            "Repository not found",
        ))
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(ctype.as_deref(), Some("text/plain"));
        assert_eq!(body, "Repository not found");

        let (status, ctype, _, body) = render(NexusError::empty(StatusCode::NOT_FOUND)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(ctype, None);
        assert_eq!(body, "");
    }

    #[tokio::test]
    async fn unauthorized_carries_the_scope_challenge() {
        for (scope, challenge) in [
            (ChallengeScope::Rest, REST_CHALLENGE),
            (ChallengeScope::Content, CONTENT_CHALLENGE),
        ] {
            let (status, _, headers, body) = render(NexusError::unauthorized(scope)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert_eq!(
                headers
                    .get(header::WWW_AUTHENTICATE)
                    .unwrap()
                    .to_str()
                    .unwrap(),
                challenge
            );
            assert!(challenge.ends_with(&format!("realm=\"{REALM}\"")));
            assert_eq!(body, "");
        }
    }

    #[tokio::test]
    async fn html_is_the_nexus_error_page() {
        for status in [
            StatusCode::NOT_FOUND,
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let (got, ctype, headers, body) = render(NexusError::html(status)).await;
            assert_eq!(got, status);
            assert_eq!(ctype.as_deref(), Some(HTML_CONTENT_TYPE));
            assert_eq!(
                headers.get(header::CACHE_CONTROL).unwrap(),
                HTML_CACHE_CONTROL
            );
            assert!(body.contains(&format!("<title>{} - Arsenal</title>", status.as_u16())));
            assert!(body.contains(status.canonical_reason().unwrap()), "{body}");
        }
        let (status, _, _, body) = render(NexusError::html_with(
            StatusCode::BAD_REQUEST,
            "Malformed <Authorization> header & 'x'",
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("<title>400 - Arsenal</title>"));
        assert!(
            body.contains("Malformed &lt;Authorization&gt; header &amp; &#39;x&#39;"),
            "{body}"
        );
        assert!(!body.contains("<Authorization>"));
    }

    #[tokio::test]
    async fn app_errors_map_onto_nexus_shapes() {
        let e: NexusError = AppError::Validation("Name is taken".into()).into();
        assert_eq!(
            e,
            NexusError::star(
                StatusCode::BAD_REQUEST,
                AppError::Validation("Name is taken".into()).user_message()
            )
        );
        let e: NexusError = AppError::Conflict("dup".into()).into();
        assert_eq!(e.status(), StatusCode::CONFLICT);
        assert!(matches!(e.shape, Shape::Star(_)));

        let e: NexusError = AppError::NotFound("repo".into()).into();
        assert_eq!(e, NexusError::siesta(StatusCode::NOT_FOUND));
        let e: NexusError = AppError::Authorization("no".into()).into();
        assert_eq!(e, NexusError::siesta(StatusCode::FORBIDDEN));
        let e: NexusError = AppError::Unauthorized("no".into()).into();
        assert_eq!(e, NexusError::unauthorized(ChallengeScope::Rest));

        // Server faults never leak the detail.
        let e: NexusError = AppError::Database("SELECT secret".into()).into();
        let (status, ctype, _, body) = render(e).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(ctype.as_deref(), Some("text/plain"));
        assert!(body.starts_with("ERROR: (ID "), "{body}");
        assert!(!body.contains("SELECT"), "{body}");
    }
}
