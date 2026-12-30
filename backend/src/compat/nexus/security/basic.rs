//! Basic header parsing and per-username authentication throttling
//! (REQ-NEXUS-SECURITY-045, 046), called from `nexus_auth_middleware`.
//!
//! Parsing: a `Basic` value that is not Base64 is a `400 Malformed
//! Authorization header` (status line and HTML body); the Base64 of `:` alone
//! is no credential at all; a decoded value without a colon is a `401` with an
//! empty body. Everything else goes through the fork's credential resolution.
//!
//! Throttling: failed password checks are counted per username. The fourth
//! failure blocks the username for 30 s (answered `429` with `Retry-After`),
//! every request for it is refused while blocked, even with the right
//! password; once a block ends the next failure blocks again for twice as long
//! (capped at 900 s); a success resets everything. At most 10 000 usernames are
//! tracked. [`Throttle`] is the pure state machine over an injected clock.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::{DecodePaddingMode, Engine};

use super::super::error::NexusError;

/// The status reason and page text of a malformed Basic header.
pub const MALFORMED: &str = "Malformed Authorization header";
/// The 429 page text.
pub const TOO_MANY: &str = "Too many authentication attempts";

/// Failures allowed before the first block.
const ALLOWED_FAILURES: u32 = 3;
const FIRST_BLOCK: Duration = Duration::from_secs(30);
const MAX_BLOCK: Duration = Duration::from_secs(900);
const MAX_KEYS: usize = 10_000;

/// Standard alphabet, padding optional (Shiro's decoder is lenient on it).
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// What a `Basic` `Authorization` header carries.
#[derive(Debug, PartialEq, Eq)]
pub enum BasicHeader {
    /// Not a `Basic` header (or none): left to the fork's resolution.
    NotBasic,
    /// Not Base64 (or not UTF-8 once decoded).
    Malformed,
    /// The Base64 of `:` alone: no credential.
    Empty,
    /// Decoded, but without a colon.
    NoColon,
    /// `username:password`; only the username matters here.
    Credentials { username: String },
}

/// Classify the request's `Authorization` header.
pub fn parse(headers: &HeaderMap) -> BasicHeader {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return BasicHeader::NotBasic;
    };
    let value = value.trim();
    let Some((scheme, encoded)) = value.split_once(' ') else {
        return BasicHeader::NotBasic;
    };
    if !scheme.eq_ignore_ascii_case("basic") {
        return BasicHeader::NotBasic;
    }
    let Ok(decoded) = LENIENT.decode(encoded.trim()) else {
        return BasicHeader::Malformed;
    };
    let Ok(decoded) = String::from_utf8(decoded) else {
        return BasicHeader::Malformed;
    };
    match decoded.split_once(':') {
        None => BasicHeader::NoColon,
        Some(("", "")) => BasicHeader::Empty,
        Some((user, _)) => BasicHeader::Credentials {
            username: user.to_string(),
        },
    }
}

/// `400 Malformed Authorization header`: reason phrase and HTML page.
pub fn malformed() -> Response {
    let mut resp = NexusError::html_with(StatusCode::BAD_REQUEST, MALFORMED).into_response();
    resp.extensions_mut()
        .insert(hyper::ext::ReasonPhrase::from_static(MALFORMED.as_bytes()));
    resp
}

/// `429` with `Retry-After` and the HTML page.
pub fn too_many(retry_after: u64) -> Response {
    let mut resp = NexusError::html_with(StatusCode::TOO_MANY_REQUESTS, TOO_MANY).into_response();
    resp.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(retry_after));
    resp
}

#[derive(Debug, Clone)]
struct Entry {
    failures: u32,
    blocks: u32,
    blocked_until: Option<Instant>,
    last_seen: Instant,
}

/// Per-username failure counts and blocks.
#[derive(Debug, Default)]
pub struct Throttle {
    entries: HashMap<String, Entry>,
}

/// Whole seconds left until `until`, at least 1.
fn secs_left(until: Instant, now: Instant) -> u64 {
    let left = until.saturating_duration_since(now);
    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    secs.max(1)
}

impl Throttle {
    /// `Some(retry_after)` while `username` is blocked at `now`.
    pub fn blocked(&self, username: &str, now: Instant) -> Option<u64> {
        let until = self.entries.get(username)?.blocked_until?;
        (until > now).then(|| secs_left(until, now))
    }

    /// Record a failed password check; `Some(retry_after)` when it starts a
    /// block.
    pub fn failure(&mut self, username: &str, now: Instant) -> Option<u64> {
        if !self.entries.contains_key(username) {
            self.make_room(now);
        }
        let e = self.entries.entry(username.to_string()).or_insert(Entry {
            failures: 0,
            blocks: 0,
            blocked_until: None,
            last_seen: now,
        });
        e.last_seen = now;
        e.failures = e.failures.saturating_add(1);
        if e.failures <= ALLOWED_FAILURES {
            return None;
        }
        let factor = 1u32 << e.blocks.min(16);
        let block = FIRST_BLOCK.saturating_mul(factor).min(MAX_BLOCK);
        e.blocks = e.blocks.saturating_add(1);
        e.blocked_until = Some(now + block);
        Some(block.as_secs())
    }

    /// A successful login resets the username.
    pub fn success(&mut self, username: &str) {
        self.entries.remove(username);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Keep at most `MAX_KEYS - 1` entries before an insert: drop the idle
    /// (unblocked) ones first, then the least recently seen.
    fn make_room(&mut self, now: Instant) {
        if self.entries.len() < MAX_KEYS {
            return;
        }
        self.entries
            .retain(|_, e| e.blocked_until.is_some_and(|u| u > now));
        while self.entries.len() >= MAX_KEYS {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_seen)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }
}

fn global() -> &'static Mutex<Throttle> {
    static T: OnceLock<Mutex<Throttle>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(Throttle::default()))
}

fn with_global<R>(f: impl FnOnce(&mut Throttle) -> R) -> R {
    let mut guard = global().lock().unwrap_or_else(|p| p.into_inner());
    f(&mut guard)
}

/// The process-wide throttle: `Some(retry_after)` while `username` is blocked.
pub fn blocked(username: &str) -> Option<u64> {
    with_global(|t| t.blocked(username, Instant::now()))
}

/// Record a failure in the process-wide throttle.
pub fn record_failure(username: &str) -> Option<u64> {
    with_global(|t| t.failure(username, Instant::now()))
}

/// Record a success in the process-wide throttle.
pub fn record_success(username: &str) {
    with_global(|t| t.success(username))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    fn headers(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_str(v).unwrap());
        h
    }

    fn b64(s: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(s)
    }

    #[test]
    fn parse_classifies_basic_headers() {
        assert_eq!(parse(&HeaderMap::new()), BasicHeader::NotBasic);
        assert_eq!(parse(&headers("Bearer abc")), BasicHeader::NotBasic);
        assert_eq!(parse(&headers("rawtoken")), BasicHeader::NotBasic);
        assert_eq!(
            parse(&headers("Basic !!!not-base64")),
            BasicHeader::Malformed
        );
        assert_eq!(
            parse(&headers(&format!("Basic {}", b64(":")))),
            BasicHeader::Empty
        );
        assert_eq!(
            parse(&headers(&format!("Basic {}", b64("no-colon")))),
            BasicHeader::NoColon
        );
        assert_eq!(
            parse(&headers(&format!("basic {}", b64("u:p:q")))),
            BasicHeader::Credentials {
                username: "u".into()
            }
        );
        // Padding is optional, an empty password is still a credential.
        assert_eq!(
            parse(&headers("Basic dTo")),
            BasicHeader::Credentials {
                username: "u".into()
            }
        );
        assert_eq!(
            parse(&headers(&format!("Basic {}", b64(":pw")))),
            BasicHeader::Credentials {
                username: "".into()
            }
        );
        // Valid Base64 of bytes that are not UTF-8.
        assert_eq!(parse(&headers("Basic //79")), BasicHeader::Malformed);
    }

    #[tokio::test]
    async fn malformed_has_the_reason_phrase_and_html_page() {
        let resp = malformed();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            resp.extensions()
                .get::<hyper::ext::ReasonPhrase>()
                .map(|r| r.as_bytes().to_vec()),
            Some(MALFORMED.as_bytes().to_vec())
        );
        assert!(resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html"));
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 1 << 16).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains(MALFORMED));
    }

    #[tokio::test]
    async fn too_many_has_retry_after_and_html_page() {
        let resp = too_many(30);
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(resp.headers()[header::RETRY_AFTER], "30");
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 1 << 16).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains(TOO_MANY));
    }

    #[test]
    fn fourth_failure_blocks_for_30s_then_doubles() {
        let mut t = Throttle::default();
        let t0 = Instant::now();
        for _ in 0..3 {
            assert_eq!(t.failure("a", t0), None);
        }
        assert_eq!(t.blocked("a", t0), None);
        assert_eq!(t.failure("a", t0), Some(30));
        assert_eq!(t.blocked("a", t0), Some(30));
        assert_eq!(t.blocked("a", t0 + Duration::from_millis(10_500)), Some(20));
        assert_eq!(t.blocked("a", t0 + Duration::from_millis(29_999)), Some(1));
        assert_eq!(t.blocked("b", t0), None, "other usernames unaffected");
        let after = t0 + Duration::from_secs(31);
        assert_eq!(t.blocked("a", after), None);
        assert_eq!(t.failure("a", after), Some(60));
        let after = after + Duration::from_secs(61);
        assert_eq!(t.failure("a", after), Some(120));
    }

    #[test]
    fn block_is_capped_at_900s() {
        let mut t = Throttle::default();
        let mut now = Instant::now();
        let mut last = None;
        for _ in 0..40 {
            if let Some(s) = t.failure("a", now) {
                last = Some(s);
                now += Duration::from_secs(s + 1);
            }
        }
        assert_eq!(last, Some(900));
    }

    #[test]
    fn success_resets_the_count() {
        let mut t = Throttle::default();
        let now = Instant::now();
        for _ in 0..3 {
            t.failure("c", now);
        }
        t.success("c");
        assert!(t.is_empty());
        for _ in 0..3 {
            assert_eq!(t.failure("c", now), None);
        }
        assert_eq!(t.failure("c", now), Some(30));
    }

    #[test]
    fn tracked_keys_are_capped() {
        let mut t = Throttle::default();
        let now = Instant::now();
        for _ in 0..4 {
            t.failure("blocked", now);
        }
        for i in 0..MAX_KEYS + 50 {
            t.failure(&format!("u{i}"), now + Duration::from_millis(i as u64));
        }
        assert!(t.len() <= MAX_KEYS);
        assert!(
            t.blocked("blocked", now).is_some(),
            "blocked entries survive"
        );
    }

    #[test]
    fn global_helpers_round_trip() {
        let u = "nexus-basic-global-test-user";
        record_success(u);
        for _ in 0..3 {
            assert_eq!(record_failure(u), None);
        }
        assert_eq!(record_failure(u), Some(30));
        assert!(blocked(u).is_some());
        record_success(u);
        assert_eq!(blocked(u), None);
    }
}
