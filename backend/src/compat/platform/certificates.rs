//! Plan task 10.1 (REQ-PLATFORM-013, 014): trusted certificates under
//! `/artifactory/api/system/security/certificates`.
//!
//! - `POST .../certificates/<alias>` with a PEM body holding a certificate
//!   **and** its private key installs (or replaces) the pair under the
//!   alias. A body without a private key, without a certificate or with an
//!   unparsable one answers `400`.
//! - `GET .../certificates` lists `{certificateAlias, issuedTo, issuedBy,
//!   issuedOn, validUntil, fingerprint}`: subject and issuer CN, not-before
//!   and not-after as ISO-8601 UTC, SHA-256 of the DER as upper-case
//!   colon-separated hex.
//! - `DELETE .../certificates/<alias>` removes it; an unknown alias is a
//!   `400` "not found", as on the original.
//!
//! Every route is admin only ([`CompatAdmin`]: anonymous `401`, others
//! `403`). The private key is stored encrypted with the fork's credential
//! key and never returned.
//!
//! **Inert store** (review m17): nothing uses an installed pair yet. The
//! outbound HTTP client does not present it as a client certificate, and the
//! key is not checked against the certificate. Writes are audited.

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use base64::Engine;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::services::{auth_config_service, encryption};

type ApiResult<T> = Result<T, ArtifactoryError>;

const BASE: &str = "/artifactory/api/system/security/certificates";

/// Longest alias accepted.
const MAX_ALIAS: usize = 128;

/// The routes of plan task 10.1.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(BASE, get(list))
        .route(&format!("{BASE}/"), get(list))
        .route(&format!("{BASE}/{{alias}}"), post(install).delete(remove))
}

/// What the list shows of one certificate, extracted on upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertInfo {
    pub issued_to: String,
    pub issued_by: String,
    pub issued_on: DateTime<Utc>,
    pub valid_until: DateTime<Utc>,
    pub fingerprint: String,
}

/// A parsed upload: the certificate (PEM, re-armoured), the private key PEM
/// block as posted and the listed fields.
#[derive(Debug, Clone)]
pub struct Upload {
    pub certificate_pem: String,
    pub key_pem: String,
    pub info: CertInfo,
}

/// One `-----BEGIN <label>-----` .. `-----END <label>-----` block.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PemBlock {
    label: String,
    der: Vec<u8>,
    text: String,
}

/// The PEM blocks of `body`, in order. A block whose base64 does not decode
/// is an error; text outside blocks is ignored (as `openssl` does).
fn pem_blocks(body: &str) -> Result<Vec<PemBlock>, String> {
    let mut blocks = Vec::new();
    let mut current: Option<(String, String, String)> = None;
    for line in body.lines() {
        let t = line.trim();
        if let Some((label, b64, text)) = current.as_mut() {
            if let Some(end) = t
                .strip_prefix("-----END ")
                .and_then(|r| r.strip_suffix("-----"))
            {
                if end != label {
                    return Err(format!("PEM block '{label}' ends as '{end}'"));
                }
                text.push_str(t);
                text.push('\n');
                let der = base64::engine::general_purpose::STANDARD
                    .decode(b64.as_bytes())
                    .map_err(|_| format!("PEM block '{label}' is not valid base64"))?;
                let (label, _, text) = current.take().unwrap_or_default();
                blocks.push(PemBlock { label, der, text });
            } else if !t.contains(':') {
                // RFC 1421 headers (`Proc-Type: ...`) are skipped.
                b64.extend(t.chars().filter(|c| !c.is_whitespace()));
                text.push_str(t);
                text.push('\n');
            } else {
                text.push_str(t);
                text.push('\n');
            }
        } else if let Some(label) = t
            .strip_prefix("-----BEGIN ")
            .and_then(|r| r.strip_suffix("-----"))
        {
            current = Some((label.to_string(), String::new(), format!("{t}\n")));
        }
    }
    if let Some((label, _, _)) = current {
        return Err(format!("PEM block '{label}' is not terminated"));
    }
    Ok(blocks)
}

/// Parse a posted PEM: exactly the first certificate and the first private
/// key are taken; either missing is a `400` message.
pub fn parse_upload(body: &[u8]) -> Result<Upload, String> {
    let text = std::str::from_utf8(body).map_err(|_| "The PEM file is not text".to_string())?;
    let blocks = pem_blocks(text)?;
    let cert = blocks
        .iter()
        .find(|b| b.label == "CERTIFICATE")
        .ok_or_else(|| "The PEM file does not contain a certificate".to_string())?;
    let key = blocks
        .iter()
        .find(|b| b.label.ends_with("PRIVATE KEY"))
        .ok_or_else(|| "The PEM file does not contain a private key".to_string())?;
    // A private key is a DER SEQUENCE (PKCS#1, PKCS#8, SEC1 alike).
    if key.der.first() != Some(&0x30) || key.der.len() < 8 {
        return Err("The private key in the PEM file is not valid".to_string());
    }
    if key.label.starts_with("ENCRYPTED") || key.text.contains("ENCRYPTED") {
        return Err("Encrypted private keys are not supported".to_string());
    }
    let info = cert_info(&cert.der)?;
    key_matches(&cert.der, &key.text)?;
    Ok(Upload {
        certificate_pem: crate::compat::access::saml::to_pem(&cert.der),
        key_pem: key.text.clone(),
        info,
    })
}

/// Whether the private key `key_pem` belongs to the certificate `der`, as
/// the key-pair import checks its pair (tools wave review 2026-12-06,
/// finding 23). An RSA key (PKCS#8 or PKCS#1) must match the certificate's
/// RSA public key; other key types are not compared.
fn key_matches(der: &[u8], key_pem: &str) -> Result<(), String> {
    use rsa::pkcs1::DecodeRsaPrivateKey;
    use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
    use x509_cert::der::{Decode, Encode};
    let pem = key_pem.trim();
    let Ok(private) = rsa::RsaPrivateKey::from_pkcs8_pem(pem)
        .or_else(|_| rsa::RsaPrivateKey::from_pkcs1_pem(pem))
    else {
        return Ok(());
    };
    let mismatch = || "The private key does not match the certificate".to_string();
    let cert = x509_cert::Certificate::from_der(der).map_err(|_| mismatch())?;
    let spki = cert
        .tbs_certificate
        .subject_public_key_info
        .to_der()
        .map_err(|_| mismatch())?;
    let public = rsa::RsaPublicKey::from_public_key_der(&spki).map_err(|_| mismatch())?;
    if rsa::RsaPublicKey::from(&private) == public {
        Ok(())
    } else {
        Err(mismatch())
    }
}

/// The listed fields of a DER certificate.
pub fn cert_info(der: &[u8]) -> Result<CertInfo, String> {
    use x509_cert::der::Decode;
    let cert = x509_cert::Certificate::from_der(der)
        .map_err(|_| "The certificate in the PEM file is not a valid X.509 certificate")?;
    let tbs = &cert.tbs_certificate;
    let time = |t: &x509_cert::time::Time| {
        let secs = t.to_unix_duration().as_secs();
        DateTime::<Utc>::from_timestamp(i64::try_from(secs).unwrap_or(i64::MAX), 0)
            .ok_or_else(|| "The certificate validity is out of range".to_string())
    };
    Ok(CertInfo {
        issued_to: common_name(&tbs.subject),
        issued_by: common_name(&tbs.issuer),
        issued_on: time(&tbs.validity.not_before)?,
        valid_until: time(&tbs.validity.not_after)?,
        fingerprint: fingerprint(der),
    })
}

/// SHA-256 of `der` as upper-case colon-separated hex (`AB:CD:..`).
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// The CN of a name, or the whole name when it has none.
fn common_name(name: &x509_cert::name::Name) -> String {
    use x509_cert::der::{asn1, Decode, Encode};
    const CN: asn1::ObjectIdentifier = asn1::ObjectIdentifier::new_unwrap("2.5.4.3");
    for atv in name.0.iter().flat_map(|rdn| rdn.0.iter()) {
        if atv.oid != CN {
            continue;
        }
        let raw = atv.value.to_der().unwrap_or_default();
        if let Ok(s) = asn1::Utf8StringRef::from_der(&raw) {
            return s.to_string();
        }
        if let Ok(s) = asn1::PrintableStringRef::from_der(&raw) {
            return s.to_string();
        }
        if let Ok(s) = asn1::Ia5StringRef::from_der(&raw) {
            return s.to_string();
        }
    }
    name.to_string()
}

/// An alias is a non-empty name of letters, digits, `.`, `_`, `-`.
pub fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.len() <= MAX_ALIAS
        && alias
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// ISO-8601 UTC with milliseconds, as the original prints dates.
fn iso(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn internal(e: impl std::fmt::Display) -> ArtifactoryError {
    tracing::error!("trusted certificates: {e}");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

async fn list(_a: CompatAdmin, State(state): State<SharedState>) -> ApiResult<Json<Value>> {
    Ok(Json(Value::Array(listed(&state.db).await?)))
}

async fn listed(db: &StorePool) -> ApiResult<Vec<Value>> {
    type Row = (String, String, String, DateTime<Utc>, DateTime<Utc>, String);
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT alias, issued_to, issued_by, issued_on, valid_until, fingerprint \
         FROM compat_pf_certificates ORDER BY alias",
    )
    .fetch_all(db)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .map(|(alias, to, by, on, until, fp)| {
            json!({
                "certificateAlias": alias,
                "issuedTo": to,
                "issuedBy": by,
                "issuedOn": iso(&on),
                "validUntil": iso(&until),
                "fingerprint": fp,
            })
        })
        .collect())
}

async fn install(
    CompatAdmin(user): CompatAdmin,
    State(state): State<SharedState>,
    Path(alias): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    if !valid_alias(&alias) {
        return Err(ArtifactoryError::bad_request(format!(
            "Invalid certificate alias '{alias}'"
        )));
    }
    let upload = parse_upload(&body).map_err(ArtifactoryError::bad_request)?;
    let key =
        encryption::encrypt_credentials(&upload.key_pem, &auth_config_service::encryption_key());
    let info = &upload.info;
    arsenal_store::query(
        "INSERT INTO compat_pf_certificates \
           (alias, certificate_pem, key_encrypted, issued_to, issued_by, issued_on, valid_until, \
            fingerprint, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, \
                 (SELECT id FROM users WHERE id = $9)) \
         ON CONFLICT (alias) DO UPDATE SET certificate_pem = EXCLUDED.certificate_pem, \
           key_encrypted = EXCLUDED.key_encrypted, issued_to = EXCLUDED.issued_to, \
           issued_by = EXCLUDED.issued_by, issued_on = EXCLUDED.issued_on, \
           valid_until = EXCLUDED.valid_until, fingerprint = EXCLUDED.fingerprint, \
           updated_at = now()",
    )
    .bind(&alias)
    .bind(&upload.certificate_pem)
    .bind(key)
    .bind(&info.issued_to)
    .bind(&info.issued_by)
    .bind(info.issued_on)
    .bind(info.valid_until)
    .bind(&info.fingerprint)
    .bind(user.user_id)
    .execute(&state.db)
    .await
    .map_err(internal)?;
    super::audit_admin_write(
        &state,
        &user,
        "compat.platform.certificates",
        json!({ "op": "install", "alias": alias, "fingerprint": info.fingerprint }),
    )
    .await;
    Ok(Json(json!({
        "status": 200,
        "message": "The certificates were successfully installed",
    })))
}

async fn remove(
    CompatAdmin(user): CompatAdmin,
    State(state): State<SharedState>,
    Path(alias): Path<String>,
) -> ApiResult<Json<Value>> {
    let deleted = arsenal_store::query("DELETE FROM compat_pf_certificates WHERE alias = $1")
        .bind(&alias)
        .execute(&state.db)
        .await
        .map_err(internal)?
        .rows_affected();
    if deleted == 0 {
        return Err(ArtifactoryError::bad_request(format!(
            "Certificate with alias '{alias}' not found"
        )));
    }
    crate::compat::later::repo_rules::clear_certificate_refs(&state.db, &alias)
        .await
        .map_err(internal)?; // R.1 (wave rest, REQ-LATER-MISC-037)
    super::audit_admin_write(
        &state,
        &user,
        "compat.platform.certificates",
        json!({ "op": "delete", "alias": alias }),
    )
    .await;
    Ok(Json(json!({
        "status": 200,
        "message": "The certificates were successfully deleted",
    })))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    /// A self-signed certificate and its key, as `openssl req -x509` writes.
    fn self_signed(cn: &str) -> (String, String, Vec<u8>) {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, cn);
        let cert = params.self_signed(&key).unwrap();
        (cert.pem(), key.serialize_pem(), cert.der().to_vec())
    }

    #[test]
    fn an_rsa_key_must_belong_to_the_certificate() {
        use rsa::pkcs8::EncodePrivateKey;
        let (crt, _, _) = self_signed("ep-mismatch");
        let other = rsa::RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 1024).unwrap();
        let other = other
            .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap()
            .to_string();
        let err = parse_upload(format!("{crt}{other}").as_bytes()).unwrap_err();
        assert!(err.contains("does not match"), "{err}");
    }

    #[test]
    fn upload_needs_certificate_and_key() {
        let (crt, key, der) = self_signed("ep-test");
        let both = format!("{crt}{key}");
        let up = parse_upload(both.as_bytes()).unwrap();
        assert_eq!(up.info.issued_to, "ep-test");
        assert_eq!(up.info.issued_by, "ep-test");
        assert_eq!(up.info.fingerprint, fingerprint(&der));
        assert!(up.info.valid_until > up.info.issued_on);
        assert!(up.key_pem.starts_with("-----BEGIN PRIVATE KEY-----"));
        assert!(up
            .certificate_pem
            .starts_with("-----BEGIN CERTIFICATE-----"));

        // Key first is fine too.
        assert!(parse_upload(format!("{key}{crt}").as_bytes()).is_ok());

        let err = parse_upload(crt.as_bytes()).unwrap_err();
        assert!(err.contains("private key"), "{err}");
        let err = parse_upload(key.as_bytes()).unwrap_err();
        assert!(err.contains("certificate"), "{err}");
        assert!(parse_upload(b"").is_err());
        assert!(parse_upload(b"\xff\xfe").is_err());
    }

    #[test]
    fn broken_pem_is_refused() {
        let (crt, key, _) = self_signed("x");
        // Unterminated block.
        let cut = &crt[..crt.len() - 30];
        assert!(parse_upload(format!("{key}{cut}").as_bytes()).is_err());
        // A certificate block that is not X.509.
        let bogus = "-----BEGIN CERTIFICATE-----\nMAMCAQA=\n-----END CERTIFICATE-----\n";
        let err = parse_upload(format!("{bogus}{key}").as_bytes()).unwrap_err();
        assert!(err.contains("X.509"), "{err}");
        // A key block that is not DER.
        let bad_key = "-----BEGIN PRIVATE KEY-----\nAAAAAAAAAAAA\n-----END PRIVATE KEY-----\n";
        assert!(parse_upload(format!("{crt}{bad_key}").as_bytes()).is_err());
        // Mismatched END label.
        let mixed = "-----BEGIN CERTIFICATE-----\nMAMCAQA=\n-----END PRIVATE KEY-----\n";
        assert!(parse_upload(mixed.as_bytes()).is_err());
    }

    #[test]
    fn fingerprint_is_upper_colon_hex() {
        let fp = fingerprint(b"abc");
        assert_eq!(fp.len(), 32 * 3 - 1);
        assert!(fp.starts_with("BA:78:16:BF:"));
        assert!(fp.chars().all(|c| c == ':' || c.is_ascii_hexdigit()));
        assert!(!fp.chars().any(|c| c.is_ascii_lowercase()));
    }

    #[test]
    fn aliases() {
        assert!(valid_alias("ep-plat-crt-1.a_b"));
        assert!(!valid_alias(""));
        assert!(!valid_alias("a/b"));
        assert!(!valid_alias("a b"));
        assert!(!valid_alias(&"a".repeat(MAX_ALIAS + 1)));
    }

    #[test]
    fn dates_are_iso_utc() {
        let t = DateTime::<Utc>::from_timestamp(0, 0).unwrap();
        assert_eq!(iso(&t), "1970-01-01T00:00:00.000Z");
    }
}
