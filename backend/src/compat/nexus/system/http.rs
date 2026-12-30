//! `GET|PUT|DELETE /v1/http`: the HTTP system settings (outbound proxy,
//! user-agent suffix, timeout, retries) (REQ-NEXUS-SYSTEM-013, 014).
//!
//! Stored as one row of `nexus_settings` (migration 600, key `http`); no row
//! means the defaults `DELETE` also restores. Proxy passwords are kept in the
//! row and read back as `"****"`; a `PUT` that sends the mask back keeps the
//! stored password.
//!
//! The settings feed proxy repositories: [`apply_instance_proxy`] turns a
//! repository on the fork's `inherit` egress mode into an explicit proxy
//! client when an instance proxy is enabled (hook in
//! `ProxyService::client_for`). Differences from Nexus: one proxy per client
//! (`httpsProxy` when enabled, else `httpProxy`), Basic proxy auth only (the
//! NTLM host/domain are stored, not used), and a change reaches an already
//! cached repository client within the egress cache's 60 s TTL.
//!
//! Privileges come from `authz::ENDPOINTS` (`nexus:settings:read|update`).

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde::{Deserialize, Serialize};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{self, Violations};
use crate::services::egress_proxy::{EgressProxyConfig, EgressProxyMode};

pub const HTTP: &str = "/service/rest/v1/http";

const SETTINGS_KEY: &str = "http";
const PREFIX: &str = "HttpSettingsXo.updateHttpSettings.arg0";
const PROXY_PREFIX: &str = "ProxySettingsXo.updateHttpSettings.arg0";
const PORT_MESSAGE: &str = "Invalid port number. Valid port numbers from 1 to 65535.";
const MASK: &str = "****";
const NOT_NULL: &str = "must not be null";

/// `AuthenticationSettingsXo`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthInfo {
    pub enabled: bool,
    pub username: String,
    pub password: String,
    pub ntlm_host: String,
    pub ntlm_domain: String,
}

/// `ProxySettingsXo` (the port is a string, as Nexus has it).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxySettings {
    pub enabled: bool,
    pub host: String,
    pub port: String,
    pub auth_info: AuthInfo,
}

/// `HttpSettingsXo`, in canonical field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpSettings {
    pub non_proxy_hosts: Vec<String>,
    pub user_agent: String,
    pub timeout: i64,
    pub retries: i64,
    pub http_proxy: ProxySettings,
    pub https_proxy: ProxySettings,
}

impl Default for HttpSettings {
    fn default() -> Self {
        Self {
            non_proxy_hosts: Vec::new(),
            user_agent: String::new(),
            timeout: 20,
            retries: 2,
            http_proxy: ProxySettings::default(),
            https_proxy: ProxySettings::default(),
        }
    }
}

fn mask(p: &ProxySettings) -> ProxySettings {
    let mut p = p.clone();
    if !p.auth_info.password.is_empty() {
        p.auth_info.password = MASK.into();
    }
    p
}

impl HttpSettings {
    /// The read shape: stored passwords masked.
    fn masked(&self) -> Self {
        Self {
            http_proxy: mask(&self.http_proxy),
            https_proxy: mask(&self.https_proxy),
            ..self.clone()
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthInput {
    enabled: Option<bool>,
    username: Option<String>,
    password: Option<String>,
    ntlm_host: Option<String>,
    ntlm_domain: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProxyInput {
    enabled: Option<bool>,
    host: Option<String>,
    port: Option<serde_json::Value>,
    auth_info: Option<AuthInput>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpInput {
    non_proxy_hosts: Option<Vec<String>>,
    user_agent: Option<String>,
    timeout: Option<i64>,
    retries: Option<i64>,
    http_proxy: Option<ProxyInput>,
    https_proxy: Option<ProxyInput>,
}

/// The port as the string Nexus stores (a JSON number is accepted too).
fn port_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `@PortNumber` as Nexus applies it to an enabled proxy.
fn valid_port(port: &str) -> bool {
    port.trim()
        .parse::<u32>()
        .is_ok_and(|p| (1..=65535).contains(&p))
}

fn range(v: &mut Violations, field: &str, value: Option<i64>, min: i64, max: i64) {
    match value {
        None => {
            v.add(&format!("{PREFIX}.{field}"), NOT_NULL);
        }
        Some(x) if x < min => {
            v.add(
                &format!("{PREFIX}.{field}"),
                format!("must be greater than or equal to {min}"),
            );
        }
        Some(x) if x > max => {
            v.add(
                &format!("{PREFIX}.{field}"),
                format!("must be less than or equal to {max}"),
            );
        }
        Some(_) => {}
    }
}

/// Validates one proxy object and builds its stored shape (`stored` supplies
/// the password when the mask comes back).
fn proxy(
    v: &mut Violations,
    field: &str,
    input: Option<ProxyInput>,
    stored: &ProxySettings,
) -> Option<ProxySettings> {
    let Some(p) = input else {
        v.add(&format!("{PREFIX}.{field}"), NOT_NULL);
        return None;
    };
    let base = format!("{PREFIX}.{field}");
    for (name, missing) in [
        ("enabled", p.enabled.is_none()),
        ("host", p.host.is_none()),
        ("port", p.port.is_none()),
        ("authInfo", p.auth_info.is_none()),
    ] {
        if missing {
            v.add(&format!("{base}.{name}"), NOT_NULL);
        }
    }
    let enabled = p.enabled.unwrap_or(false);
    let port = p.port.as_ref().map(port_text).unwrap_or_default();
    if enabled && !valid_port(&port) {
        v.add(&format!("{PROXY_PREFIX}.{field}"), PORT_MESSAGE);
    }
    let a = p.auth_info.unwrap_or_default();
    let password = match a.password {
        Some(pw) if pw == MASK => stored.auth_info.password.clone(),
        other => other.unwrap_or_default(),
    };
    Some(ProxySettings {
        enabled,
        host: p.host.unwrap_or_default(),
        port,
        auth_info: AuthInfo {
            enabled: a.enabled.unwrap_or(false),
            username: a.username.unwrap_or_default(),
            password,
            ntlm_host: a.ntlm_host.unwrap_or_default(),
            ntlm_domain: a.ntlm_domain.unwrap_or_default(),
        },
    })
}

/// Bean validation of a `PUT` body: the stored shape or the 400 array.
fn validate(input: HttpInput, stored: &HttpSettings) -> NexusResult<HttpSettings> {
    // Full ids: the port violation lives under another model's prefix.
    let mut v = Violations::new("");
    range(&mut v, "retries", input.retries, 0, 10);
    if input.user_agent.is_none() {
        v.add(&format!("{PREFIX}.userAgent"), NOT_NULL);
    }
    range(&mut v, "timeout", input.timeout, 1, 3600);
    let http_proxy = proxy(&mut v, "httpProxy", input.http_proxy, &stored.http_proxy);
    let https_proxy = proxy(&mut v, "httpsProxy", input.https_proxy, &stored.https_proxy);
    v.finish()?;
    Ok(HttpSettings {
        non_proxy_hosts: input.non_proxy_hosts.unwrap_or_default(),
        user_agent: input.user_agent.unwrap_or_default(),
        timeout: input.timeout.unwrap_or_default(),
        retries: input.retries.unwrap_or_default(),
        http_proxy: http_proxy.unwrap_or_default(),
        https_proxy: https_proxy.unwrap_or_default(),
    })
}

/// The stored settings (the defaults when none were stored).
pub async fn load(db: &StorePool) -> Result<HttpSettings, arsenal_store::Error> {
    let row: Option<serde_json::Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(SETTINGS_KEY)
            .fetch_optional(db)
            .await?;
    let mut settings: HttpSettings = row
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    for p in [&mut settings.http_proxy, &mut settings.https_proxy] {
        p.auth_info.password = crate::compat::nexus::sealed::open(&p.auth_info.password);
    }
    Ok(settings)
}

async fn save(db: &StorePool, settings: &HttpSettings) -> Result<(), arsenal_store::Error> {
    store(db, settings).await
}

/// Write `settings`, the proxy passwords sealed.
pub(crate) async fn store(
    db: &StorePool,
    settings: &HttpSettings,
) -> Result<(), arsenal_store::Error> {
    let mut settings = settings.clone();
    for p in [&mut settings.http_proxy, &mut settings.https_proxy] {
        p.auth_info.password = crate::compat::nexus::sealed::seal(&p.auth_info.password);
    }
    let settings = &settings;
    arsenal_store::query(
        "INSERT INTO nexus_settings (key, value, updated_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(SETTINGS_KEY)
    .bind(serde_json::to_value(settings).unwrap_or_default())
    .execute(db)
    .await?;
    Ok(())
}

fn db_error(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

pub fn routes() -> Router<SharedState> {
    Router::new().route(HTTP, get(get_http).put(put_http).delete(delete_http))
}

async fn get_http(State(state): State<SharedState>) -> NexusResult<Response> {
    let settings = load(&state.db).await.map_err(db_error)?;
    Ok(json::pretty(&settings.masked()))
}

async fn put_http(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let input: HttpInput = json::parse(&body)?;
    let stored = load(&state.db).await.map_err(db_error)?;
    let settings = validate(input, &stored)?;
    save(&state.db, &settings).await.map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_http(State(state): State<SharedState>) -> NexusResult<Response> {
    save(&state.db, &HttpSettings::default())
        .await
        .map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `http://[user:pass@]host:port` of an enabled proxy.
fn proxy_url(p: &ProxySettings) -> Option<String> {
    if !p.enabled || p.host.trim().is_empty() || !valid_port(&p.port) {
        return None;
    }
    let mut url = url::Url::parse(&format!("http://{}:{}", p.host.trim(), p.port.trim())).ok()?;
    if p.auth_info.enabled && !p.auth_info.username.is_empty() {
        url.set_username(&p.auth_info.username).ok()?;
        url.set_password(Some(&p.auth_info.password)).ok()?;
    }
    Some(url.as_str().trim_end_matches('/').to_string())
}

/// Nexus `nonProxyHosts` patterns (`*.example.org`) as a `NO_PROXY` list
/// (`.example.org`).
fn no_proxy_list(hosts: &[String]) -> Option<String> {
    let list: Vec<String> = hosts
        .iter()
        .map(|h| h.trim())
        .filter(|h| !h.is_empty())
        .map(|h| match h.strip_prefix("*.") {
            Some(rest) => format!(".{rest}"),
            None => h.to_string(),
        })
        .collect();
    (!list.is_empty()).then(|| list.join(","))
}

/// The explicit egress configuration the instance proxy implies, if any.
pub fn instance_proxy(settings: &HttpSettings) -> Option<EgressProxyConfig> {
    let url = proxy_url(&settings.https_proxy).or_else(|| proxy_url(&settings.http_proxy))?;
    Some(EgressProxyConfig {
        mode: EgressProxyMode::Explicit,
        proxy_url: Some(url),
        no_proxy: no_proxy_list(&settings.non_proxy_hosts),
    })
}

/// A repository on `inherit` goes through the instance proxy when one is
/// enabled; every other configuration is returned unchanged.
pub async fn apply_instance_proxy(db: &StorePool, config: EgressProxyConfig) -> EgressProxyConfig {
    if config.mode != EgressProxyMode::Inherit {
        return config;
    }
    match load(db).await {
        Ok(settings) => instance_proxy(&settings).unwrap_or(config),
        Err(_) => config,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input(v: serde_json::Value) -> HttpInput {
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

    fn off() -> serde_json::Value {
        json!({"enabled":false,"host":"","port":"","authInfo":{"enabled":false,"username":"",
               "password":"","ntlmHost":"","ntlmDomain":""}})
    }

    #[test]
    fn defaults_read_shape() {
        assert_eq!(
            serde_json::to_value(HttpSettings::default().masked()).unwrap(),
            json!({"nonProxyHosts":[],"userAgent":"","timeout":20,"retries":2,
                   "httpProxy":off(),"httpsProxy":off()})
        );
    }

    #[test]
    fn empty_body_names_each_required_field() {
        let err = validate(input(json!({})), &HttpSettings::default()).unwrap_err();
        let mut want: Vec<_> = ["retries", "userAgent", "timeout", "httpProxy", "httpsProxy"]
            .iter()
            .map(|f| (format!("{PREFIX}.{f}"), NOT_NULL.to_string()))
            .collect();
        want.sort();
        assert_eq!(ids(err), want);
    }

    #[test]
    fn ranges() {
        let body = |t: i64, r: i64| {
            input(
                json!({"userAgent":"x","timeout":t,"retries":r,"httpProxy":off(),"httpsProxy":off()}),
            )
        };
        let err = validate(body(0, 11), &HttpSettings::default()).unwrap_err();
        assert_eq!(
            ids(err),
            vec![
                (
                    format!("{PREFIX}.retries"),
                    "must be less than or equal to 10".into()
                ),
                (
                    format!("{PREFIX}.timeout"),
                    "must be greater than or equal to 1".into()
                ),
            ]
        );
        let err = validate(body(3601, -1), &HttpSettings::default()).unwrap_err();
        assert_eq!(
            ids(err),
            vec![
                (
                    format!("{PREFIX}.retries"),
                    "must be greater than or equal to 0".into()
                ),
                (
                    format!("{PREFIX}.timeout"),
                    "must be less than or equal to 3600".into()
                ),
            ]
        );
        assert!(validate(body(1, 10), &HttpSettings::default()).is_ok());
        assert!(validate(body(3600, 0), &HttpSettings::default()).is_ok());
    }

    #[test]
    fn enabled_proxy_port() {
        for port in [json!("notaport"), json!(""), json!("0"), json!("65536")] {
            let mut p = off();
            p["enabled"] = json!(true);
            p["host"] = json!("h");
            p["port"] = port;
            let err = validate(
                input(json!({"userAgent":"x","timeout":5,"retries":1,"httpProxy":p,"httpsProxy":off()})),
                &HttpSettings::default(),
            )
            .unwrap_err();
            assert_eq!(
                ids(err),
                vec![(format!("{PROXY_PREFIX}.httpProxy"), PORT_MESSAGE.into())]
            );
        }
        // A disabled proxy's port is not checked; a numeric port is kept as text.
        let mut p = off();
        p["enabled"] = json!(true);
        p["host"] = json!("h");
        p["port"] = json!(3128);
        let s = validate(
            input(json!({"userAgent":"","timeout":5,"retries":1,"httpProxy":off(),"httpsProxy":p})),
            &HttpSettings::default(),
        )
        .unwrap();
        assert_eq!(s.https_proxy.port, "3128");
    }

    #[test]
    fn empty_proxy_object_reports_its_fields() {
        let err = validate(
            input(
                json!({"userAgent":"","timeout":5,"retries":1,"httpProxy":{},"httpsProxy":off()}),
            ),
            &HttpSettings::default(),
        )
        .unwrap_err();
        assert_eq!(ids(err).len(), 4);
    }

    #[test]
    fn passwords_masked_and_mask_keeps_stored() {
        let mut p = off();
        p["enabled"] = json!(true);
        p["host"] = json!("proxy.example.org");
        p["port"] = json!("3128");
        p["authInfo"] =
            json!({"enabled":true,"username":"u","password":"s3","ntlmHost":"","ntlmDomain":""});
        let body =
            json!({"userAgent":"a","timeout":5,"retries":1,"httpProxy":p,"httpsProxy":off()});
        let s = validate(input(body.clone()), &HttpSettings::default()).unwrap();
        assert_eq!(s.http_proxy.auth_info.password, "s3");
        assert_eq!(s.masked().http_proxy.auth_info.password, MASK);
        assert_eq!(s.masked().https_proxy.auth_info.password, "");
        assert!(s.non_proxy_hosts.is_empty());
        let mut again = body;
        again["httpProxy"]["authInfo"]["password"] = json!(MASK);
        let s2 = validate(input(again), &s).unwrap();
        assert_eq!(s2.http_proxy.auth_info.password, "s3");
    }

    #[test]
    fn instance_proxy_prefers_https_and_maps_non_proxy_hosts() {
        let mut s = HttpSettings::default();
        assert!(instance_proxy(&s).is_none());
        s.http_proxy = ProxySettings {
            enabled: true,
            host: "hp".into(),
            port: "3128".into(),
            auth_info: AuthInfo {
                enabled: true,
                username: "u@x".into(),
                password: "p:w".into(),
                ..AuthInfo::default()
            },
        };
        s.non_proxy_hosts = vec!["*.internal.example.com".into(), "a.example.org".into()];
        let c = instance_proxy(&s).unwrap();
        assert_eq!(c.mode, EgressProxyMode::Explicit);
        assert_eq!(c.proxy_url.as_deref(), Some("http://u%40x:p%3Aw@hp:3128"));
        assert_eq!(
            c.no_proxy.as_deref(),
            Some(".internal.example.com,a.example.org")
        );
        s.https_proxy = ProxySettings {
            enabled: true,
            host: "sp".into(),
            port: "8443".into(),
            auth_info: AuthInfo::default(),
        };
        assert_eq!(
            instance_proxy(&s).unwrap().proxy_url.as_deref(),
            Some("http://sp:8443")
        );
    }
}
