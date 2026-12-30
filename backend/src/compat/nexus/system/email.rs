//! `GET|PUT|DELETE /v1/email` and `POST /v1/email/verify`
//! (REQ-NEXUS-SYSTEM-010, 011, 012).
//!
//! The fork's `SmtpService` is configured from the environment only, so the
//! Nexus e-mail configuration is one row of `nexus_settings` (migration 600,
//! key `email`). No row means the fresh-install default; `DELETE` stores the
//! cleared shape (Nexus does not return to the install default either).
//! `verify` builds a one-off lettre transport from the stored row and sends
//! a verification message to the one recipient.
//!
//! Privileges come from `authz::ENDPOINTS` (`nexus:settings:read|update`).

use std::time::Duration;

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use lettre::{
    message::{header::ContentType, Mailbox},
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters},
    },
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use serde::{Deserialize, Serialize};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult, ValidationEntry};
use crate::compat::nexus::json::{self, Violations};
use crate::compat::nexus::ssrf;

pub const EMAIL: &str = "/service/rest/v1/email";
pub const VERIFY: &str = "/service/rest/v1/email/verify";

/// Key of the configuration row in `nexus_settings`.
const SETTINGS_KEY: &str = "email";
/// Validation id prefix of `PUT`.
const PUT_PREFIX: &str = "ApiEmailConfiguration.setEmailConfiguration.arg0";
/// Validation ids of a malformed verification address (both are reported).
const VERIFY_IDS: [&str; 2] = [
    "EmailConfigurationApiResourceV1.testEmailConfiguration.verificationAddress",
    "EmailConfigurationApiResourceV1.testEmailConfiguration.arg0",
];
const MALFORMED_EMAIL: &str = "must be a well-formed email address";
/// The unresolved bean-validation key Nexus answers for a bad port.
const PORT_MESSAGE: &str = "{org.sonatype.nexus.validation.constraint.portnumber}";
const SUBJECT: &str = "Email configuration verification";
const BODY: &str = "Verification successful";
/// JavaMail's connect/read timeouts as Nexus configures them.
const SEND_TIMEOUT: Duration = Duration::from_secs(60);

/// `ApiEmailConfiguration`, in canonical field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailConfig {
    pub enabled: bool,
    pub host: Option<String>,
    pub port: i64,
    pub username: Option<String>,
    pub password: Option<String>,
    pub from_address: Option<String>,
    pub subject_prefix: Option<String>,
    pub start_tls_enabled: bool,
    pub start_tls_required: bool,
    pub ssl_on_connect_enabled: bool,
    pub ssl_server_identity_check_enabled: bool,
    pub nexus_trust_store_enabled: bool,
}

impl EmailConfig {
    /// What a never-configured server reports.
    pub fn install_default() -> Self {
        Self {
            host: Some("localhost".into()),
            port: 25,
            from_address: Some("nexus@example.org".into()),
            ..Self::cleared()
        }
    }

    /// What `DELETE` leaves behind.
    pub fn cleared() -> Self {
        Self {
            enabled: false,
            host: None,
            port: 0,
            username: None,
            password: None,
            from_address: None,
            subject_prefix: None,
            start_tls_enabled: false,
            start_tls_required: false,
            ssl_on_connect_enabled: false,
            ssl_server_identity_check_enabled: false,
            nexus_trust_store_enabled: false,
        }
    }

    /// The read shape: the password is write-only.
    fn redacted(&self) -> Self {
        Self {
            password: None,
            ..self.clone()
        }
    }

    /// The subject of the verification mail.
    fn verification_subject(&self) -> String {
        match self.subject_prefix.as_deref().map(str::trim) {
            Some(p) if !p.is_empty() => format!("{p} {SUBJECT}"),
            _ => SUBJECT.to_string(),
        }
    }
}

/// The `PUT` body: every field optional so bean validation can report them.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmailInput {
    enabled: Option<bool>,
    host: Option<String>,
    port: Option<i64>,
    username: Option<String>,
    password: Option<String>,
    from_address: Option<String>,
    subject_prefix: Option<String>,
    start_tls_enabled: Option<bool>,
    start_tls_required: Option<bool>,
    ssl_on_connect_enabled: Option<bool>,
    ssl_server_identity_check_enabled: Option<bool>,
    nexus_trust_store_enabled: Option<bool>,
}

fn is_blank(s: Option<&str>) -> bool {
    s.is_none_or(|s| s.trim().is_empty())
}

/// Hibernate's `@Email` in the form Nexus applies it: `local@domain`, no
/// whitespace, a non-empty local part and a domain of valid DNS labels (or
/// an IP literal in brackets).
pub fn well_formed_email(s: &str) -> bool {
    let Some((local, domain)) = s.rsplit_once('@') else {
        return false;
    };
    if local.is_empty() || local.len() > 64 || local.chars().any(char::is_whitespace) {
        return false;
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return false;
    }
    if !local.starts_with('"')
        && local.contains(['@', '(', ')', ',', ':', ';', '<', '>', '[', ']', '\\'])
    {
        return false;
    }
    if let Some(lit) = domain.strip_prefix('[').and_then(|d| d.strip_suffix(']')) {
        return lit.parse::<std::net::IpAddr>().is_ok()
            || lit
                .strip_prefix("IPv6:")
                .is_some_and(|v6| v6.parse::<std::net::Ipv6Addr>().is_ok());
    }
    !domain.is_empty()
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        })
}

/// Bean validation of a `PUT` body (no network): the stored shape, or the
/// 400 validation array.
fn validate(input: EmailInput, stored: &EmailConfig) -> NexusResult<EmailConfig> {
    let mut v = Violations::new(PUT_PREFIX);
    if is_blank(input.host.as_deref()) {
        v.add("host", "must not be blank");
    }
    match input.port {
        None => {
            v.add("port", "must not be null");
        }
        Some(p) if !(1..=65535).contains(&p) => {
            v.add("port", PORT_MESSAGE);
        }
        Some(_) => {}
    }
    match input.from_address.as_deref() {
        f if is_blank(f) => {
            v.add("fromAddress", "must not be blank");
        }
        Some(f) if !well_formed_email(f) => {
            v.add("fromAddress", MALFORMED_EMAIL);
        }
        _ => {}
    }
    v.finish()?;
    Ok(EmailConfig {
        enabled: input.enabled.unwrap_or(false),
        host: input.host,
        port: input.port.unwrap_or_default(),
        username: input.username,
        // An omitted password keeps the stored one (GET never shows it).
        password: input.password.or_else(|| stored.password.clone()),
        from_address: input.from_address,
        subject_prefix: input.subject_prefix,
        start_tls_enabled: input.start_tls_enabled.unwrap_or(false),
        start_tls_required: input.start_tls_required.unwrap_or(false),
        ssl_on_connect_enabled: input.ssl_on_connect_enabled.unwrap_or(false),
        ssl_server_identity_check_enabled: input.ssl_server_identity_check_enabled.unwrap_or(false),
        nexus_trust_store_enabled: input.nexus_trust_store_enabled.unwrap_or(false),
    })
}

/// The stored configuration (the install default when none was stored).
pub async fn load(db: &StorePool) -> Result<EmailConfig, arsenal_store::Error> {
    let row: Option<serde_json::Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(SETTINGS_KEY)
            .fetch_optional(db)
            .await?;
    let mut config: EmailConfig = row
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_else(EmailConfig::install_default);
    config.password = crate::compat::nexus::sealed::open_opt(config.password);
    Ok(config)
}

async fn save(db: &StorePool, config: &EmailConfig) -> Result<(), arsenal_store::Error> {
    store(db, config).await
}

/// Write `config`, its password sealed.
pub(crate) async fn store(
    db: &StorePool,
    config: &EmailConfig,
) -> Result<(), arsenal_store::Error> {
    let mut config = config.clone();
    config.password = crate::compat::nexus::sealed::seal_opt(config.password);
    let config = &config;
    arsenal_store::query(
        "INSERT INTO nexus_settings (key, value, updated_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(SETTINGS_KEY)
    .bind(serde_json::to_value(config).unwrap_or_default())
    .execute(db)
    .await?;
    Ok(())
}

fn db_error(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(EMAIL, get(get_email).put(put_email).delete(delete_email))
        .route(VERIFY, post(verify))
}

async fn get_email(State(state): State<SharedState>) -> NexusResult<Response> {
    let config = load(&state.db).await.map_err(db_error)?;
    Ok(json::pretty(&config.redacted()))
}

async fn put_email(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let input: EmailInput = json::parse(&body)?;
    let stored = load(&state.db).await.map_err(db_error)?;
    let config = validate(input, &stored)?;
    if let Some(host) = config.host.as_deref() {
        if let Err(block) = ssrf::check_host(&state.db, host.trim()).await {
            return Err(NexusError::validation_entries(vec![ValidationEntry::new(
                format!("{PUT_PREFIX}.host"),
                block.message(),
            )]));
        }
    }
    save(&state.db, &config).await.map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_email(State(state): State<SharedState>) -> NexusResult<Response> {
    save(&state.db, &EmailConfig::cleared())
        .await
        .map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `{"success":<bool>,"reason":<text>}` with 200 or 400.
fn verify_result(outcome: Result<(), String>) -> Response {
    let (status, success, reason) = match outcome {
        Ok(()) => (StatusCode::OK, true, String::new()),
        Err(reason) => (StatusCode::BAD_REQUEST, false, reason),
    };
    let mut resp = json::pretty(&serde_json::json!({ "success": success, "reason": reason }));
    *resp.status_mut() = status;
    resp
}

async fn verify(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let address = String::from_utf8_lossy(&body).trim().to_string();
    if !well_formed_email(&address) {
        return Err(NexusError::validation_entries(
            VERIFY_IDS
                .iter()
                .map(|id| ValidationEntry::new(*id, MALFORMED_EMAIL))
                .collect(),
        ));
    }
    let config = load(&state.db).await.map_err(db_error)?;
    let outcome = match config.host.as_deref().map(str::trim) {
        Some(host) if !host.is_empty() => match ssrf::check_host(&state.db, host).await {
            Ok(()) => send_verification(&config, host, &address).await,
            Err(block) => Err(block.message()),
        },
        _ => Err("No e-mail server is configured".to_string()),
    };
    Ok(verify_result(outcome))
}

/// The verification message (plain text, one recipient).
fn verification_message(config: &EmailConfig, to: &str) -> Result<Message, String> {
    let from: Mailbox = config
        .from_address
        .as_deref()
        .unwrap_or_default()
        .parse()
        .map_err(|e| format!("Invalid from address: {e}"))?;
    let to: Mailbox = to
        .parse()
        .map_err(|e| format!("Invalid recipient address: {e}"))?;
    Message::builder()
        .from(from)
        .to(to)
        .subject(config.verification_subject())
        .header(ContentType::TEXT_PLAIN)
        .body(format!("{BODY}\r\n"))
        .map_err(|e| e.to_string())
}

/// How the connection is secured, mapped from the Nexus flags as JavaMail
/// applies them (SSL on connect wins; STARTTLS required or opportunistic).
fn tls_mode(config: &EmailConfig, host: &str) -> Result<Tls, String> {
    let wants_tls = config.ssl_on_connect_enabled || config.start_tls_enabled;
    if !wants_tls {
        return Ok(Tls::None);
    }
    let lax = !config.ssl_server_identity_check_enabled;
    let params = TlsParameters::builder(host.to_string())
        .dangerous_accept_invalid_certs(lax)
        .dangerous_accept_invalid_hostnames(lax)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(if config.ssl_on_connect_enabled {
        Tls::Wrapper(params)
    } else if config.start_tls_required {
        Tls::Required(params)
    } else {
        Tls::Opportunistic(params)
    })
}

async fn send_verification(config: &EmailConfig, host: &str, to: &str) -> Result<(), String> {
    let message = verification_message(config, to)?;
    let port = u16::try_from(config.port).map_err(|_| format!("Invalid port {}", config.port))?;
    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
        .port(port)
        .tls(tls_mode(config, host)?)
        .timeout(Some(SEND_TIMEOUT));
    if let (Some(user), Some(pass)) = (config.username.as_deref(), config.password.as_deref()) {
        if !user.is_empty() {
            builder = builder.credentials(Credentials::new(user.into(), pass.into()));
        }
    }
    let transport = builder.build();
    match tokio::time::timeout(SEND_TIMEOUT, transport.send(message)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(failure_text(&err, host, port)),
        Err(_) => Err("Connect timed out".to_string()),
    }
}

/// A non-empty reason for a failed send (JavaMail-like wording).
fn failure_text(err: &lettre::transport::smtp::Error, host: &str, port: u16) -> String {
    let detail = std::error::Error::source(err)
        .map(|s| s.to_string())
        .unwrap_or_else(|| err.to_string());
    format!("Couldn't connect to host, port: {host}, {port}; {detail}")
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input(v: serde_json::Value) -> EmailInput {
        serde_json::from_value(v).unwrap()
    }

    fn ids(err: NexusError) -> Vec<(String, String)> {
        let mut out: Vec<_> = err
            .into_entries()
            .into_iter()
            .map(|e| (e.id, e.message))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn email_format() {
        for ok in [
            "ep@example.org",
            "a.b+c@sub.example.org",
            "x@localhost",
            "u@[127.0.0.1]",
        ] {
            assert!(well_formed_email(ok), "{ok}");
        }
        for bad in [
            "notanemail",
            "not-an-email",
            "@example.org",
            "a@",
            "a b@x.org",
            "a@b..c",
            "a@-b.c",
            ".a@b.c",
        ] {
            assert!(!well_formed_email(bad), "{bad}");
        }
    }

    #[test]
    fn empty_body_reports_three_required_fields() {
        let err = validate(input(json!({})), &EmailConfig::cleared()).unwrap_err();
        assert_eq!(
            ids(err),
            vec![
                (
                    format!("{PUT_PREFIX}.fromAddress"),
                    "must not be blank".into()
                ),
                (format!("{PUT_PREFIX}.host"), "must not be blank".into()),
                (format!("{PUT_PREFIX}.port"), "must not be null".into()),
            ]
        );
    }

    #[test]
    fn port_range_and_from_format() {
        for p in [0, 70000] {
            let err = validate(
                input(json!({"host":"h","port":p,"fromAddress":"a@b.org"})),
                &EmailConfig::cleared(),
            )
            .unwrap_err();
            assert_eq!(
                ids(err),
                vec![(format!("{PUT_PREFIX}.port"), PORT_MESSAGE.into())]
            );
        }
        let err = validate(
            input(json!({"host":"h","port":25,"fromAddress":"nope"})),
            &EmailConfig::cleared(),
        )
        .unwrap_err();
        assert_eq!(
            ids(err),
            vec![(format!("{PUT_PREFIX}.fromAddress"), MALFORMED_EMAIL.into())]
        );
    }

    #[test]
    fn put_round_trips_and_keeps_omitted_password() {
        let stored = EmailConfig {
            password: Some("old".into()),
            ..EmailConfig::cleared()
        };
        let cfg = validate(
            input(
                json!({"enabled":true,"host":"h","port":2525,"fromAddress":"a@b.org",
                         "subjectPrefix":"[x]","startTlsEnabled":true}),
            ),
            &stored,
        )
        .unwrap();
        assert!(cfg.enabled && cfg.start_tls_enabled && !cfg.start_tls_required);
        assert_eq!(cfg.password.as_deref(), Some("old"));
        assert_eq!(cfg.redacted().password, None);
        let cfg = validate(
            input(json!({"host":"h","port":25,"fromAddress":"a@b.org","password":"new"})),
            &stored,
        )
        .unwrap();
        assert_eq!(cfg.password.as_deref(), Some("new"));
    }

    #[test]
    fn read_shapes() {
        assert_eq!(
            serde_json::to_value(EmailConfig::cleared()).unwrap(),
            json!({"enabled":false,"host":null,"port":0,"username":null,"password":null,
                   "fromAddress":null,"subjectPrefix":null,"startTlsEnabled":false,
                   "startTlsRequired":false,"sslOnConnectEnabled":false,
                   "sslServerIdentityCheckEnabled":false,"nexusTrustStoreEnabled":false})
        );
        let d = EmailConfig::install_default();
        assert_eq!((d.host.as_deref(), d.port), (Some("localhost"), 25));
    }

    #[test]
    fn message_has_oracle_subject_and_body() {
        let cfg = EmailConfig {
            from_address: Some("ep@example.org".into()),
            subject_prefix: Some("[ep]".into()),
            ..EmailConfig::cleared()
        };
        let raw = String::from_utf8(
            verification_message(&cfg, "to@example.org")
                .unwrap()
                .formatted(),
        )
        .unwrap();
        let lines: Vec<&str> = raw.split("\r\n").collect();
        assert!(lines.contains(&"From: ep@example.org"), "{raw}");
        assert!(lines.contains(&"To: to@example.org"), "{raw}");
        assert!(
            lines.contains(&"Subject: [ep] Email configuration verification"),
            "{raw}"
        );
        assert!(lines.contains(&"Verification successful"), "{raw}");
        let bare = EmailConfig {
            subject_prefix: None,
            ..cfg
        };
        assert_eq!(bare.verification_subject(), SUBJECT);
    }

    #[test]
    fn tls_flags_map_onto_lettre_modes() {
        let base = EmailConfig::cleared();
        assert!(matches!(tls_mode(&base, "h").unwrap(), Tls::None));
        let ssl = EmailConfig {
            ssl_on_connect_enabled: true,
            ..base.clone()
        };
        assert!(matches!(tls_mode(&ssl, "h").unwrap(), Tls::Wrapper(_)));
        let req = EmailConfig {
            start_tls_enabled: true,
            start_tls_required: true,
            ..base.clone()
        };
        assert!(matches!(tls_mode(&req, "h").unwrap(), Tls::Required(_)));
        let opp = EmailConfig {
            start_tls_enabled: true,
            ..base
        };
        assert!(matches!(
            tls_mode(&opp, "h").unwrap(),
            Tls::Opportunistic(_)
        ));
    }

    #[test]
    fn verify_result_shapes() {
        assert_eq!(verify_result(Ok(())).status(), StatusCode::OK);
        assert_eq!(
            verify_result(Err("x".into())).status(),
            StatusCode::BAD_REQUEST
        );
    }
}
