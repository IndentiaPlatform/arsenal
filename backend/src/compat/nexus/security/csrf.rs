//! Anti cross-site request forgery guard (REQ-NEXUS-SECURITY-043, 044).
//!
//! Two checks, both on unsafe methods only and both answered with the same
//! `401 text/plain` `Anti cross-site request forgery token mismatch` before
//! any handler runs:
//!
//! - **`Sec-Fetch-Site`** (044): a value other than `same-origin` or `none`
//!   is refused whoever the caller is (Basic, anonymous, or a session with
//!   matching tokens). An absent header passes: non-browser clients never
//!   send it.
//! - **Double submit** (043): a request authenticated by the `NXSESSIONID`
//!   cookie must carry an `NX-ANTI-CSRF-TOKEN` header equal to the
//!   `NX-ANTI-CSRF-TOKEN` cookie. Requests authenticated by an
//!   `Authorization` credential are exempt.
//!
//! Both are pure functions over the method and headers; the auth middleware
//! calls them ([`super::super::auth::nexus_auth_middleware`]).

use axum::{
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
};

use crate::compat::nexus::error::NexusError;

/// Header and cookie name of the double-submit token.
pub const TOKEN_NAME: &str = "NX-ANTI-CSRF-TOKEN";
/// The exact refusal body.
pub const MISMATCH: &str = "Anti cross-site request forgery token mismatch";

/// Whether `method` can change state (everything but the safe methods).
pub fn is_unsafe(method: &Method) -> bool {
    !matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    )
}

/// SECURITY-044: whether the request's `Sec-Fetch-Site` refuses it.
pub fn sec_fetch_site_refused(method: &Method, headers: &HeaderMap) -> bool {
    if !is_unsafe(method) {
        return false;
    }
    headers.get_all("sec-fetch-site").iter().any(|v| {
        !matches!(
            v.to_str().map(|s| s.trim().to_ascii_lowercase()).as_deref(),
            Ok("same-origin") | Ok("none")
        )
    })
}

/// SECURITY-043: whether a session-authenticated request's tokens mismatch.
/// Missing header, missing cookie, an empty value or differing values all
/// count as a mismatch.
pub fn session_token_mismatch(method: &Method, headers: &HeaderMap) -> bool {
    if !is_unsafe(method) {
        return false;
    }
    let header = headers
        .get(TOKEN_NAME)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let cookie = cookie_value(headers, TOKEN_NAME).filter(|v| !v.is_empty());
    match (header, cookie) {
        (Some(h), Some(c)) => h != c,
        _ => true,
    }
}

/// The first value of cookie `name` across every `Cookie` header.
fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.trim().trim_matches('"'))
}

/// The refusal: 401 `text/plain`, no challenge.
pub fn refused() -> Response {
    NexusError::plain(StatusCode::UNAUTHORIZED, MISMATCH).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn unsafe_methods() {
        for m in [Method::POST, Method::PUT, Method::DELETE, Method::PATCH] {
            assert!(is_unsafe(&m), "{m}");
        }
        for m in [Method::GET, Method::HEAD, Method::OPTIONS, Method::TRACE] {
            assert!(!is_unsafe(&m), "{m}");
        }
    }

    #[test]
    fn sec_fetch_site_values() {
        for v in ["same-site", "cross-site", "ep-other", ""] {
            let h = headers(&[("sec-fetch-site", v)]);
            assert!(sec_fetch_site_refused(&Method::DELETE, &h), "{v:?}");
            assert!(!sec_fetch_site_refused(&Method::GET, &h), "GET {v:?}");
        }
        for v in ["same-origin", "none", "Same-Origin"] {
            let h = headers(&[("sec-fetch-site", v)]);
            assert!(!sec_fetch_site_refused(&Method::POST, &h), "{v:?}");
        }
        assert!(!sec_fetch_site_refused(&Method::PUT, &HeaderMap::new()));
    }

    #[test]
    fn double_submit() {
        let ok = headers(&[
            ("cookie", "NXSESSIONID=x; NX-ANTI-CSRF-TOKEN=ep43"),
            ("nx-anti-csrf-token", "ep43"),
        ]);
        assert!(!session_token_mismatch(&Method::POST, &ok));
        let differ = headers(&[
            ("cookie", "NXSESSIONID=x; NX-ANTI-CSRF-TOKEN=ep43"),
            ("nx-anti-csrf-token", "ep44"),
        ]);
        assert!(session_token_mismatch(&Method::POST, &differ));
        let no_header = headers(&[("cookie", "NXSESSIONID=x; NX-ANTI-CSRF-TOKEN=ep43")]);
        assert!(session_token_mismatch(&Method::DELETE, &no_header));
        let no_cookie = headers(&[("cookie", "NXSESSIONID=x"), ("nx-anti-csrf-token", "ep43")]);
        assert!(session_token_mismatch(&Method::PUT, &no_cookie));
        let empty = headers(&[
            ("cookie", "NX-ANTI-CSRF-TOKEN="),
            ("nx-anti-csrf-token", ""),
        ]);
        assert!(session_token_mismatch(&Method::PUT, &empty));
        // Safe methods are exempt.
        assert!(!session_token_mismatch(&Method::GET, &no_header));
        assert!(!session_token_mismatch(&Method::HEAD, &HeaderMap::new()));
    }

    #[test]
    fn refusal_shape() {
        let r = refused();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert!(r.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/plain"));
        assert!(r.headers().get("www-authenticate").is_none());
    }
}
