//! Service-trust pairing, Artifactory side (plan 11.2;
//! REQ-FEDERATION-006..010).
//!
//! - `POST api/v1/service_trust/pairing/<uc>`: an admin gets a 300-second
//!   pairing token for `federated-repo/r` or `federated-repo/*`.
//! - `PUT .../pairing/<uc>` `{pairing_token}`: exchanging a token this
//!   deployment issued is refused ("Attempt to pair instance with itself"),
//!   a token that is not a JWT too ("Failed to parse token."). Pairing with
//!   another deployment is not supported, so no pairing is ever stored and
//!   `GET .../pairings/<uc>` is always `[]`.
//! - `DELETE .../pairing/<uc>` and `DELETE .../revoke/<uc>`: `200`.
//! - `POST .../pairing/artifactory-cold/<ns>`: `400` "Error creating
//!   pairing token. Cold Storage mode is disabled" (REQ-FEDERATION-025).
//! - Any other use case: `404` "Use case <uc> not found".
//! - Access side (plan 11.3, REQ-FEDERATION-011): `POST
//!   /access/api/v1/service_trust/pairing/<uc>` gives an admin a 300-second
//!   pairing token for `platform-federation` or `mission-control`; any other
//!   use case is an Access `404` "Use case '<uc>' not found".
//! - Token exchange (`POST api/v1/service_trust/exchange`,
//!   `/rtfs/v1/service_trust/exchange`, Access
//!   `/access/api/v1/service_trust/exchange`) refuses every caller: none
//!   holds a pairing or master token.
//!
//! The pairing token is an HS256 JWT signed with a key derived from the JWT
//! secret under its own label, so it never verifies as an access token and
//! the auth middleware cannot accept it as a credential. Stateless: nothing
//! is stored.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::api::SharedState;
use crate::compat::access::common::require_admin;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::AccessError;

/// Lifetime of a pairing token, in seconds.
pub const PAIRING_TTL_SECS: i64 = 300;

/// The use cases this deployment pairs for.
pub const USE_CASES: [&str; 2] = ["federated-repo/r", "federated-repo/*"];

/// The use cases Access pairs for.
pub const ACCESS_USE_CASES: [&str; 2] = ["platform-federation", "mission-control"];

const ST: &str = "/artifactory/api/v1/service_trust";
const ACCESS_ST: &str = "/access/api/v1/service_trust";

/// The service that issues a pairing token: its service-trust prefix, the
/// part of the base URL it lives under, and its subject.
#[derive(Debug, Clone, Copy)]
pub struct Issuer {
    prefix: &'static str,
    base_suffix: &'static str,
    subject: &'static str,
}

/// Artifactory (`/artifactory/api/v1/service_trust`).
pub const ARTIFACTORY: Issuer = Issuer {
    prefix: ST,
    base_suffix: "",
    subject: "jfrt@artifact-keeper",
};

/// Access (`/access/api/v1/service_trust`).
pub const ACCESS: Issuer = Issuer {
    prefix: ACCESS_ST,
    base_suffix: "/access",
    subject: "jfac@artifact-keeper",
};
const KEY_LABEL: &[u8] = b"artifact-keeper compat service-trust pairing v1\0";

pub const SELF_PAIRING: &str = "Error while token pairing. Attempt to pair instance with itself";
pub const UNPARSABLE: &str = "Error while token pairing. Failed to parse token.";
pub const FOREIGN: &str =
    "Error while token pairing. Pairing with another instance is not supported";
pub const REVOKED: &str = "Token was successfully revoked";
pub const PAIRING_DELETED: &str = "Pairing was successfully deleted";
pub const AF_EXCHANGE: &str = "Error while token exchange. Pairing scope not found";
pub const COLD_STORAGE_DISABLED: &str =
    "Error creating pairing token. Cold Storage mode is disabled";
pub const RTFS_EXCHANGE: &str = "Error exchanging token. Failed exchanging master token";

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{ST}/pairings/{{*uc}}"), get(list_pairings))
        .route(
            &format!("{ST}/pairing/{{*uc}}"),
            post(issue).put(exchange_pairing).delete(delete_pairing),
        )
        .route(
            &format!("{ST}/revoke/{{*uc}}"),
            axum::routing::delete(revoke),
        )
        .route(&format!("{ST}/exchange"), post(af_exchange))
        .route("/rtfs/v1/service_trust/exchange", post(rtfs_exchange))
        .route(&format!("{ACCESS_ST}/exchange"), post(access_exchange))
        .route(&format!("{ACCESS_ST}/pairing/{{*uc}}"), post(access_issue))
}

fn message(status: StatusCode, text: impl Into<String>) -> Response {
    (status, Json(json!({ "message": text.into() }))).into_response()
}

/// The use case of a wildcard capture (`federated-repo/r`), or the `404`.
pub fn known_use_case(uc: &str) -> Result<&str, Response> {
    let uc = uc.trim_start_matches('/');
    if USE_CASES.contains(&uc) {
        Ok(uc)
    } else {
        Err(message(
            StatusCode::NOT_FOUND,
            format!("Use case {uc} not found"),
        ))
    }
}

/// The cold-storage use case (`artifactory-cold/<namespace>`), which this
/// deployment refuses: Cold Storage mode is never enabled.
pub fn is_cold_storage(uc: &str) -> bool {
    let uc = uc.trim_start_matches('/');
    uc == "artifactory-cold" || uc.starts_with("artifactory-cold/")
}

/// HMAC key of pairing tokens, separate from the access-token key.
fn pairing_key(secret: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(KEY_LABEL);
    h.update(secret.as_bytes());
    h.finalize().to_vec()
}

/// An Access use case of a wildcard capture, or the Access `404`.
pub fn known_access_use_case(uc: &str) -> Result<&str, AccessError> {
    let uc = uc.trim_start_matches('/');
    if ACCESS_USE_CASES.contains(&uc) {
        Ok(uc)
    } else {
        Err(AccessError::new(
            StatusCode::NOT_FOUND,
            format!("Use case '{uc}' not found"),
        ))
    }
}

/// The claims of an Artifactory pairing token issued at `now` by the
/// platform at `base`.
pub fn pairing_claims(uc: &str, base: &str, now: i64, jti: &str) -> Value {
    issuer_claims(ARTIFACTORY, uc, base, now, jti)
}

/// The claims of a pairing token `issuer` issues at `now` on the platform
/// at `base`.
pub fn issuer_claims(issuer: Issuer, uc: &str, base: &str, now: i64, jti: &str) -> Value {
    let base = base.trim_end_matches('/');
    let ext = json!({
        "base_url": format!("{base}{}", issuer.base_suffix),
        "exchange_url": format!("{base}{}/exchange", issuer.prefix),
        "pairing_url": format!("{base}{}/pairing", issuer.prefix),
        "revocable": true,
    });
    json!({
        "sub": issuer.subject,
        "scp": format!("internal:service-trust/pairing/{uc}:x"),
        "aud": "*@*",
        "iss": issuer.subject,
        "iat": now,
        "exp": now + PAIRING_TTL_SECS,
        "jti": jti,
        "ext": ext.to_string(),
    })
}

/// Sign `claims` as a pairing token.
pub fn sign_pairing(secret: &str, claims: &Value) -> Result<String, jsonwebtoken::errors::Error> {
    jsonwebtoken::encode(
        &Header::new(Algorithm::HS256),
        claims,
        &EncodingKey::from_secret(&pairing_key(secret))?,
    )
}

/// Why a presented pairing token is refused.
pub fn pairing_refusal(secret: &str, token: Option<&str>) -> &'static str {
    let Some(token) = token.filter(|t| t.split('.').count() == 3) else {
        return UNPARSABLE;
    };
    if jsonwebtoken::decode_header(token).is_err() {
        return UNPARSABLE;
    }
    let mut v = Validation::new(Algorithm::HS256);
    v.validate_exp = false;
    v.validate_aud = false;
    v.required_spec_claims.clear();
    // `pairing_key` is a SHA-256 digest, never the empty key jsonwebtoken refuses.
    let Ok(key) = DecodingKey::from_secret(&pairing_key(secret)) else {
        return UNPARSABLE;
    };
    match jsonwebtoken::decode::<Value>(token, &key, &v) {
        Ok(_) => SELF_PAIRING,
        Err(e) if matches!(e.kind(), jsonwebtoken::errors::ErrorKind::InvalidSignature) => FOREIGN,
        Err(_) => UNPARSABLE,
    }
}

fn base_url(headers: &HeaderMap, uri: &Uri) -> String {
    crate::api::extractors::request_base_url_from_request(headers, Some(uri))
        .trim_end_matches('/')
        .to_string()
}

async fn list_pairings(_a: CompatAdmin, Path(uc): Path<String>) -> Response {
    match known_use_case(&uc) {
        Ok(_) => Json(json!([])).into_response(),
        Err(r) => r,
    }
}

async fn issue(
    _a: CompatAdmin,
    State(state): State<SharedState>,
    Path(uc): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if is_cold_storage(&uc) {
        return message(StatusCode::BAD_REQUEST, COLD_STORAGE_DISABLED);
    }
    let uc = match known_use_case(&uc) {
        Ok(uc) => uc,
        Err(r) => return r,
    };
    let claims = pairing_claims(
        uc,
        &base_url(&headers, &uri),
        chrono::Utc::now().timestamp(),
        &uuid::Uuid::new_v4().to_string(),
    );
    match sign_pairing(&state.config.jwt_secret, &claims) {
        Ok(t) => Json(json!({ "pairing_token": t })).into_response(),
        Err(e) => message(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn access_issue(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(uc): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    let uc = known_access_use_case(&uc)?;
    let claims = issuer_claims(
        ACCESS,
        uc,
        &base_url(&headers, &uri),
        chrono::Utc::now().timestamp(),
        &uuid::Uuid::new_v4().to_string(),
    );
    let token = sign_pairing(&state.config.jwt_secret, &claims).map_err(AccessError::internal)?;
    Ok(Json(json!({ "pairing_token": token })))
}

async fn exchange_pairing(
    _a: CompatAdmin,
    State(state): State<SharedState>,
    Path(uc): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(r) = known_use_case(&uc) {
        return r;
    }
    let parsed: Option<Value> = serde_json::from_slice(&body).ok();
    let token = parsed
        .as_ref()
        .and_then(|v| v.get("pairing_token"))
        .and_then(Value::as_str);
    message(
        StatusCode::BAD_REQUEST,
        pairing_refusal(&state.config.jwt_secret, token),
    )
}

async fn delete_pairing(_a: CompatAdmin, Path(uc): Path<String>) -> Response {
    match known_use_case(&uc) {
        Ok(_) => message(StatusCode::OK, PAIRING_DELETED),
        Err(r) => r,
    }
}

async fn revoke(_a: CompatAdmin, Path(uc): Path<String>) -> Response {
    match known_use_case(&uc) {
        Ok(_) => message(StatusCode::OK, REVOKED),
        Err(r) => r,
    }
}

async fn af_exchange(_u: CompatUser) -> Response {
    message(StatusCode::BAD_REQUEST, AF_EXCHANGE)
}

async fn rtfs_exchange(_u: CompatUser) -> Response {
    message(StatusCode::BAD_REQUEST, RTFS_EXCHANGE)
}

async fn access_exchange(_u: CompatUser) -> AccessError {
    AccessError::new(StatusCode::FORBIDDEN, "Forbidden")
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "test-secret-key-that-is-at-least-32-bytes";

    #[test]
    fn cold_storage_use_case_is_recognised() {
        assert!(is_cold_storage("artifactory-cold/ns1"));
        assert!(is_cold_storage("/artifactory-cold/ns1"));
        assert!(is_cold_storage("artifactory-cold"));
        assert!(!is_cold_storage("artifactory-colder/ns1"));
        assert!(!is_cold_storage("federated-repo/r"));
    }

    fn payload(token: &str) -> Value {
        use base64::Engine;
        let part = token.split('.').nth(1).unwrap();
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(part)
            .unwrap();
        serde_json::from_slice(&raw).unwrap()
    }

    #[test]
    fn use_cases() {
        assert_eq!(
            known_use_case("federated-repo/r").unwrap(),
            "federated-repo/r"
        );
        assert_eq!(
            known_use_case("/federated-repo/*").unwrap(),
            "federated-repo/*"
        );
        let r = known_use_case("nope").unwrap_err();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn pairing_token_shape() {
        let c = pairing_claims("federated-repo/r", "http://h:1/", 1000, "j");
        let t = sign_pairing(SECRET, &c).unwrap();
        let p = payload(&t);
        assert_eq!(
            p["scp"],
            "internal:service-trust/pairing/federated-repo/r:x"
        );
        assert_eq!(p["exp"].as_i64().unwrap() - p["iat"].as_i64().unwrap(), 300);
        let ext: Value = serde_json::from_str(p["ext"].as_str().unwrap()).unwrap();
        assert_eq!(ext["base_url"], "http://h:1");
        assert_eq!(
            ext["exchange_url"],
            "http://h:1/artifactory/api/v1/service_trust/exchange"
        );
        assert_eq!(
            ext["pairing_url"],
            "http://h:1/artifactory/api/v1/service_trust/pairing"
        );
        assert_eq!(ext["revocable"], true);
    }

    #[test]
    fn access_use_cases() {
        for uc in ACCESS_USE_CASES {
            assert_eq!(known_access_use_case(uc).unwrap(), uc);
        }
        let e = known_access_use_case("federated-repo/r").unwrap_err();
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(
            e.body()["errors"][0],
            json!({"code":"NOT_FOUND","message":"Use case 'federated-repo/r' not found","detail":null})
        );
    }

    #[test]
    fn access_pairing_token_shape() {
        let c = issuer_claims(ACCESS, "mission-control", "http://h:1/", 1000, "j");
        let t = sign_pairing(SECRET, &c).unwrap();
        let p = payload(&t);
        assert_eq!(p["scp"], "internal:service-trust/pairing/mission-control:x");
        assert_eq!(p["sub"], "jfac@artifact-keeper");
        assert_eq!(p["exp"].as_i64().unwrap() - p["iat"].as_i64().unwrap(), 300);
        let ext: Value = serde_json::from_str(p["ext"].as_str().unwrap()).unwrap();
        assert_eq!(ext["base_url"], "http://h:1/access");
        assert_eq!(
            ext["exchange_url"],
            "http://h:1/access/api/v1/service_trust/exchange"
        );
        assert_eq!(
            ext["pairing_url"],
            "http://h:1/access/api/v1/service_trust/pairing"
        );
        assert_eq!(ext["revocable"], true);
        // Same key as the Artifactory side: exchanging it here is self-pairing.
        assert_eq!(pairing_refusal(SECRET, Some(&t)), SELF_PAIRING);
    }

    #[test]
    fn refusals() {
        let c = pairing_claims("federated-repo/r", "http://h", 1000, "j");
        let own = sign_pairing(SECRET, &c).unwrap();
        assert_eq!(pairing_refusal(SECRET, Some(&own)), SELF_PAIRING);
        let other = sign_pairing("another-secret-of-another-deployment!", &c).unwrap();
        assert_eq!(pairing_refusal(SECRET, Some(&other)), FOREIGN);
        assert_eq!(pairing_refusal(SECRET, Some("not-a-token")), UNPARSABLE);
        assert_eq!(pairing_refusal(SECRET, Some("a.b.c")), UNPARSABLE);
        assert_eq!(pairing_refusal(SECRET, None), UNPARSABLE);
    }

    #[test]
    fn pairing_token_is_not_an_access_token() {
        let c = pairing_claims("federated-repo/r", "http://h", 1000, "j");
        let t = sign_pairing(SECRET, &c).unwrap();
        let mut v = Validation::new(Algorithm::HS256);
        v.validate_exp = false;
        v.validate_aud = false;
        v.required_spec_claims.clear();
        assert!(jsonwebtoken::decode::<Value>(
            &t,
            &DecodingKey::from_secret(SECRET.as_bytes()).unwrap(),
            &v
        )
        .is_err());
    }

    #[tokio::test]
    async fn routes_build_alongside_the_fallbacks() {
        // Route conflicts panic at build time.
        let _ = super::super::routes();
    }
}
