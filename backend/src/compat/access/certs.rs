//! Plan task 7.2 (REQ-ACCESS-051, REQ-ACCESS-132): the Access certificates.
//!
//! - `GET /access/api/v1/cert/root`: the token-signing root certificate,
//!   `text/plain` base64 DER on one line (`MII...`).
//! - `GET /access/api/v1/cert/ca`: the Access CA certificate, same shape.
//! - `DELETE /access/api/v1/cert/trusted/{fileName}`: admin only. The fork
//!   has no trusted-issuer store (the lists of 7.1 are empty), so every file
//!   is unknown: `404` "Cannot find certificate".
//!
//! Both certificates are self-signed CAs created on first use and kept in
//! `system_settings` under [`SETTING_KEY`]: the DER as base64 and the private
//! key AES-GCM encrypted with the instance secret key
//! (`webhook_secret_crypto::encrypt_bytes`). Without an encryption key the
//! private key is not stored at all, so a key never lands in the database
//! in clear. Racing first callers converge on one row (`ON CONFLICT DO
//! NOTHING`, then read back). Reading a certificate needs an authenticated
//! caller; nothing here is on the anonymous table.

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get},
    Router,
};
use base64::Engine;
use chrono::Datelike;
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::AccessError;

use super::common::require_admin;
use super::system::SERVICE_ID;

/// The `system_settings` key of the generated certificates.
pub const SETTING_KEY: &str = "compat.access.root_ca";

/// The message of a trusted-certificate delete of an unknown file.
pub const CANNOT_FIND: &str = "Cannot find certificate";

/// Validity of a generated certificate, in years.
const VALID_YEARS: i32 = 10;

/// Which of the two certificates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Root,
    Ca,
}

impl Which {
    fn field(self) -> &'static str {
        match self {
            Which::Root => "root",
            Which::Ca => "ca",
        }
    }

    fn common_name(self) -> String {
        match self {
            Which::Root => format!("{SERVICE_ID} root"),
            Which::Ca => format!("{SERVICE_ID} ca"),
        }
    }
}

/// The routes of plan task 7.2 (certificates).
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/access/api/v1/cert/root", get(root))
        .route("/access/api/v1/cert/ca", get(ca))
        .route(
            "/access/api/v1/cert/trusted/{file_name}",
            delete(delete_trusted),
        )
}

/// A freshly generated self-signed CA: `(der, private key DER)`.
pub fn generate(
    which: Which,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let mut params =
        rcgen::CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, which.common_name());
    params
        .distinguished_name
        .push(rcgen::DnType::OrganizationName, "artifact-keeper");
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
    ];
    // Month/day from `now`; Feb 29 is clamped so the end date always exists.
    let (m, d) = (now.month() as u8, (now.day() as u8).min(28));
    params.not_before = rcgen::date_time_ymd(now.year(), m, d);
    params.not_after = rcgen::date_time_ymd(now.year() + VALID_YEARS, m, d);
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
    Ok((cert.der().to_vec(), key.serialize_der()))
}

/// The stored entry of one certificate.
pub fn entry(der: &[u8], key_der: &[u8], seal: impl Fn(&[u8]) -> Option<Vec<u8>>) -> Value {
    let b64 = base64::engine::general_purpose::STANDARD;
    json!({
        "der": b64.encode(der),
        "key": seal(key_der).map(|k| b64.encode(k)),
    })
}

/// The base64 DER of `which` in a stored document, if it is there.
pub fn stored_der(doc: &Value, which: Which) -> Option<String> {
    doc.get(which.field())?
        .get("der")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn seal(key: &[u8]) -> Option<Vec<u8>> {
    crate::services::webhook_secret_crypto::encrypt_bytes(key).ok()
}

fn internal(e: impl std::fmt::Display) -> AccessError {
    AccessError::internal(e)
}

async fn read_doc(db: &StorePool) -> Result<Option<Value>, AccessError> {
    arsenal_store::query_scalar::<_, Value>("SELECT value FROM system_settings WHERE key = $1")
        .bind(SETTING_KEY)
        .fetch_optional(db)
        .await
        .map_err(internal)
}

/// The certificate document, created on first use.
pub async fn certificates(db: &StorePool) -> Result<Value, AccessError> {
    if let Some(doc) = read_doc(db).await? {
        if stored_der(&doc, Which::Root).is_some() && stored_der(&doc, Which::Ca).is_some() {
            return Ok(doc);
        }
    }
    let now = chrono::Utc::now();
    let mut doc = json!({});
    for which in [Which::Root, Which::Ca] {
        let (der, key) = generate(which, now).map_err(internal)?;
        doc[which.field()] = entry(&der, &key, seal);
    }
    // A broken (partial) row is replaced; a complete row written by a racing
    // caller in the meantime wins.
    arsenal_store::query(
        "INSERT INTO system_settings (key, value) VALUES ($1, $2) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW() \
         WHERE NOT (system_settings.value ? 'root' AND system_settings.value ? 'ca')",
    )
    .bind(SETTING_KEY)
    .bind(&doc)
    .execute(db)
    .await
    .map_err(internal)?;
    read_doc(db)
        .await?
        .ok_or_else(|| internal("certificate document vanished"))
}

async fn serve(db: &StorePool, which: Which) -> Result<Response, AccessError> {
    let doc = certificates(db).await?;
    let der = stored_der(&doc, which).ok_or_else(|| internal("certificate missing"))?;
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        der,
    )
        .into_response())
}

async fn root(
    State(state): State<SharedState>,
    _user: CompatUser,
) -> Result<Response, AccessError> {
    serve(&state.db, Which::Root).await
}

async fn ca(State(state): State<SharedState>, _user: CompatUser) -> Result<Response, AccessError> {
    serve(&state.db, Which::Ca).await
}

async fn delete_trusted(
    CompatUser(user): CompatUser,
    Path(_file_name): Path<String>,
) -> Result<StatusCode, AccessError> {
    require_admin(&user)?;
    Err(AccessError::new(StatusCode::NOT_FOUND, CANNOT_FIND))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_certificates_are_ca_der_and_distinct() {
        let now = chrono::Utc::now();
        let (root, key) = generate(Which::Root, now).unwrap();
        let (ca, _) = generate(Which::Ca, now).unwrap();
        assert_ne!(root, ca);
        assert!(!key.is_empty());
        let e = entry(&root, &key, |_| None);
        let b64 = e["der"].as_str().unwrap();
        assert!(b64.starts_with("MII"), "{b64}");
        assert!(!b64.contains('\n'));
        assert!(e["key"].is_null());
        use x509_cert::der::Decode;
        let parsed = x509_cert::Certificate::from_der(&root).unwrap();
        let subject = parsed.tbs_certificate.subject.to_string();
        assert!(subject.contains("jfac@artifact-keeper root"), "{subject}");
    }

    #[test]
    fn generation_survives_a_leap_day() {
        let leap = chrono::DateTime::parse_from_rfc3339("2028-02-29T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert!(generate(Which::Ca, leap).is_ok());
    }

    #[test]
    fn key_is_stored_only_sealed() {
        let e = entry(b"der", b"secret-key", |k| {
            Some(k.iter().map(|b| b ^ 0xff).collect())
        });
        let stored = e["key"].as_str().unwrap();
        let raw = base64::engine::general_purpose::STANDARD.encode(b"secret-key");
        assert_ne!(stored, raw);
    }

    #[test]
    fn stored_der_needs_a_non_empty_entry() {
        let doc = json!({"root": {"der": "MIIx"}, "ca": {"der": ""}});
        assert_eq!(stored_der(&doc, Which::Root).as_deref(), Some("MIIx"));
        assert_eq!(stored_der(&doc, Which::Ca), None);
        assert_eq!(stored_der(&json!({}), Which::Root), None);
    }
}
