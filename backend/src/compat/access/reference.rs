//! The 64-character reference token of `include_reference_token`
//! (REQ-ACCESS-031).
//!
//! A reference token *is* the native API token minted beside the JWT
//! (`access_tokens::mint_reference`), spelled the way clients expect it:
//! `cmVmd` + the native token's 40 hex digits (without its `_`) + 19 hex
//! digits of a SHA-256 checksum over the native token. That is 64 characters
//! and starts with `cmVmd`, as the original's base64 `reftkn:...` does.
//!
//! Nothing is stored: the compat auth layer turns a reference token back into
//! the native token ([`decode`]) before the unchanged native validation, so
//! revocation, expiry, scope ceiling and repository allow-list are the native
//! token's. The checksum only makes the spelling canonical (one native token,
//! one reference token); the secret is the native token's 128 random bits.
//!
//! [`rewrite_headers`], the outermost compat layer, applies that to the
//! carriers the original accepts before any authentication runs, so the compat
//! middleware and the native middleware behind repository content see the
//! same native credential: the `Authorization` token (any scheme) or Basic
//! password, `X-API-Key`, and `X-JFrog-Art-Api`, which becomes `X-API-Key`
//! when the request carries no other header credential.

use axum::{
    extract::Request,
    http::{header, HeaderMap, HeaderValue},
    middleware::Next,
    response::Response,
};
use base64::Engine as _;
use sha2::{Digest, Sha256};

/// The fixed start of every reference token.
pub const PREFIX: &str = "cmVmd";
/// The length of a reference token.
pub const LEN: usize = 64;
const CHECK_LEN: usize = LEN - PREFIX.len() - 40;
/// Artifactory's API-key header.
pub const ART_API_HEADER: &str = "x-jfrog-art-api";
const X_API_KEY: &str = "x-api-key";

fn checksum(native: &str) -> String {
    let digest = Sha256::digest(format!("ak-compat-reference:{native}").as_bytes());
    hex::encode(digest)[..CHECK_LEN].to_string()
}

fn is_native_shape(native: &str) -> bool {
    let b = native.as_bytes();
    b.len() == 41
        && b[8] == b'_'
        && b[..8].iter().all(u8::is_ascii_hexdigit)
        && b[9..].iter().all(u8::is_ascii_hexdigit)
}

/// The reference spelling of a native API token, or `None` when `native` is
/// not one (`<8 hex>_<32 hex>`).
pub fn encode(native: &str) -> Option<String> {
    if !is_native_shape(native) {
        return None;
    }
    let token = format!(
        "{PREFIX}{}{}{}",
        &native[..8],
        &native[9..],
        checksum(native)
    );
    debug_assert_eq!(token.len(), LEN);
    Some(token)
}

/// The native API token a reference token stands for; `None` for anything
/// that is not exactly a reference token (wrong length, prefix, alphabet or
/// checksum).
pub fn decode(reference: &str) -> Option<String> {
    if reference.len() != LEN {
        return None;
    }
    let body = reference.strip_prefix(PREFIX)?;
    if !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let native = format!("{}_{}", &body[..8], &body[8..40]);
    (checksum(&native) == body[40..]).then_some(native)
}

/// `secret`, or the native token when it is a reference token.
pub fn native_or_self(secret: &str) -> String {
    decode(secret).unwrap_or_else(|| secret.to_string())
}

/// Middleware: [`rewrite`] the request's credential headers.
pub async fn rewrite_headers(mut request: Request, next: Next) -> Response {
    rewrite(request.headers_mut());
    next.run(request).await
}

/// Replace a reference token in the credential headers by the native token
/// it encodes, and supply `X-JFrog-Art-Api` as `X-API-Key` when no other
/// header credential is present.
///
/// Only ever swaps a reference token for the native token it encodes (same
/// principal, same ceiling) or adds a credential where the request had no
/// header credential at all; it never removes or replaces any other value.
pub fn rewrite(headers: &mut HeaderMap) {
    if let Some(value) = header_str(headers, header::AUTHORIZATION.as_str()) {
        if let Some(native) = authorization(&value) {
            set(headers, header::AUTHORIZATION.as_str(), &native);
        }
    }
    if let Some(value) = header_str(headers, X_API_KEY) {
        if let Some(native) = decode(value.trim()) {
            set(headers, X_API_KEY, &native);
        }
    }
    if headers.contains_key(header::AUTHORIZATION) || headers.contains_key(X_API_KEY) {
        return;
    }
    if let Some(value) = header_str(headers, ART_API_HEADER) {
        let value = value.trim();
        if !value.is_empty() {
            set(headers, X_API_KEY, &native_or_self(value));
        }
    }
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name)?.to_str().ok().map(str::to_string)
}

fn set(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        headers.insert(name, value);
    }
}

/// The `Authorization` value with its reference token (token schemes,
/// scheme-less value, or Basic password) replaced, or `None` to keep it.
fn authorization(value: &str) -> Option<String> {
    let (scheme, rest) = match value.split_once(' ') {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, value),
    };
    match scheme {
        None => decode(rest),
        Some(s) if s.eq_ignore_ascii_case("basic") => {
            let raw = base64::engine::general_purpose::STANDARD
                .decode(rest.trim())
                .ok()?;
            let raw = String::from_utf8(raw).ok()?;
            let (user, password) = raw.split_once(':')?;
            let native = decode(password)?;
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{native}"));
            Some(format!("{s} {encoded}"))
        }
        Some(s) => decode(rest.trim()).map(|native| format!("{s} {native}")),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const NATIVE: &str = "0123abcd_00112233445566778899aabbccddeeff";

    #[test]
    fn encode_is_64_chars_with_the_prefix_and_round_trips() {
        let r = encode(NATIVE).unwrap();
        assert_eq!(r.len(), 64);
        assert!(r.starts_with("cmVmd"));
        assert_eq!(decode(&r).as_deref(), Some(NATIVE));
        assert_eq!(native_or_self(&r), NATIVE);
        assert_eq!(native_or_self(NATIVE), NATIVE);
    }

    #[test]
    fn encode_refuses_non_native_values() {
        assert_eq!(encode("short"), None);
        assert_eq!(encode("0123abcd-00112233445566778899aabbccddeeff"), None);
        assert_eq!(encode("0123abcg_00112233445566778899aabbccddeeff"), None);
    }

    fn flip(s: &str, i: usize) -> String {
        let mut b = s.as_bytes().to_vec();
        b[i] = if b[i] == b'0' { b'1' } else { b'0' };
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn decode_refuses_anything_but_the_canonical_spelling() {
        let r = encode(NATIVE).unwrap();
        assert_eq!(decode(&flip(&r, 63)), None, "checksum flip");
        assert_eq!(decode(&flip(&r, 20)), None, "secret flip");
        assert_eq!(decode(&format!("xmVmd{}", &r[5..])), None);
        assert_eq!(decode(&r[..63]), None);
        assert_eq!(decode(&format!("{}g", &r[..63])), None);
        assert_eq!(decode(NATIVE), None);
        assert_eq!(decode(""), None);
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    fn get<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
        h.get(k).map(|v| v.to_str().unwrap())
    }

    #[test]
    fn rewrites_token_schemes_and_scheme_less_values() {
        let r = encode(NATIVE).unwrap();
        for scheme in ["Bearer", "Token", "ApiKey"] {
            let mut h = headers(&[("authorization", &format!("{scheme} {r}"))]);
            rewrite(&mut h);
            let want = format!("{scheme} {NATIVE}");
            assert_eq!(get(&h, "authorization"), Some(want.as_str()));
        }
        let mut h = headers(&[("authorization", &r)]);
        rewrite(&mut h);
        assert_eq!(get(&h, "authorization"), Some(NATIVE));
        let mut h = headers(&[("x-api-key", &r)]);
        rewrite(&mut h);
        assert_eq!(get(&h, "x-api-key"), Some(NATIVE));
    }

    #[test]
    fn rewrites_the_basic_password_keeping_the_user() {
        let r = encode(NATIVE).unwrap();
        let b64 = |s: String| base64::engine::general_purpose::STANDARD.encode(s);
        let mut h = headers(&[(
            "authorization",
            &format!("Basic {}", b64(format!("alice:{r}"))),
        )]);
        rewrite(&mut h);
        let want = format!("Basic {}", b64(format!("alice:{NATIVE}")));
        assert_eq!(get(&h, "authorization"), Some(want.as_str()));
    }

    #[test]
    fn leaves_other_credentials_alone() {
        let basic = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("alice:password")
        );
        for value in [
            format!("Bearer {NATIVE}"),
            "Bearer a.b.c".to_string(),
            basic,
            "Basic %%%".to_string(),
            NATIVE.to_string(),
        ] {
            let mut h = headers(&[("authorization", &value), ("x-api-key", NATIVE)]);
            rewrite(&mut h);
            assert_eq!(get(&h, "authorization"), Some(value.as_str()));
            assert_eq!(get(&h, "x-api-key"), Some(NATIVE));
        }
        let mut h = HeaderMap::new();
        rewrite(&mut h);
        assert!(h.is_empty());
    }

    #[test]
    fn art_api_header_is_an_api_key_only_without_another_credential() {
        let r = encode(NATIVE).unwrap();
        let mut h = headers(&[(ART_API_HEADER, &r)]);
        rewrite(&mut h);
        assert_eq!(get(&h, "x-api-key"), Some(NATIVE));
        let mut h = headers(&[(ART_API_HEADER, NATIVE)]);
        rewrite(&mut h);
        assert_eq!(get(&h, "x-api-key"), Some(NATIVE));
        let mut h = headers(&[(ART_API_HEADER, "  ")]);
        rewrite(&mut h);
        assert_eq!(get(&h, "x-api-key"), None);
        // An Authorization credential wins; the header is not read.
        let mut h = headers(&[(ART_API_HEADER, &r), ("authorization", "Bearer a.b.c")]);
        rewrite(&mut h);
        assert_eq!(get(&h, "x-api-key"), None);
        assert_eq!(get(&h, "authorization"), Some("Bearer a.b.c"));
    }
}
