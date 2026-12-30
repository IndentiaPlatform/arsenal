//! `GET /v1/security/ssl` (REQ-NEXUS-SECURITY-033): fetch the certificate a
//! remote TLS server presents, behind the SSRF guard, and render it as the
//! Nexus certificate object (the shape the trust store, REQ-034, shares).
//!
//! The handshake does not verify the chain: the point of the endpoint is to
//! show an administrator a certificate before they trust it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use base64::Engine;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde::Serialize;
use sha1::{Digest, Sha1};
use x509_cert::der::{Decode, Encode};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::ssrf;

pub const SSL: &str = "/service/rest/v1/security/ssl";

/// Default port when `port` is absent or not a number.
const DEFAULT_PORT: u16 = 443;
/// Connect and handshake timeout.
const TIMEOUT: Duration = Duration::from_secs(10);

pub fn routes() -> Router<SharedState> {
    Router::new().route(SSL, get(get_ssl))
}

/// The Nexus certificate object (REQ-NEXUS-SECURITY-033/034).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CertificateXo {
    pub id: String,
    pub fingerprint: String,
    pub pem: String,
    pub serial_number: String,
    pub subject_common_name: Option<String>,
    pub subject_organization: Option<String>,
    pub subject_organizational_unit: Option<String>,
    pub issuer_common_name: Option<String>,
    pub issuer_organization: Option<String>,
    pub issuer_organizational_unit: Option<String>,
    pub issued_on: i64,
    pub expires_on: i64,
}

const OID_CN: x509_cert::der::asn1::ObjectIdentifier =
    x509_cert::der::asn1::ObjectIdentifier::new_unwrap("2.5.4.3");
const OID_O: x509_cert::der::asn1::ObjectIdentifier =
    x509_cert::der::asn1::ObjectIdentifier::new_unwrap("2.5.4.10");
const OID_OU: x509_cert::der::asn1::ObjectIdentifier =
    x509_cert::der::asn1::ObjectIdentifier::new_unwrap("2.5.4.11");

/// Render the certificate object of a DER certificate; `pem` is the text the
/// object carries (the stored PEM byte for byte, or [`der_to_pem`]).
pub fn certificate_object(der: &[u8], pem: String) -> Option<CertificateXo> {
    let cert = x509_cert::Certificate::from_der(der).ok()?;
    let tbs = &cert.tbs_certificate;
    let fingerprint = fingerprint(der);
    Some(CertificateXo {
        id: fingerprint.clone(),
        fingerprint,
        pem,
        serial_number: decimal(tbs.serial_number.as_bytes()),
        subject_common_name: attribute(&tbs.subject, OID_CN),
        subject_organization: attribute(&tbs.subject, OID_O),
        subject_organizational_unit: attribute(&tbs.subject, OID_OU),
        issuer_common_name: attribute(&tbs.issuer, OID_CN),
        issuer_organization: attribute(&tbs.issuer, OID_O),
        issuer_organizational_unit: attribute(&tbs.issuer, OID_OU),
        issued_on: tbs.validity.not_before.to_unix_duration().as_millis() as i64,
        expires_on: tbs.validity.not_after.to_unix_duration().as_millis() as i64,
    })
}

/// Upper-case colon-separated SHA-1 of the DER bytes.
pub fn fingerprint(der: &[u8]) -> String {
    Sha1::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// `-----BEGIN CERTIFICATE-----`, base64 in 64-column lines, the end line
/// and a final newline (what `openssl` writes).
pub fn der_to_pem(der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// A big-endian unsigned integer as a decimal string (Java's
/// `BigInteger.toString()` of the serial).
pub fn decimal(bytes: &[u8]) -> String {
    let mut digits: Vec<u8> = vec![0]; // little-endian base-10 digits
    for &byte in bytes {
        let mut carry = byte as u32;
        for d in digits.iter_mut() {
            let v = (*d as u32) * 256 + carry;
            *d = (v % 10) as u8;
            carry = v / 10;
        }
        while carry > 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    digits.iter().rev().map(|d| (b'0' + d) as char).collect()
}

/// The first value of attribute `oid` in `name`, or `None`.
fn attribute(
    name: &x509_cert::name::Name,
    oid: x509_cert::der::asn1::ObjectIdentifier,
) -> Option<String> {
    use x509_cert::der::asn1::{Ia5StringRef, PrintableStringRef, TeletexStringRef, Utf8StringRef};
    for rdn in name.0.iter() {
        for atv in rdn.0.iter() {
            if atv.oid != oid {
                continue;
            }
            let raw = atv.value.to_der().ok()?;
            if let Ok(s) = Utf8StringRef::from_der(&raw) {
                return Some(s.to_string());
            }
            if let Ok(s) = PrintableStringRef::from_der(&raw) {
                return Some(s.to_string());
            }
            if let Ok(s) = Ia5StringRef::from_der(&raw) {
                return Some(s.to_string());
            }
            if let Ok(s) = TeletexStringRef::from_der(&raw) {
                return Some(s.to_string());
            }
            return None;
        }
    }
    None
}

/// Accepts any server certificate: the endpoint shows, it does not trust.
#[derive(Debug)]
struct AcceptAny(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Handshake with `host:port` and return the leaf certificate (DER).
/// Blocking: run on the blocking pool.
fn fetch_leaf(host: &str, port: u16, settings: &ssrf::SsrfSettings) -> Option<Vec<u8>> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string()).ok()?;
    let mut conn = rustls::ClientConnection::new(Arc::new(config), name).ok()?;
    // Connect only to addresses the SSRF settings admit: the name is
    // resolved again here, after `check_host`, and may have rebound.
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .ok()?
        .filter(|a| settings.evaluate(host, &[a.ip()]).is_ok())
        .collect();
    let mut sock = addrs
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, TIMEOUT).ok())?;
    sock.set_read_timeout(Some(TIMEOUT)).ok()?;
    sock.set_write_timeout(Some(TIMEOUT)).ok()?;
    while conn.is_handshaking() {
        conn.complete_io(&mut sock).ok()?;
    }
    let leaf = conn.peer_certificates()?.first()?.as_ref().to_vec();
    // a polite close; the server's answer does not matter
    conn.send_close_notify();
    let _ = conn.write_tls(&mut sock);
    let _ = sock.flush();
    let _ = sock.read(&mut [0u8; 0]);
    Some(leaf)
}

/// `host[:port]` of the request: `port` defaults to 443 (an unparsable
/// value too).
fn target(params: &HashMap<String, String>) -> Option<(String, u16)> {
    let host = params.get("host").filter(|h| !h.is_empty())?.clone();
    let port = params
        .get("port")
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(DEFAULT_PORT);
    Some((host, port))
}

async fn get_ssl(
    State(state): State<SharedState>,
    Query(params): Query<HashMap<String, String>>,
) -> NexusResult<Response> {
    let Some((host, port)) = target(&params) else {
        return Err(NexusError::star_raw(StatusCode::BAD_REQUEST, "null"));
    };
    if let Err(block) = ssrf::check_host(&state.db, &host).await {
        return Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            block.message_with(ssrf::CERTIFICATE_PREFIX),
        ));
    }
    let failed = || {
        NexusError::star(
            StatusCode::BAD_REQUEST,
            format!("Could not retrieve an SSL certificate from '{host}:{port}'"),
        )
    };
    let h = host.clone();
    let settings = ssrf::current();
    let leaf = tokio::task::spawn_blocking(move || fetch_leaf(&h, port, &settings))
        .await
        .ok()
        .flatten()
        .ok_or_else(failed)?;
    let xo = certificate_object(&leaf, der_to_pem(&leaf)).ok_or_else(failed)?;
    Ok(Json(xo).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn self_signed() -> (Vec<u8>, String) {
        let mut params = rcgen::CertificateParams::new(vec!["x.example.invalid".into()]).unwrap();
        let mut dn = rcgen::DistinguishedName::new();
        dn.push(rcgen::DnType::CommonName, "x.example.invalid");
        dn.push(rcgen::DnType::OrganizationName, "EP");
        dn.push(rcgen::DnType::OrganizationalUnitName, "Study");
        params.distinguished_name = dn;
        params.serial_number = Some(rcgen::SerialNumber::from_slice(&[0x01, 0x00, 0x01]));
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        (cert.der().to_vec(), cert.pem())
    }

    #[test]
    fn decimal_of_big_endian_bytes() {
        assert_eq!(decimal(&[]), "0");
        assert_eq!(decimal(&[0]), "0");
        assert_eq!(decimal(&[0x01, 0x00]), "256");
        assert_eq!(decimal(&[0xff, 0xff, 0xff, 0xff]), "4294967295");
        assert_eq!(
            decimal(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0]),
            "18446744073709551616"
        );
    }

    #[test]
    fn pem_wraps_at_64_columns() {
        let pem = der_to_pem(&[7u8; 100]);
        let lines: Vec<&str> = pem.lines().collect();
        assert_eq!(lines[0], "-----BEGIN CERTIFICATE-----");
        assert_eq!(lines[1].len(), 64);
        assert_eq!(*lines.last().unwrap(), "-----END CERTIFICATE-----");
        assert!(pem.ends_with('\n'));
    }

    #[test]
    fn object_of_a_self_signed_certificate() {
        let (der, pem) = self_signed();
        let xo = certificate_object(&der, pem.clone()).unwrap();
        assert_eq!(xo.id, xo.fingerprint);
        assert_eq!(xo.fingerprint.len(), 59);
        assert!(xo
            .fingerprint
            .chars()
            .all(|c| c == ':' || c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
        assert_eq!(xo.serial_number, "65537");
        assert_eq!(xo.subject_common_name.as_deref(), Some("x.example.invalid"));
        assert_eq!(xo.subject_organization.as_deref(), Some("EP"));
        assert_eq!(xo.subject_organizational_unit.as_deref(), Some("Study"));
        assert_eq!(xo.issuer_common_name, xo.subject_common_name);
        assert!(xo.expires_on > xo.issued_on);
        assert_eq!(xo.pem, pem);
        // round trip through our own PEM rendering
        let ours = der_to_pem(&der);
        let body: String = ours.lines().filter(|l| !l.starts_with("-----")).collect();
        let back = base64::engine::general_purpose::STANDARD
            .decode(body)
            .unwrap();
        assert_eq!(back, der);
    }

    #[test]
    fn missing_attributes_are_none() {
        let params = rcgen::CertificateParams::new(vec!["y.example.invalid".into()]).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        let xo = certificate_object(cert.der(), String::new()).unwrap();
        assert_eq!(xo.subject_organization, None);
        assert_eq!(xo.issuer_organizational_unit, None);
    }

    #[test]
    fn garbage_is_not_a_certificate() {
        assert!(certificate_object(b"garbage", String::new()).is_none());
    }

    #[test]
    fn target_defaults() {
        let mut p = HashMap::new();
        assert_eq!(target(&p), None);
        p.insert("host".to_string(), String::new());
        assert_eq!(target(&p), None);
        p.insert("host".to_string(), "h".to_string());
        assert_eq!(target(&p), Some(("h".to_string(), 443)));
        p.insert("port".to_string(), "8443".to_string());
        assert_eq!(target(&p), Some(("h".to_string(), 8443)));
        p.insert("port".to_string(), "x".to_string());
        assert_eq!(target(&p), Some(("h".to_string(), 443)));
    }

    /// SSRF protection off: the tests below reach their loopback listener.
    fn open_settings() -> ssrf::SsrfSettings {
        ssrf::SsrfSettings {
            enabled: false,
            allowed_ips: Vec::new(),
            allowed_domains: Vec::new(),
        }
    }

    #[test]
    fn handshake_fails_without_a_listener() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert!(fetch_leaf("127.0.0.1", port, &open_settings()).is_none());
    }

    #[test]
    fn handshake_fails_against_plain_tcp() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });
        assert!(fetch_leaf("127.0.0.1", port, &open_settings()).is_none());
        let _ = t.join();
    }

    /// M2: an address the settings refuse is never connected to, whatever
    /// the name resolves to by now.
    #[test]
    fn refused_addresses_are_not_connected() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        l.set_nonblocking(true).unwrap();
        assert!(fetch_leaf("127.0.0.1", port, &ssrf::SsrfSettings::default()).is_none());
        assert!(l.accept().is_err(), "nothing connected");
    }
}
