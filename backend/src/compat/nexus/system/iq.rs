//! IQ Server / Repository Firewall connection (REQ-NEXUS-SYSTEM-030):
//! `GET|PUT /v1/iq`, `POST /v1/iq/{enable,disable,verify-connection,
//! test-new-connection}`, `GET /v1/iq/capabilities` and
//! `POST /v1/iq/capabilities/test`.
//!
//! The fork has no IQ integration, so the configuration is one row of
//! `nexus_settings` (migration 600, key `iq`). The connection checks resolve
//! the configured host and, when it resolves and passes the SSRF settings,
//! ask the IQ Server for its applications (`/api/v2/applications`). A failure
//! is reported inside a 200 body, as Nexus does. Firewall and lifecycle are
//! never licensed here (`hasFirewall:false`, `licensedSolutions:[]`).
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
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{self, Violations};
use crate::compat::nexus::security::truststore;
use crate::compat::nexus::ssrf;
use crate::compat::nexus::system::status;

pub const IQ: &str = "/service/rest/v1/iq";
pub const ENABLE: &str = "/service/rest/v1/iq/enable";
pub const DISABLE: &str = "/service/rest/v1/iq/disable";
pub const VERIFY: &str = "/service/rest/v1/iq/verify-connection";
pub const TEST_NEW: &str = "/service/rest/v1/iq/test-new-connection";
pub const CAPABILITIES: &str = "/service/rest/v1/iq/capabilities";
pub const CAPABILITIES_TEST: &str = "/service/rest/v1/iq/capabilities/test";

/// Key of the configuration row in `nexus_settings`.
const SETTINGS_KEY: &str = "iq";
/// What a stored password reads as.
pub const PLACEHOLDER: &str = "#~NXRM~PLACEHOLDER~PASSWORD~#";
const PUT_PREFIX: &str = "IqConnectionXo.updateConfiguration.arg0";
const TEST_PREFIX: &str = "IqConnectionXo.testNewConnection.arg0";
const NOT_CONFIGURED: &str = "IQ Server is not configured";
/// IQ's default request timeout when none is configured.
const DEFAULT_TIMEOUT_SECONDS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AuthType {
    User,
    Pki,
}

/// The stored configuration (`IqConnectionXo` without the derived fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IqConfig {
    pub enabled: bool,
    pub show_link: bool,
    pub url: Option<String>,
    pub authentication_type: AuthType,
    pub username: Option<String>,
    pub password: Option<String>,
    pub use_trust_store_for_url: bool,
    pub timeout_seconds: Option<i64>,
    pub properties: Option<String>,
    pub fail_open_mode_enabled: bool,
}

impl IqConfig {
    /// What a never-configured server reports.
    fn unconfigured() -> Self {
        Self {
            enabled: false,
            show_link: false,
            url: None,
            authentication_type: AuthType::User,
            username: None,
            password: None,
            use_trust_store_for_url: false,
            timeout_seconds: None,
            properties: None,
            fail_open_mode_enabled: false,
        }
    }

    fn configured(&self) -> bool {
        self.url.as_deref().is_some_and(|u| !u.trim().is_empty())
    }

    /// The read shape, in canonical field order.
    fn read(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "showLink": self.show_link,
            "url": self.url,
            "authenticationType": self.authentication_type,
            "username": self.username,
            "password": self.password.as_ref().map(|_| PLACEHOLDER),
            "useTrustStoreForUrl": self.use_trust_store_for_url,
            "timeoutSeconds": self.timeout_seconds,
            "properties": self.properties,
            "failOpenModeEnabled": self.fail_open_mode_enabled,
            "licensedSolutions": [],
            "hasFirewall": false,
        })
    }
}

/// The `PUT` / test body: every field optional so validation can report them.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IqInput {
    enabled: Option<bool>,
    show_link: Option<bool>,
    url: Option<String>,
    authentication_type: Option<AuthType>,
    username: Option<String>,
    password: Option<String>,
    use_trust_store_for_url: Option<bool>,
    timeout_seconds: Option<i64>,
    properties: Option<String>,
    fail_open_mode_enabled: Option<bool>,
}

fn blank(s: Option<&str>) -> bool {
    s.is_none_or(|s| s.trim().is_empty())
}

/// Nexus stores `properties` as a Java properties text: a trailing newline
/// after any content, the empty string otherwise.
fn normalize_properties(p: Option<&str>) -> String {
    match p {
        None => String::new(),
        Some(p) if p.trim().is_empty() => String::new(),
        Some(p) if p.ends_with('\n') => p.to_string(),
        Some(p) => format!("{p}\n"),
    }
}

/// Bean validation and the replace-all semantics of `PUT`. A placeholder
/// password keeps the stored one.
fn validate(input: IqInput, prefix: &str, stored: &IqConfig) -> NexusResult<IqConfig> {
    let mut v = Violations::new(prefix);
    v.not_empty("url", input.url.as_deref());
    v.not_null("authenticationType", &input.authentication_type);
    if input.authentication_type != Some(AuthType::Pki) {
        let no_user = blank(input.username.as_deref());
        let no_password = blank(input.password.as_deref());
        if no_user {
            v.add(
                "username",
                "User Authentication method requires the username to be set.",
            );
        }
        if no_password {
            v.add(
                "password",
                "User Authentication method requires the password to be set.",
            );
        }
        if no_user || no_password {
            v.add("", "Authentication configuration is invalid.");
        }
    }
    v.finish()?;
    let auth = input.authentication_type.unwrap_or(AuthType::User);
    let (username, password) = match auth {
        AuthType::Pki => (None, None),
        AuthType::User => {
            let password = match input.password {
                Some(p) if p == PLACEHOLDER => stored.password.clone(),
                other => other,
            };
            (input.username, password)
        }
    };
    Ok(IqConfig {
        enabled: input.enabled.unwrap_or(false),
        show_link: input.show_link.unwrap_or(false),
        url: input.url,
        authentication_type: auth,
        username,
        password,
        use_trust_store_for_url: input.use_trust_store_for_url.unwrap_or(false),
        timeout_seconds: input.timeout_seconds,
        properties: Some(normalize_properties(input.properties.as_deref())),
        fail_open_mode_enabled: input.fail_open_mode_enabled.unwrap_or(false),
    })
}

pub async fn load(db: &StorePool) -> Result<IqConfig, arsenal_store::Error> {
    let row: Option<Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(SETTINGS_KEY)
            .fetch_optional(db)
            .await?;
    let mut config: IqConfig = row
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_else(IqConfig::unconfigured);
    config.password = crate::compat::nexus::sealed::open_opt(config.password);
    Ok(config)
}

async fn save(db: &StorePool, config: &IqConfig) -> Result<(), arsenal_store::Error> {
    store(db, config).await
}

/// Write `config`, its password sealed.
pub(crate) async fn store(db: &StorePool, config: &IqConfig) -> Result<(), arsenal_store::Error> {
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
        .route(IQ, get(get_iq).put(put_iq))
        .route(ENABLE, post(enable))
        .route(DISABLE, post(disable))
        .route(VERIFY, post(verify))
        .route(TEST_NEW, post(test_new))
        .route(CAPABILITIES, get(capabilities))
        .route(CAPABILITIES_TEST, post(capabilities_test))
}

async fn get_iq(State(state): State<SharedState>) -> NexusResult<Response> {
    let config = load(&state.db).await.map_err(db_error)?;
    Ok(json::pretty(&config.read()))
}

async fn put_iq(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let input: IqInput = json::parse(&body)?;
    let stored = load(&state.db).await.map_err(db_error)?;
    let config = validate(input, PUT_PREFIX, &stored)?;
    save(&state.db, &config).await.map_err(db_error)?;
    Ok(json::pretty(&config.read()))
}

async fn set_enabled(state: &SharedState, enabled: bool) -> NexusResult<Response> {
    let mut config = load(&state.db).await.map_err(db_error)?;
    if !config.configured() {
        return Err(NexusError::star_raw(
            StatusCode::BAD_REQUEST,
            NOT_CONFIGURED,
        ));
    }
    config.enabled = enabled;
    save(&state.db, &config).await.map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn enable(State(state): State<SharedState>) -> NexusResult<Response> {
    set_enabled(&state, true).await
}

async fn disable(State(state): State<SharedState>) -> NexusResult<Response> {
    set_enabled(&state, false).await
}

/// The outcome of a connection check.
#[derive(Debug, PartialEq, Eq)]
struct Probe {
    success: bool,
    reason: String,
    application_count: u64,
}

impl Probe {
    fn failed(reason: impl Into<String>) -> Self {
        Self {
            success: false,
            reason: reason.into(),
            application_count: 0,
        }
    }

    fn body(&self) -> Value {
        json!({
            "success": self.success,
            "reason": self.reason,
            "applicationCount": self.application_count,
        })
    }
}

/// The failure text of a host that does not resolve.
fn unknown_host(host: &str) -> String {
    format!("Unknown host: {host}")
}

/// Resolve the host, judge it against the SSRF settings and list the IQ
/// Server's applications.
async fn probe(db: &StorePool, config: &IqConfig) -> Probe {
    let Some(url) = config.url.as_deref().map(str::trim) else {
        return Probe::failed(NOT_CONFIGURED);
    };
    let parsed = match reqwest::Url::parse(url) {
        Ok(u) => u,
        Err(err) => return Probe::failed(format!("Invalid URL: {url}: {err}")),
    };
    let Some(host) = ssrf::host_of(url) else {
        return Probe::failed(format!("Invalid URL: {url}"));
    };
    let port = parsed.port_or_known_default().unwrap_or(443);
    let timeout = Duration::from_secs(
        config
            .timeout_seconds
            .and_then(|t| u64::try_from(t).ok())
            .filter(|t| *t > 0)
            .unwrap_or(DEFAULT_TIMEOUT_SECONDS),
    );
    let resolved = tokio::time::timeout(timeout, tokio::net::lookup_host((host.as_str(), port)))
        .await
        .ok()
        .and_then(Result::ok)
        .is_some_and(|mut addrs| addrs.next().is_some());
    if !resolved {
        return Probe::failed(unknown_host(&host));
    }
    if let Err(block) = ssrf::check_host(db, url).await {
        return Probe::failed(block.message());
    }
    // Resolve through the SSRF guard (with the Nexus allow-list) so the
    // connection cannot re-resolve to an address `check_host` refused, and
    // follow no redirect to a literal internal address.
    let mut builder = crate::services::http_client::plain_client_builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(crate::services::ssrf_dns::ssrf_guard_resolver());
    if config.use_trust_store_for_url {
        for cert in truststore::roots() {
            builder = builder.add_root_certificate(cert);
        }
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(err) => return Probe::failed(err.to_string()),
    };
    let target = format!("{}/api/v2/applications", url.trim_end_matches('/'));
    let mut request = client.get(&target);
    if config.authentication_type == AuthType::User {
        request = request.basic_auth(
            config.username.clone().unwrap_or_default(),
            config.password.clone(),
        );
    }
    match request.send().await {
        Err(err) => Probe::failed(err.to_string()),
        Ok(resp) if !resp.status().is_success() => Probe::failed(format!(
            "Unexpected response from IQ Server: {}",
            resp.status()
        )),
        Ok(resp) => match resp.json::<Value>().await {
            Ok(body) => Probe {
                success: true,
                reason: String::new(),
                application_count: body
                    .get("applications")
                    .and_then(Value::as_array)
                    .map_or(0, |a| a.len() as u64),
            },
            Err(err) => Probe::failed(err.to_string()),
        },
    }
}

async fn verify(State(state): State<SharedState>) -> NexusResult<Response> {
    let config = load(&state.db).await.map_err(db_error)?;
    let result = if config.configured() {
        probe(&state.db, &config).await
    } else {
        Probe::failed(NOT_CONFIGURED)
    };
    Ok(json::pretty(&result.body()))
}

async fn test_new(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let input: IqInput = json::parse(&body)?;
    let stored = load(&state.db).await.map_err(db_error)?;
    let config = validate(input, TEST_PREFIX, &stored)?;
    Ok(json::pretty(&probe(&state.db, &config).await.body()))
}

/// `{hasFirewall, hasLifecycle, connected, url, deploymentId}`: nothing is
/// licensed, `connected` is the outcome of a connection check.
async fn capabilities_of(state: &SharedState, config: &IqConfig) -> NexusResult<Response> {
    let connected = config.configured() && probe(&state.db, config).await.success;
    let node = status::node_id(&state.db).await.map_err(db_error)?;
    Ok(json::pretty(&json!({
        "hasFirewall": false,
        "hasLifecycle": false,
        "connected": connected,
        "url": config.url,
        "deploymentId": node,
    })))
}

async fn capabilities(State(state): State<SharedState>) -> NexusResult<Response> {
    let config = load(&state.db).await.map_err(db_error)?;
    capabilities_of(&state, &config).await
}

async fn capabilities_test(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let input: IqInput = json::parse(&body)?;
    let stored = load(&state.db).await.map_err(db_error)?;
    let config = validate(input, TEST_PREFIX, &stored)?;
    capabilities_of(&state, &config).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn input(v: Value) -> IqInput {
        serde_json::from_value(v).unwrap()
    }

    fn ids(err: NexusError) -> Vec<(String, String)> {
        let mut v: Vec<_> = err
            .into_entries()
            .into_iter()
            .map(|e| (e.id, e.message))
            .collect();
        v.sort();
        v
    }

    fn sorted(v: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut v: Vec<_> = v
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        v.sort();
        v
    }

    const USER_MSG: &str = "User Authentication method requires the username to be set.";
    const PASS_MSG: &str = "User Authentication method requires the password to be set.";
    const INVALID: &str = "Authentication configuration is invalid.";

    #[test]
    fn user_auth_without_url_or_credentials() {
        let err = validate(
            input(json!({"enabled":false,"authenticationType":"USER"})),
            PUT_PREFIX,
            &IqConfig::unconfigured(),
        )
        .unwrap_err();
        let p = PUT_PREFIX;
        assert_eq!(
            ids(err),
            sorted(&[
                (&format!("{p}.url"), "must not be empty"),
                (&format!("{p}.username"), USER_MSG),
                (&format!("{p}.password"), PASS_MSG),
                (p, INVALID),
            ])
        );
    }

    #[test]
    fn missing_auth_type_still_needs_credentials() {
        let err = validate(
            input(json!({"url":"https://x.invalid"})),
            PUT_PREFIX,
            &IqConfig::unconfigured(),
        )
        .unwrap_err();
        let p = PUT_PREFIX;
        assert_eq!(
            ids(err),
            sorted(&[
                (&format!("{p}.authenticationType"), "must not be null"),
                (&format!("{p}.username"), USER_MSG),
                (&format!("{p}.password"), PASS_MSG),
                (p, INVALID),
            ])
        );
    }

    #[test]
    fn round_trip_reads_placeholder_and_newline() {
        let c = validate(
            input(
                json!({"enabled":false,"url":"https://h","authenticationType":"USER",
                "username":"u","password":"p","showLink":true,"useTrustStoreForUrl":true,
                "timeoutSeconds":17,"properties":"a=b","failOpenModeEnabled":true}),
            ),
            PUT_PREFIX,
            &IqConfig::unconfigured(),
        )
        .unwrap();
        assert_eq!(c.password.as_deref(), Some("p"));
        assert_eq!(
            c.read(),
            json!({"enabled":false,"showLink":true,"url":"https://h","authenticationType":"USER",
                "username":"u","password":PLACEHOLDER,"useTrustStoreForUrl":true,"timeoutSeconds":17,
                "properties":"a=b\n","failOpenModeEnabled":true,"licensedSolutions":[],"hasFirewall":false})
        );
        // the placeholder keeps the stored password
        let again = validate(
            input(
                json!({"url":"https://h","authenticationType":"USER","username":"u",
                "password":PLACEHOLDER}),
            ),
            PUT_PREFIX,
            &c,
        )
        .unwrap();
        assert_eq!(again.password.as_deref(), Some("p"));
    }

    #[test]
    fn pki_replaces_everything_with_defaults() {
        let c = validate(
            input(
                json!({"enabled":false,"url":"https://h","authenticationType":"PKI",
                "username":"u","password":"p"}),
            ),
            PUT_PREFIX,
            &IqConfig::unconfigured(),
        )
        .unwrap();
        assert_eq!(
            c.read(),
            json!({"enabled":false,"showLink":false,"url":"https://h","authenticationType":"PKI",
                "username":null,"password":null,"useTrustStoreForUrl":false,"timeoutSeconds":null,
                "properties":"","failOpenModeEnabled":false,"licensedSolutions":[],"hasFirewall":false})
        );
    }

    #[test]
    fn properties_text() {
        assert_eq!(normalize_properties(None), "");
        assert_eq!(normalize_properties(Some("  ")), "");
        assert_eq!(normalize_properties(Some("a=b")), "a=b\n");
        assert_eq!(normalize_properties(Some("a=b\n")), "a=b\n");
    }

    #[test]
    fn unconfigured_reads_empty_url() {
        let c = IqConfig::unconfigured();
        assert!(!c.configured());
        assert_eq!(c.read()["url"], Value::Null);
        assert_eq!(c.read()["password"], Value::Null);
    }

    #[test]
    fn failure_body_shape() {
        assert_eq!(
            Probe::failed(unknown_host("h.invalid")).body(),
            json!({"success":false,"reason":"Unknown host: h.invalid","applicationCount":0})
        );
    }

    #[test]
    fn authz_rows() {
        use crate::compat::nexus::authz::ENDPOINTS;
        let perm = |m: &str, p: &str| {
            ENDPOINTS
                .iter()
                .find(|e| e.method == m && e.pattern == p)
                .and_then(|e| e.permission)
        };
        assert_eq!(perm("GET", IQ), Some("nexus:settings:read"));
        assert_eq!(perm("PUT", IQ), Some("nexus:settings:update"));
        assert_eq!(perm("POST", ENABLE), Some("nexus:settings:update"));
        assert_eq!(perm("POST", DISABLE), Some("nexus:settings:update"));
        assert_eq!(perm("POST", VERIFY), Some("nexus:settings:read"));
        assert_eq!(perm("POST", TEST_NEW), Some("nexus:settings:read"));
        assert_eq!(perm("GET", CAPABILITIES), Some("nexus:settings:read"));
        assert_eq!(perm("POST", CAPABILITIES_TEST), Some("nexus:settings:read"));
    }
}
