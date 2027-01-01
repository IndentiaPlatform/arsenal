//! Access SAML providers (plan task 5.3, REQ-ACCESS-043), admin only:
//! `GET/POST /access/api/v1/saml`, `GET/PUT/DELETE .../saml/<name>`.
//!
//! A SAML setting is a native `saml_configs` row: `name`, `login_url` =
//! `sso_url`, `logout_url` = `slo_url`, `service_provider_name` =
//! `sp_entity_id`, the IdP `certificate` and `enable_integration` =
//! `is_enabled`. The JFrog fields without a native column
//! (`auto_user_creation`, `verify_audience_restriction`, ...) are kept in
//! `compat_ax_saml_settings` (migration 1011).
//!
//! The certificate is the IdP's signing certificate, so it is required and
//! must parse as an X.509 certificate (JFrog sends the bare base64 DER; PEM is
//! accepted too). It is stored as PEM, which is what the native assertion
//! verifier loads, and answered in the JFrog bare-base64 form. JFrog has no
//! IdP entity id: the native `entity_id` (the expected assertion `Issuer`) is
//! set to the login URL, so a login through an IdP with a different issuer
//! fails closed until an admin sets it through the native API.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use base64::Engine;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::compat::security::{opt_bool, opt_str, parse_object};
use crate::error::AppError;
use crate::services::audit_service::AuditAction;
use crate::services::auth_config_service::{
    AuthConfigService, CreateSamlConfigRequest, UpdateSamlConfigRequest,
};

use super::authconfig::SAML_GENERAL_PATH;
use super::common::validate_name;
use super::ldap::sso_audit;

type AccessResult<T> = Result<T, AccessError>;

pub const ENDPOINT: &str = "/access/api/v1/saml";

/// The fields answered from the native row; never kept in the sidecar.
const NATIVE_FIELDS: [&str; 6] = [
    "name",
    "login_url",
    "logout_url",
    "service_provider_name",
    "certificate",
    "enable_integration",
];

fn bad_request(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Saml setting not found. name: {name}"),
    )
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

// ---------------------------------------------------------------------------
// Pure parsing
// ---------------------------------------------------------------------------

/// A parsed SAML setting.
#[derive(Debug, Clone, PartialEq)]
pub struct SamlSetting {
    pub name: String,
    pub enabled: bool,
    pub login_url: String,
    pub logout_url: String,
    pub service_provider_name: String,
    /// The certificate as PEM.
    pub certificate_pem: String,
    /// The JFrog fields without a native column.
    pub extras: Map<String, Value>,
}

fn required_str<'a>(body: &'a Map<String, Value>, key: &str) -> AccessResult<&'a str> {
    opt_str(body, key)?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad_request(format!("'{key}' is required")))
}

/// An absolute `http(s)` URL (the browser is redirected there).
fn http_url(body: &Map<String, Value>, key: &str) -> AccessResult<String> {
    let raw = required_str(body, key)?;
    match url::Url::parse(raw) {
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {
            Ok(raw.to_string())
        }
        _ => Err(bad_request(format!("'{key}' must be an http(s) URL"))),
    }
}

/// The DER bytes of a certificate given as bare base64 or PEM; `400` when it
/// is empty or not an X.509 certificate.
pub fn certificate_der(raw: &str) -> AccessResult<Vec<u8>> {
    use x509_cert::der::Decode;
    let b64: String = raw
        .lines()
        .filter(|l| !l.trim_start().starts_with("-----"))
        .flat_map(|l| l.chars())
        .filter(|c| !c.is_whitespace())
        .collect();
    if b64.is_empty() {
        return Err(bad_request("'certificate' must not be empty"));
    }
    let der = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| bad_request("'certificate' is not valid base64"))?;
    x509_cert::Certificate::from_der(&der)
        .map_err(|_| bad_request("'certificate' is not an X.509 certificate"))?;
    Ok(der)
}

/// PEM armour around DER bytes (64-column base64).
pub fn to_pem(der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

/// The JFrog wire form of a stored certificate: bare base64 on one line.
pub fn bare_base64(pem: &str) -> String {
    pem.lines()
        .filter(|l| !l.trim_start().starts_with("-----"))
        .flat_map(|l| l.chars())
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// Parse a SAML setting document (`POST` and `PUT`).
pub fn parse_setting(body: &Map<String, Value>) -> AccessResult<SamlSetting> {
    let name = required_str(body, "name")?;
    validate_name("Saml setting", name)?;
    if name == "general_settings" {
        return Err(bad_request("'general_settings' is a reserved name"));
    }
    let login_url = http_url(body, "login_url")?;
    let logout_url = http_url(body, "logout_url")?;
    let service_provider_name = required_str(body, "service_provider_name")?.to_string();
    let certificate = opt_str(body, "certificate")?.unwrap_or_default();
    let certificate_pem = to_pem(&certificate_der(certificate)?);
    let enabled = opt_bool(body, "enable_integration")?.unwrap_or(false);
    let mut extras = body.clone();
    for k in NATIVE_FIELDS {
        extras.remove(k);
    }
    Ok(SamlSetting {
        name: name.to_string(),
        enabled,
        login_url,
        logout_url,
        service_provider_name,
        certificate_pem,
        extras,
    })
}

/// The stored native values of one setting.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct SettingRow {
    pub id: Uuid,
    pub name: String,
    pub sso_url: String,
    pub slo_url: Option<String>,
    pub sp_entity_id: String,
    pub certificate: String,
    pub is_enabled: bool,
    pub doc: Option<Value>,
}

/// The wire document of a stored setting: the stored extras with the native
/// values on top.
pub fn setting_document(row: &SettingRow) -> Value {
    let mut doc = match &row.doc {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    doc.insert("name".into(), json!(row.name));
    doc.insert("enable_integration".into(), json!(row.is_enabled));
    doc.insert("login_url".into(), json!(row.sso_url));
    doc.insert(
        "logout_url".into(),
        json!(row.slo_url.clone().unwrap_or_default()),
    );
    doc.insert("service_provider_name".into(), json!(row.sp_entity_id));
    doc.insert("certificate".into(), json!(bare_base64(&row.certificate)));
    Value::Object(doc)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

macro_rules! setting_select {
    () => {
        "SELECT c.id, c.name, c.sso_url, c.slo_url, c.sp_entity_id, c.certificate, \
            c.is_enabled, s.doc \
     FROM saml_configs c LEFT JOIN compat_ax_saml_settings s ON s.saml_config_id = c.id"
    };
}

async fn find(state: &SharedState, name: &str) -> AccessResult<Option<SettingRow>> {
    arsenal_store::query_as::<_, SettingRow>(concat!(setting_select!(), " WHERE c.name = $1"))
        .bind(name)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)
}

async fn find_existing(state: &SharedState, name: &str) -> AccessResult<SettingRow> {
    find(state, name).await?.ok_or_else(|| not_found(name))
}

async fn store_extras(
    state: &SharedState,
    id: Uuid,
    extras: &Map<String, Value>,
) -> AccessResult<()> {
    arsenal_store::query(
        "INSERT INTO compat_ax_saml_settings (saml_config_id, doc) VALUES ($1, $2) \
         ON CONFLICT (saml_config_id) DO UPDATE SET doc = EXCLUDED.doc",
    )
    .bind(id)
    .bind(Value::Object(extras.clone()))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

pub(crate) async fn list(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let rows =
        arsenal_store::query_as::<_, SettingRow>(concat!(setting_select!(), " ORDER BY c.name"))
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    Ok(Json(Value::Array(
        rows.iter().map(setting_document).collect(),
    )))
}

pub(crate) async fn get_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    Ok(Json(setting_document(&find_existing(&state, &name).await?)))
}

async fn create(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let setting = parse_setting(&parse_object(&body)?)?;
    if find(&state, &setting.name).await?.is_some() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Saml setting already exists. name: {}", setting.name),
        ));
    }
    let created = AuthConfigService::create_saml(
        &state.db,
        CreateSamlConfigRequest {
            name: setting.name.clone(),
            slug: None,
            entity_id: setting.login_url.clone(),
            sso_url: setting.login_url.clone(),
            slo_url: Some(setting.logout_url.clone()),
            certificate: setting.certificate_pem.clone(),
            name_id_format: None,
            attribute_mapping: None,
            sp_entity_id: Some(setting.service_provider_name.clone()),
            sign_requests: None,
            require_signed_assertions: None,
            admin_group: None,
            is_enabled: Some(setting.enabled),
            use_absolute_acs_url: None,
            map_groups_to_groups: None,
        },
    )
    .await?;
    if let Err(e) = store_extras(&state, created.id, &setting.extras).await {
        let _ = AuthConfigService::delete_saml(&state.db, created.id).await;
        return Err(e);
    }
    sso_audit(
        &state,
        &auth,
        "saml",
        AuditAction::SsoProviderCreated,
        created.id,
        &setting.name,
        json!({ "is_enabled": setting.enabled }),
    )
    .await;
    let row = find_existing(&state, &setting.name).await?;
    Ok((StatusCode::CREATED, Json(setting_document(&row))).into_response())
}

async fn update(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let mut doc = parse_object(&body)?;
    match doc.get("name") {
        None | Some(Value::Null) => {
            doc.insert("name".into(), json!(name));
        }
        Some(Value::String(n)) if n.trim() == name => {}
        Some(_) => return Err(bad_request("'name' cannot be changed")),
    }
    let setting = parse_setting(&doc)?;
    let existing = find_existing(&state, &name).await?;
    AuthConfigService::update_saml(
        &state.db,
        existing.id,
        UpdateSamlConfigRequest {
            name: None,
            slug: None,
            entity_id: None,
            sso_url: Some(setting.login_url.clone()),
            slo_url: Some(setting.logout_url.clone()),
            certificate: Some(setting.certificate_pem.clone()),
            name_id_format: None,
            attribute_mapping: None,
            sp_entity_id: Some(setting.service_provider_name.clone()),
            sign_requests: None,
            require_signed_assertions: None,
            admin_group: None,
            is_enabled: Some(setting.enabled),
            use_absolute_acs_url: None,
            map_groups_to_groups: None,
        },
    )
    .await?;
    store_extras(&state, existing.id, &setting.extras).await?;
    sso_audit(
        &state,
        &auth,
        "saml",
        AuditAction::SsoProviderUpdated,
        existing.id,
        &name,
        json!({ "is_enabled": setting.enabled }),
    )
    .await;
    Ok(Json(setting_document(&find_existing(&state, &name).await?)))
}

async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<StatusCode> {
    let row = find_existing(&state, &name).await?;
    AuthConfigService::delete_saml(&state.db, row.id).await?;
    sso_audit(
        &state,
        &auth,
        "saml",
        AuditAction::SsoProviderDeleted,
        row.id,
        &name,
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<SharedState> {
    debug_assert!(SAML_GENERAL_PATH.starts_with(ENDPOINT));
    Router::new().route(ENDPOINT, get(list).post(create)).route(
        "/access/api/v1/saml/{name}",
        get(get_one).put(update).delete(delete),
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    /// A self-signed EC certificate (CN=idp.example.com), bare base64 DER.
    const CERT: &str = "MIICGTCCAb4CCQDP5V5ke6aB6jAKBggqhkjOPQQDAjAaMRgwFgYDVQQDDA9pZHAuZXhhbXBsZS5jb20wHhcNMjYxMjAxMTY1MTM2WhcNMzYxMTI4MTY1MTM2WjAaMRgwFgYDVQQDDA9pZHAuZXhhbXBsZS5jb20wggFLMIIBAwYHKoZIzj0CATCB9wIBATAsBgcqhkjOPQEBAiEA/////wAAAAEAAAAAAAAAAAAAAAD///////////////8wWwQg/////wAAAAEAAAAAAAAAAAAAAAD///////////////wEIFrGNdiqOpPns+u9VXaYhrxlHQawzFOw9jvOPD4n0mBLAxUAxJ02CIbnBJNqZnjhE50mt4GffpAEQQRrF9Hy4SxCR/i85uVjpEDydwN9gS3rM6D0oTlF2JjClk/jQuL+Gn+bjufrSnwPnhYrzjNXazFezsu2QGg3v1H1AiEA/////wAAAAD//////////7zm+q2nF56E87nKwvxjJVECAQEDQgAEqLoSRvUZDjUPc5sZb/Mzmt/dPSMhH9Oqp0ER2R0GNBF4kO74nIRTWzYp2S8Dv1XI4oDiuO8u4WYhNA5KrHGG8jAKBggqhkjOPQQDAgNJADBGAiEA051FkswLJGAlYwBT/uAwyb81EGtWjAKhH7xsSBF7m8sCIQCR973JmQZ5+GCOOmhUtHFb9lg25m0hOj16SEN0YbBgJw==";

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn body(cert: &str) -> Map<String, Value> {
        obj(json!({
            "name": "corp", "enable_integration": false,
            "login_url": "https://idp.example.com/sso",
            "logout_url": "https://idp.example.com/slo",
            "service_provider_name": "https://idp.example.com/e",
            "certificate": cert, "auto_user_creation": true,
            "verify_audience_restriction": true
        }))
    }

    fn status(r: AccessResult<SamlSetting>) -> StatusCode {
        r.unwrap_err().status
    }

    #[test]
    fn empty_or_garbage_certificate_is_refused() {
        assert_eq!(status(parse_setting(&body(""))), StatusCode::BAD_REQUEST);
        assert_eq!(status(parse_setting(&body("   "))), StatusCode::BAD_REQUEST);
        assert_eq!(
            status(parse_setting(&body("!!notb64"))),
            StatusCode::BAD_REQUEST
        );
        // Valid base64 that is not a certificate.
        assert_eq!(
            status(parse_setting(&body("aGVsbG8="))),
            StatusCode::BAD_REQUEST
        );
        // A truncated certificate does not parse either.
        assert_eq!(
            status(parse_setting(&body(&CERT[..CERT.len() - 8]))),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn a_valid_setting_maps_the_native_fields_and_keeps_the_extras() {
        let s = parse_setting(&body(CERT)).unwrap();
        assert_eq!(s.name, "corp");
        assert!(!s.enabled);
        assert_eq!(s.login_url, "https://idp.example.com/sso");
        assert_eq!(s.logout_url, "https://idp.example.com/slo");
        assert_eq!(s.service_provider_name, "https://idp.example.com/e");
        assert!(s.certificate_pem.starts_with("-----BEGIN CERTIFICATE-----"));
        assert_eq!(bare_base64(&s.certificate_pem), CERT);
        assert_eq!(s.extras.len(), 2);
        assert_eq!(s.extras["auto_user_creation"], true);
        // PEM input is accepted as well.
        let pem = parse_setting(&body(&s.certificate_pem)).unwrap();
        assert_eq!(pem.certificate_pem, s.certificate_pem);
    }

    #[test]
    fn required_fields_and_urls_are_checked() {
        for key in ["name", "login_url", "logout_url", "service_provider_name"] {
            let mut b = body(CERT);
            b.remove(key);
            assert_eq!(status(parse_setting(&b)), StatusCode::BAD_REQUEST, "{key}");
        }
        for bad in ["javascript:alert(1)", "ftp://h/x", "/relative", "https://"] {
            let mut b = body(CERT);
            b.insert("login_url".into(), json!(bad));
            assert_eq!(status(parse_setting(&b)), StatusCode::BAD_REQUEST, "{bad}");
        }
        let mut b = body(CERT);
        b.insert("name".into(), json!("general_settings"));
        assert_eq!(status(parse_setting(&b)), StatusCode::BAD_REQUEST);
        b.insert("name".into(), json!("a/b"));
        assert_eq!(status(parse_setting(&b)), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn pem_round_trips_and_the_wire_form_is_bare_base64() {
        let der = vec![0x30u8; 100];
        let pem = to_pem(&der);
        assert!(pem.starts_with("-----BEGIN CERTIFICATE-----\n"));
        assert!(pem.lines().all(|l| l.len() <= 64 || l.starts_with("-----")));
        let bare = bare_base64(&pem);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&bare)
                .unwrap(),
            der
        );
    }

    #[test]
    fn document_puts_native_values_over_the_extras() {
        let row = SettingRow {
            id: Uuid::nil(),
            name: "corp".into(),
            sso_url: "https://a/sso".into(),
            slo_url: Some("https://a/slo".into()),
            sp_entity_id: "sp".into(),
            certificate: to_pem(&[1, 2, 3]),
            is_enabled: true,
            doc: Some(json!({"auto_user_creation": true, "login_url": "stale"})),
        };
        let doc = setting_document(&row);
        assert_eq!(doc["login_url"], "https://a/sso");
        assert_eq!(doc["logout_url"], "https://a/slo");
        assert_eq!(doc["service_provider_name"], "sp");
        assert_eq!(doc["enable_integration"], true);
        assert_eq!(doc["auto_user_creation"], true);
        assert_eq!(doc["certificate"], "AQID");
    }
}
