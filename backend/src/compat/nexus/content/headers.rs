//! The response headers Nexus clients see on a content read (N3.0):
//! `ETag: "<sha1>"`, `Last-Modified` (RFC 1123, GMT), the repository's
//! `Content-Disposition` (`attachment` / `inline`, no file name) and the
//! conditional answers (`If-None-Match` / `If-Modified-Since` → `304`).
//!
//! The native routes tag content with its sha256 and know nothing of the
//! Nexus disposition setting, so the dispatcher looks the stored asset up
//! before forwarding a `GET`/`HEAD`: a fresh conditional request is answered
//! here without touching the blob, any other one is forwarded without its
//! preconditions and the successful native answer gets the Nexus headers.

use arsenal_store::StorePool;
use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::Response,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// What Nexus derives its read headers from: the stored asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    /// The quoted entity tag, `"<sha1>"` (sha256 when no sha1 was kept).
    pub etag: String,
    /// The last write, second precision.
    pub modified: DateTime<Utc>,
}

impl Stored {
    pub fn new(sha1: Option<&str>, sha256: &str, modified: DateTime<Utc>) -> Self {
        let tag = sha1
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| sha256.trim());
        Self {
            etag: format!("\"{tag}\""),
            modified: DateTime::from_timestamp(modified.timestamp(), 0).unwrap_or(modified),
        }
    }

    /// `Last-Modified` in the RFC 1123 form, always `GMT`.
    pub fn last_modified(&self) -> String {
        self.modified
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string()
    }
}

/// The live asset at `path` (with or without its leading `/`) of the
/// repository `repository_id`.
pub async fn stored(
    db: &StorePool,
    repository_id: Uuid,
    path: &str,
) -> Result<Option<Stored>, arsenal_store::Error> {
    let bare = path.trim_start_matches('/');
    if bare.is_empty() {
        return Ok(None);
    }
    let row: Option<(Option<String>, String, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT COALESCE(NULLIF(btrim(a.checksum_sha1), ''), \
                CASE WHEN x.digests_for = a.checksum_sha256 THEN x.checksum_sha1 END), \
                a.checksum_sha256, a.updated_at FROM artifacts a \
         LEFT JOIN nexus_asset_extra x ON x.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.path IN ($2, '/' || $2) AND a.is_deleted = false \
         ORDER BY a.updated_at DESC LIMIT 1",
    )
    .bind(repository_id)
    .bind(bare)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(sha1, sha256, at)| Stored::new(sha1.as_deref(), &sha256, at)))
}

/// The client's preconditions, taken off the request so the native route
/// (which compares sha256 tags) does not judge them.
#[derive(Debug, Default, Clone)]
pub struct Conditions {
    if_none_match: Option<String>,
    if_modified_since: Option<String>,
}

impl Conditions {
    pub fn take(request: &mut Request) -> Self {
        Self::take_from(request.headers_mut())
    }

    fn take_from(headers: &mut HeaderMap) -> Self {
        let mut text = |name| {
            headers
                .remove(name)
                .and_then(|v: HeaderValue| v.to_str().ok().map(str::to_string))
        };
        Self {
            if_none_match: text(header::IF_NONE_MATCH),
            if_modified_since: text(header::IF_MODIFIED_SINCE),
        }
    }

    /// Whether the client already holds `stored` (RFC 9110 §13.2.2:
    /// `If-None-Match` decides when present, else `If-Modified-Since`).
    pub fn fresh(&self, stored: &Stored) -> bool {
        if let Some(inm) = &self.if_none_match {
            return etag_listed(inm, &stored.etag);
        }
        self.if_modified_since
            .as_deref()
            .and_then(|v| DateTime::parse_from_rfc2822(v.trim()).ok())
            .is_some_and(|since| stored.modified <= since.with_timezone(&Utc))
    }
}

/// Whether the `If-None-Match` list names `etag` (weak comparison, `*`).
fn etag_listed(list: &str, etag: &str) -> bool {
    list.split(',').map(str::trim).any(|t| {
        t == "*"
            || t.strip_prefix("W/").unwrap_or(t) == etag
            || t.trim_matches('"') == etag.trim_matches('"')
    })
}

/// `304 Not Modified` without a body, carrying the validators.
pub fn not_modified(stored: &Stored) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::NOT_MODIFIED;
    set_validators(resp.headers_mut(), stored);
    resp
}

/// The Nexus read headers on a successful (`200`/`206`) native answer.
pub fn apply(mut response: Response, stored: &Stored, disposition: Option<&str>) -> Response {
    if !matches!(
        response.status(),
        StatusCode::OK | StatusCode::PARTIAL_CONTENT
    ) {
        return response;
    }
    set_validators(response.headers_mut(), stored);
    apply_disposition(response, disposition)
}

/// The repository's `Content-Disposition` on a successful (`200`/`206`)
/// native answer, without the validators (a proxy's first fetch, whose
/// asset is stored while it streams).
pub fn apply_disposition(mut response: Response, disposition: Option<&str>) -> Response {
    if !matches!(
        response.status(),
        StatusCode::OK | StatusCode::PARTIAL_CONTENT
    ) {
        return response;
    }
    if let Some(v) = disposition.and_then(|d| HeaderValue::from_str(&d.to_ascii_lowercase()).ok()) {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, v);
    }
    response
}

fn set_validators(h: &mut HeaderMap, stored: &Stored) {
    if let Ok(v) = HeaderValue::from_str(&stored.etag) {
        h.insert(header::ETAG, v);
    }
    if let Ok(v) = HeaderValue::from_str(&stored.last_modified()) {
        h.insert(header::LAST_MODIFIED, v);
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 9, 4, 5).unwrap() + chrono::Duration::milliseconds(678)
    }

    fn stored() -> Stored {
        Stored::new(Some("abc1"), "ff256", at())
    }

    #[test]
    fn the_tag_is_the_quoted_sha1_else_sha256() {
        assert_eq!(stored().etag, "\"abc1\"");
        assert_eq!(Stored::new(None, "ff256 ", at()).etag, "\"ff256\"");
        assert_eq!(Stored::new(Some("  "), "ff256", at()).etag, "\"ff256\"");
    }

    #[test]
    fn last_modified_is_rfc1123_gmt_in_whole_seconds() {
        assert_eq!(stored().last_modified(), "Tue, 03 Nov 2026 09:04:05 GMT");
        assert_eq!(stored().modified.timestamp_subsec_millis(), 0);
    }

    fn conditions(pairs: &[(header::HeaderName, &str)]) -> (Conditions, HeaderMap) {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(k.clone(), HeaderValue::from_str(v).unwrap());
        }
        h.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
        (Conditions::take_from(&mut h), h)
    }

    #[test]
    fn preconditions_are_taken_off_the_request() {
        let (_, left) = conditions(&[
            (header::IF_NONE_MATCH, "\"abc1\""),
            (header::IF_MODIFIED_SINCE, "Tue, 03 Nov 2026 09:04:05 GMT"),
        ]);
        assert!(!left.contains_key(header::IF_NONE_MATCH));
        assert!(!left.contains_key(header::IF_MODIFIED_SINCE));
        assert!(left.contains_key(header::ACCEPT));
    }

    #[test]
    fn if_none_match_compares_the_sha1_tag() {
        let s = stored();
        for (v, want) in [
            ("\"abc1\"", true),
            ("W/\"abc1\"", true),
            ("\"x\", \"abc1\"", true),
            ("*", true),
            ("\"ff256\"", false),
            ("\"x\"", false),
        ] {
            assert_eq!(
                conditions(&[(header::IF_NONE_MATCH, v)]).0.fresh(&s),
                want,
                "{v}"
            );
        }
        // If-None-Match decides over If-Modified-Since.
        let (c, _) = conditions(&[
            (header::IF_NONE_MATCH, "\"x\""),
            (header::IF_MODIFIED_SINCE, "Tue, 03 Nov 2026 10:00:00 GMT"),
        ]);
        assert!(!c.fresh(&s));
    }

    #[test]
    fn if_modified_since_compares_whole_seconds() {
        let s = stored();
        for (v, want) in [
            ("Tue, 03 Nov 2026 09:04:05 GMT", true),
            ("Tue, 03 Nov 2026 09:04:04 GMT", false),
            ("Wed, 04 Nov 2026 00:00:00 GMT", true),
            ("not a date", false),
        ] {
            assert_eq!(
                conditions(&[(header::IF_MODIFIED_SINCE, v)]).0.fresh(&s),
                want,
                "{v}"
            );
        }
        assert!(!Conditions::default().fresh(&s));
    }

    #[test]
    fn not_modified_has_no_body_and_the_validators() {
        let r = not_modified(&stored());
        assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(r.headers()[header::ETAG], "\"abc1\"");
        assert_eq!(
            r.headers()[header::LAST_MODIFIED],
            "Tue, 03 Nov 2026 09:04:05 GMT"
        );
    }

    #[test]
    fn apply_sets_the_nexus_headers_on_a_200_only() {
        let mut native = Response::new(Body::from("x"));
        native
            .headers_mut()
            .insert(header::ETAG, HeaderValue::from_static("\"ff256\""));
        native.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment; filename=\"f.txt\""),
        );
        let r = apply(native, &stored(), Some("ATTACHMENT"));
        assert_eq!(r.headers()[header::ETAG], "\"abc1\"");
        assert_eq!(r.headers()[header::CONTENT_DISPOSITION], "attachment");
        assert!(r.headers().contains_key(header::LAST_MODIFIED));

        let r = apply(Response::new(Body::empty()), &stored(), Some("INLINE"));
        assert_eq!(r.headers()[header::CONTENT_DISPOSITION], "inline");

        let r = apply(Response::new(Body::empty()), &stored(), None);
        assert!(!r.headers().contains_key(header::CONTENT_DISPOSITION));

        let r = apply_disposition(Response::new(Body::empty()), Some("ATTACHMENT"));
        assert_eq!(r.headers()[header::CONTENT_DISPOSITION], "attachment");
        assert!(!r.headers().contains_key(header::ETAG));

        let mut missing = Response::new(Body::empty());
        *missing.status_mut() = StatusCode::NOT_FOUND;
        assert!(!apply(missing, &stored(), Some("INLINE"))
            .headers()
            .contains_key(header::ETAG));
    }
}
