//! Signed download URLs (REQ-LATER-MISC-001).
//!
//! `POST /artifactory/api/signed/url` with `{repo_path, valid_for_secs}`
//! answers `201` with the bare URL `<base>/artifactory/<repo>/<path>?sig=<t>`
//! (the original's `Content-Type` is `application/json` although the body is
//! not a JSON string). The caller needs the manage permission on the
//! repository (native `admin`), else `403` "This operation is only allowed
//! for users with manage permissions". The path itself is not checked.
//!
//! The token is `base64url(payload) "." base64url(HMAC-SHA256)` keyed by the
//! server secret; the payload names the exact `<repo>/<path>`, the expiry and
//! the minting user. Hook H3 in `compat/content/mod.rs::content()` calls
//! [`admit`]: a valid `sig` on a GET/HEAD of exactly that path is forwarded
//! as the minting user (a short-lived native access token); anything else
//! carrying `sig` answers `403` "Authentication of signed URL failed: ...".

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::{may_access_repo, CompatAuthState, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::platform::dashboard::{signed_url_refusal, SIGNED_URL_NO_PATH};
use crate::models::user::User;

/// Refusal for a caller without the manage permission.
pub const NOT_MANAGER: &str = "This operation is only allowed for users with manage permissions";
/// Prefix of every refused signed download.
pub const AUTH_FAILED: &str = "Authentication of signed URL failed:";
/// The original's default validity (one day).
pub const DEFAULT_VALID_FOR_SECS: i64 = 86_400;
/// HMAC domain separation from the other uses of the server secret.
const DOMAIN: &[u8] = b"compat-later-signed-url-v1\0";

pub fn routes() -> Router<SharedState> {
    Router::new().route("/artifactory/api/signed/url", post(mint_handler))
}

/// What a signed URL grants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// `<repo>/<path>`, decoded, without a leading slash.
    pub p: String,
    /// Expiry, unix seconds.
    pub e: i64,
    /// The minting user.
    pub u: Uuid,
}

/// Why a signature is refused (the text after [`AUTH_FAILED`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Malformed,
    BadSignature,
    Expired,
    WrongPath,
    UnknownUser,
}

impl Refusal {
    pub fn message(&self) -> String {
        let why = match self {
            Self::Malformed => "malformed signature",
            Self::BadSignature => "invalid signature",
            Self::Expired => "signed URL has expired",
            Self::WrongPath => "signature does not match the requested path",
            Self::UnknownUser => "the signing user no longer exists",
        };
        format!("{AUTH_FAILED} {why}")
    }
}

fn mac(secret: &str, payload: &str) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(DOMAIN);
    mac.update(payload.as_bytes());
    mac
}

/// The `sig` value for `claims`.
pub fn sign(secret: &str, claims: &Claims) -> String {
    let json = serde_json::to_vec(claims).expect("claims serialize");
    let payload = URL_SAFE_NO_PAD.encode(json);
    let tag = URL_SAFE_NO_PAD.encode(mac(secret, &payload).finalize().into_bytes());
    format!("{payload}.{tag}")
}

/// The claims of `sig` when it is authentic, unexpired at `now` and names
/// `repo_path`.
pub fn verify(secret: &str, sig: &str, repo_path: &str, now: i64) -> Result<Claims, Refusal> {
    let (payload, tag) = sig.split_once('.').ok_or(Refusal::Malformed)?;
    let tag = URL_SAFE_NO_PAD
        .decode(tag)
        .map_err(|_| Refusal::BadSignature)?;
    mac(secret, payload)
        .verify_slice(&tag)
        .map_err(|_| Refusal::BadSignature)?;
    let claims: Claims = URL_SAFE_NO_PAD
        .decode(payload)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or(Refusal::Malformed)?;
    if claims.e < now {
        return Err(Refusal::Expired);
    }
    if claims.p.trim_matches('/') != repo_path.trim_matches('/') {
        return Err(Refusal::WrongPath);
    }
    Ok(claims)
}

/// The `sig` query parameter and the query without it.
pub fn split_sig(query: Option<&str>) -> Option<(String, Option<String>)> {
    let query = query?;
    let mut sig = None;
    let mut rest = Vec::new();
    for pair in query.split('&') {
        match pair.strip_prefix("sig=") {
            Some(v) if sig.is_none() => {
                sig = Some(
                    urlencoding::decode(v)
                        .map(|s| s.into_owned())
                        .unwrap_or_else(|_| v.to_string()),
                )
            }
            _ if pair.is_empty() => {}
            _ => rest.push(pair),
        }
    }
    let rest = (!rest.is_empty()).then(|| rest.join("&"));
    sig.map(|s| (s, rest))
}

#[derive(Debug, Default, Deserialize)]
struct MintRequest {
    repo_path: Option<String>,
    valid_for_secs: Option<i64>,
}

/// `(repo key, path)` of a `repo_path`; `None` without a repository key.
pub fn split_repo_path(repo_path: &str) -> Option<(&str, &str)> {
    let p = repo_path.trim_start_matches('/');
    let (key, path) = p.split_once('/').unwrap_or((p, ""));
    (!key.is_empty()).then_some((key, path))
}

async fn mint_handler(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let base = format!(
        "{}/artifactory",
        crate::api::extractors::request_base_url_from_request(&headers, Some(&uri))
            .trim_end_matches('/')
    );
    let req = serde_json::from_slice::<MintRequest>(&body).unwrap_or_default();
    let repo_path = req
        .repo_path
        .as_deref()
        .map(|p| p.trim_start_matches('/').to_string())
        .unwrap_or_default();
    let repo_id: Option<Uuid> = match split_repo_path(&repo_path) {
        Some((key, _)) => arsenal_store::query_scalar(
            "SELECT id FROM repositories WHERE key = $1 AND key NOT LIKE '~deleting~%'",
        )
        .bind(key)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten(),
        None => None,
    };
    let manager = match repo_id {
        Some(id) => may_access_repo(&state, &user, id, "admin")
            .await
            .unwrap_or(false),
        None => crate::compat::auth::is_unscoped_admin(&user),
    };
    if !manager {
        return ArtifactoryError::forbidden(NOT_MANAGER).into_response();
    }
    // REQ-PLATFORM-058 (the platform wave's route, replaced by this one at
    // the R.2 merge): validity above the maximum and an empty path are 400.
    if let Some(message) = signed_url_refusal(&body) {
        return ArtifactoryError::bad_request(message).into_response();
    }
    if split_repo_path(&repo_path).is_none() {
        return ArtifactoryError::bad_request(SIGNED_URL_NO_PATH).into_response();
    }
    let valid = req
        .valid_for_secs
        .filter(|s| *s > 0)
        .unwrap_or(DEFAULT_VALID_FOR_SECS);
    let claims = Claims {
        p: repo_path.clone(),
        e: chrono::Utc::now().timestamp().saturating_add(valid),
        u: user.user_id,
    };
    let sig = sign(&state.config.jwt_secret, &claims);
    let url = format!("{base}/{}?sig={sig}", encode_path(&repo_path));
    (
        StatusCode::CREATED,
        [(header::CONTENT_TYPE, "application/json")],
        url,
    )
        .into_response()
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn refuse(r: Refusal) -> Response {
    ArtifactoryError::forbidden(r.message()).into_response()
}

/// Hook H3: a content request carrying `sig`. `None` when there is no `sig`
/// (the request goes on untouched); otherwise the request is rewritten to
/// run as the signing user (`None`), or the `403` refusal is returned.
pub async fn admit(
    state: &SharedState,
    auth: &CompatAuthState,
    request: &mut Request,
    repo_path: &str,
) -> Option<Response> {
    let (sig, rest) = split_sig(request.uri().query())?;
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return Some(refuse(Refusal::WrongPath));
    }
    let now = chrono::Utc::now().timestamp();
    let claims = match verify(&state.config.jwt_secret, &sig, repo_path, now) {
        Ok(c) => c,
        Err(r) => return Some(refuse(r)),
    };
    let user: Option<User> =
        arsenal_store::query_as("SELECT * FROM users WHERE id = $1 AND is_active")
            .bind(claims.u)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some(user) = user else {
        return Some(refuse(Refusal::UnknownUser));
    };
    let token = match auth
        .auth_service
        .generate_access_token_capped(&user, None, None, None)
    {
        Ok(t) => t.access_token,
        Err(e) => {
            tracing::warn!(error = %e, "signed url: minting a native token failed");
            return Some(refuse(Refusal::UnknownUser));
        }
    };
    let Ok(value) = HeaderValue::from_str(&format!("Bearer {token}")) else {
        return Some(refuse(Refusal::Malformed));
    };
    request.headers_mut().insert(header::AUTHORIZATION, value);
    let path = request.uri().path().to_string();
    let pq = match rest {
        Some(q) => format!("{path}?{q}"),
        None => path,
    };
    if let Ok(uri) = pq.parse::<Uri>() {
        *request.uri_mut() = uri;
    }
    None
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "test-secret-key-that-is-at-least-32-bytes";

    fn claims(p: &str, e: i64) -> Claims {
        Claims {
            p: p.into(),
            e,
            u: Uuid::nil(),
        }
    }

    #[test]
    fn mint_then_verify_round_trips() {
        let c = claims("r/d/f.txt", 2_000);
        let sig = sign(SECRET, &c);
        assert!(sig.contains('.'));
        assert!(sig
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_.".contains(ch)));
        assert_eq!(verify(SECRET, &sig, "r/d/f.txt", 1_000), Ok(c.clone()));
        assert_eq!(verify(SECRET, &sig, "/r/d/f.txt", 1_000), Ok(c));
    }

    #[test]
    fn tampered_signatures_are_refused() {
        let sig = sign(SECRET, &claims("r/d/f.txt", 2_000));
        assert_eq!(
            verify(SECRET, &format!("{sig}x"), "r/d/f.txt", 1_000),
            Err(Refusal::BadSignature)
        );
        assert_eq!(
            verify("another-secret", &sig, "r/d/f.txt", 1_000),
            Err(Refusal::BadSignature)
        );
        assert_eq!(
            verify(SECRET, "no-dot", "r/d/f.txt", 1_000),
            Err(Refusal::Malformed)
        );
        // A forged payload under the original tag.
        let (_, tag) = sig.split_once('.').unwrap();
        let forged = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims("r/x", 9_999)).unwrap());
        assert_eq!(
            verify(SECRET, &format!("{forged}.{tag}"), "r/x", 1_000),
            Err(Refusal::BadSignature)
        );
    }

    #[test]
    fn expiry_and_path_bind() {
        let sig = sign(SECRET, &claims("r/d/f.txt", 2_000));
        assert_eq!(
            verify(SECRET, &sig, "r/d/f.txt", 2_001),
            Err(Refusal::Expired)
        );
        assert_eq!(
            verify(SECRET, &sig, "r/d/g.txt", 1_000),
            Err(Refusal::WrongPath)
        );
    }

    #[test]
    fn refusal_messages_carry_the_original_prefix() {
        for r in [
            Refusal::Malformed,
            Refusal::BadSignature,
            Refusal::Expired,
            Refusal::WrongPath,
            Refusal::UnknownUser,
        ] {
            assert!(r.message().starts_with(AUTH_FAILED));
        }
    }

    #[test]
    fn sig_is_split_off_the_query() {
        assert_eq!(split_sig(None), None);
        assert_eq!(split_sig(Some("a=1")), None);
        assert_eq!(split_sig(Some("sig=abc")), Some(("abc".into(), None)));
        assert_eq!(
            split_sig(Some("a=1&sig=a%2Eb&b=2")),
            Some(("a.b".into(), Some("a=1&b=2".into())))
        );
    }

    #[test]
    fn repo_path_splits_on_the_first_slash() {
        assert_eq!(split_repo_path("r/d/f.txt"), Some(("r", "d/f.txt")));
        assert_eq!(split_repo_path("/r"), Some(("r", "")));
        assert_eq!(split_repo_path(""), None);
        assert_eq!(encode_path("r/a b/c"), "r/a%20b/c");
    }

    /// The platform maximum applies on the mint route itself: a validity
    /// above it is `400`, so no URL outlives it (URLs cannot be revoked short
    /// of rotating `JWT_SECRET`).
    #[tokio::test]
    async fn mint_refuses_a_validity_above_the_maximum() {
        use crate::api::middleware::auth::AuthExtension;
        use crate::compat::platform::dashboard::MAX_VALID_FOR_SECS;
        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Admin,
            ..Default::default()
        };
        // "/" names no repository, so the handler never asks the database.
        let body = serde_json::json!({"repo_path": "/", "valid_for_secs": MAX_VALID_FOR_SECS + 1});
        let resp = mint_handler(
            State(crate::compat::tests::test_state()),
            CompatUser(admin),
            HeaderMap::new(),
            Uri::from_static("/artifactory/api/signed/url"),
            Bytes::from(body.to_string()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        #[allow(clippy::disallowed_methods)] // test: tiny bounded body
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("maximum validity"));
    }

    #[tokio::test]
    async fn mint_route_is_registered() {
        // axum panics on a duplicate or malformed route at construction.
        let _ = routes();
    }
}
