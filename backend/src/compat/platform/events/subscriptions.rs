//! Plan task 9.1: the webhook subscription document of the event service
//! (`$EV/subscriptions`), its validation and its masked read-out
//! (REQ-PLATFORM-006, 007, 010, 048).
//!
//! Pure: the routes (task 9.2) parse a body with [`Subscription::parse`],
//! run [`Subscription::validate`] and [`Subscription::check_handler_urls`],
//! and answer with [`Subscription::masked`]. Every refusal is a `400` in the
//! Artifactory error envelope (`errors[0].status` / `.message`).

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::compat::error::ArtifactoryError;

use super::domains;

/// Pattern of a subscription key.
pub const KEY_PATTERN: &str = "^[A-Za-z][A-Za-z0-9_-]+$";
/// Pattern of an event type, checked before the domain lookup.
pub const EVENT_TYPE_PATTERN: &str = "^[a-z][a-z_0-9]+$";
/// Longest accepted key (bounds the stored row and the URL).
pub const MAX_KEY_LEN: usize = 128;
/// Most event types one subscription may name (bounds the fan-out of
/// `/subscriptions/test`, review m10).
pub const MAX_EVENT_TYPES: usize = 100;
/// Most handlers one subscription may carry.
pub const MAX_HANDLERS: usize = 10;
/// Longest accepted handler URL (the native `webhooks.url` column).
pub const MAX_URL_LEN: usize = 2048;
/// HTTP methods a `custom-webhook` handler may use.
pub const CUSTOM_METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
/// Accepted `scope` values.
pub const SCOPES: [&str; 2] = ["local", "global"];

static KEY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(KEY_PATTERN).expect("key pattern"));
static EVENT_TYPE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(EVENT_TYPE_PATTERN).expect("event type pattern"));

fn yes() -> bool {
    true
}

fn local() -> String {
    "local".to_string()
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

fn post() -> String {
    "POST".to_string()
}

/// A webhook subscription as a client sends it.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Subscription {
    pub key: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub event_filter: EventFilter,
    #[serde(default)]
    pub handlers: Vec<Handler>,
    #[serde(default)]
    pub debug: bool,
    #[serde(default = "local")]
    pub scope: String,
}

/// What a subscription listens to.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct EventFilter {
    pub domain: String,
    #[serde(default)]
    pub event_types: Vec<String>,
    /// Stored as given (REQ-PLATFORM-006): a JSON object.
    #[serde(default = "empty_object")]
    pub criteria: Value,
}

/// A `name`/`value` pair (headers, named secrets).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct NameValue {
    pub name: String,
    #[serde(default)]
    pub value: String,
}

/// One delivery target.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "handler_type")]
pub enum Handler {
    #[serde(rename = "webhook")]
    Webhook(WebhookHandler),
    #[serde(rename = "custom-webhook")]
    Custom(CustomHandler),
}

/// A `webhook` handler: the platform's own JSON payload, optionally signed.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct WebhookHandler {
    pub url: String,
    /// Never echoed: [`Subscription::masked`] blanks it.
    #[serde(default)]
    pub secret: String,
    /// Set on read-outs when a secret is stored.
    #[serde(default)]
    pub secret_configured: bool,
    #[serde(default)]
    pub use_secret_for_signing: bool,
    #[serde(default)]
    pub custom_http_headers: Vec<NameValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
}

/// A `custom-webhook` handler: method, templated payload and headers kept
/// verbatim; named secrets are returned by name only (REQ-PLATFORM-007).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct CustomHandler {
    pub url: String,
    #[serde(default = "post")]
    pub method: String,
    #[serde(default)]
    pub payload: String,
    #[serde(default)]
    pub secrets: Vec<NameValue>,
    #[serde(default)]
    pub http_headers: Vec<NameValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
}

impl Handler {
    pub fn url(&self) -> &str {
        match self {
            Self::Webhook(h) => &h.url,
            Self::Custom(h) => &h.url,
        }
    }
}

fn bad(message: impl Into<String>) -> ArtifactoryError {
    ArtifactoryError::bad_request(message)
}

impl Subscription {
    /// Read a request body; a shape error is a `400`.
    pub fn parse(body: &[u8]) -> Result<Self, ArtifactoryError> {
        serde_json::from_slice(body).map_err(|e| bad(format!("invalid subscription document: {e}")))
    }

    /// Every check that needs no network, in the order the original
    /// reports them: key, domain, event types (pattern first, then the
    /// domain's catalogue), criteria, handlers.
    pub fn validate(&self) -> Result<(), ArtifactoryError> {
        validate_key(&self.key)?;
        if !SCOPES.contains(&self.scope.as_str()) {
            return Err(bad(format!("scope must be one of: {}", SCOPES.join(", "))));
        }
        self.event_filter.validate()?;
        if self.handlers.is_empty() {
            return Err(bad("handlers must not be empty"));
        }
        if self.handlers.len() > MAX_HANDLERS {
            return Err(bad(format!("at most {MAX_HANDLERS} handlers are allowed")));
        }
        for (i, h) in self.handlers.iter().enumerate() {
            validate_handler(i + 1, h)?;
        }
        Ok(())
    }

    /// Refuse a handler URL whose host does not resolve to an address the
    /// webhook SSRF policy allows (REQ-PLATFORM-010). Runs the fork's
    /// blocking resolver off the async runtime.
    pub async fn check_handler_urls(&self) -> Result<(), ArtifactoryError> {
        for (i, h) in self.handlers.iter().enumerate() {
            let url = h.url().to_string();
            let checked = tokio::task::spawn_blocking(move || {
                crate::api::validation::validate_outbound_webhook_url(&url, "Handler URL")?;
                ensure_resolves(&url)
            })
            .await
            .map_err(|e| {
                ArtifactoryError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
            })?;
            checked.map_err(|e| bad(format!("handler #{}: {}", i + 1, e.user_message())))?;
        }
        Ok(())
    }

    /// A replace of a read-out (review M6): a `webhook` handler that sends
    /// `secret: ""` with `secret_configured: true` keeps the secret stored
    /// for the handler at the same position, and a `custom-webhook` named
    /// secret sent without a value keeps the stored value of that name.
    /// `previous` is the stored `{"handlers": [...]}` of
    /// [`super::api::secret_values`].
    pub fn restore_secrets(&mut self, previous: Option<&Value>) {
        let Some(prev) = previous
            .and_then(|p| p.get("handlers"))
            .and_then(Value::as_array)
        else {
            return;
        };
        for (h, old) in self.handlers.iter_mut().zip(prev) {
            match h {
                Handler::Webhook(w) if w.secret.is_empty() && w.secret_configured => {
                    if let Some(s) = old.get("secret").and_then(Value::as_str) {
                        w.secret = s.to_string();
                    }
                }
                Handler::Custom(c) => {
                    for s in c.secrets.iter_mut().filter(|s| s.value.is_empty()) {
                        if let Some(v) = old
                            .get("secrets")
                            .and_then(|m| m.get(&s.name))
                            .and_then(Value::as_str)
                        {
                            s.value = v.to_string();
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The read-out: `webhook` secrets blanked with `secret_configured`,
    /// `custom-webhook` secrets reduced to their names.
    pub fn masked(&self) -> Value {
        let mut doc = serde_json::to_value(self).unwrap_or(Value::Null);
        let Some(handlers) = doc.get_mut("handlers").and_then(Value::as_array_mut) else {
            return doc;
        };
        for (h, src) in handlers.iter_mut().zip(&self.handlers) {
            match src {
                Handler::Webhook(w) => {
                    h["secret"] = Value::String(String::new());
                    // Derived from what is stored only: a client's own
                    // `secret_configured` never claims a secret (review M6).
                    h["secret_configured"] = Value::Bool(!w.secret.is_empty());
                }
                Handler::Custom(c) => {
                    h["secrets"] = Value::Array(
                        c.secrets
                            .iter()
                            .map(|s| serde_json::json!({ "name": s.name }))
                            .collect(),
                    );
                }
            }
        }
        doc
    }
}

/// The fork's URL check lets an unresolvable name through to connect time
/// (where its SSRF resolver refuses it); a subscription refuses it now.
fn ensure_resolves(url: &str) -> crate::error::Result<()> {
    use std::net::ToSocketAddrs;
    let unresolved = |host: &str| {
        crate::error::AppError::Validation(format!(
            "Handler URL host '{host}' could not be resolved"
        ))
    };
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| crate::error::AppError::Validation("Invalid Handler URL".into()))?;
    let host = parsed.host_str().unwrap_or_default().to_string();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    match (bare, port).to_socket_addrs() {
        Ok(addrs) if addrs.len() > 0 => Ok(()),
        _ => Err(unresolved(&host)),
    }
}

/// `key` must match [`KEY_PATTERN`] and be at most [`MAX_KEY_LEN`] long.
pub fn validate_key(key: &str) -> Result<(), ArtifactoryError> {
    if key.len() > MAX_KEY_LEN {
        return Err(bad(format!("key must be at most {MAX_KEY_LEN} characters")));
    }
    if !KEY_RE.is_match(key) {
        return Err(bad(format!("key must match: {KEY_PATTERN}")));
    }
    Ok(())
}

impl EventFilter {
    fn validate(&self) -> Result<(), ArtifactoryError> {
        let domain = domains::domain(&self.domain)
            .ok_or_else(|| bad(format!("domain '{}' is not supported", self.domain)))?;
        if self.event_types.is_empty() {
            return Err(bad("event types must not be empty"));
        }
        if self.event_types.len() > MAX_EVENT_TYPES {
            return Err(bad(format!(
                "at most {MAX_EVENT_TYPES} event types are allowed"
            )));
        }
        for (i, t) in self.event_types.iter().enumerate() {
            if !EVENT_TYPE_RE.is_match(t) {
                return Err(bad(format!(
                    "event type #{} must match: {EVENT_TYPE_PATTERN}",
                    i + 1
                )));
            }
        }
        if let Some(t) = self.event_types.iter().find(|t| !domain.supports(t)) {
            return Err(bad(format!(
                "event type '{t}' isn't supported by the domain '{}'",
                domain.name
            )));
        }
        if !self.criteria.is_object() {
            return Err(bad("criteria must be an object"));
        }
        Ok(())
    }
}

fn validate_names(n: usize, what: &str, pairs: &[NameValue]) -> Result<(), ArtifactoryError> {
    for (j, p) in pairs.iter().enumerate() {
        if p.name.trim().is_empty() {
            return Err(bad(format!("handler #{n}: {what} #{} needs a name", j + 1)));
        }
        if pairs[..j].iter().any(|q| q.name == p.name) {
            return Err(bad(format!("handler #{n}: duplicate {what} '{}'", p.name)));
        }
    }
    Ok(())
}

fn validate_handler(n: usize, h: &Handler) -> Result<(), ArtifactoryError> {
    if h.url().trim().is_empty() {
        return Err(bad(format!("handler #{n}: url is required")));
    }
    if h.url().len() > MAX_URL_LEN {
        return Err(bad(format!(
            "handler #{n}: url must be at most {MAX_URL_LEN} characters"
        )));
    }
    match h {
        Handler::Webhook(w) => validate_names(n, "header", &w.custom_http_headers),
        Handler::Custom(c) => {
            if !CUSTOM_METHODS.contains(&c.method.as_str()) {
                return Err(bad(format!(
                    "handler #{n}: method must be one of: {}",
                    CUSTOM_METHODS.join(", ")
                )));
            }
            validate_names(n, "header", &c.http_headers)?;
            validate_names(n, "secret", &c.secrets)
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use serde_json::json;

    fn doc() -> Value {
        json!({
            "key": "ep-wh_1",
            "description": "ep conformance",
            "enabled": true,
            "event_filter": {
                "domain": "artifact",
                "event_types": ["deployed"],
                "criteria": {"anyLocal": true, "anyRemote": false}
            },
            "handlers": [{
                "handler_type": "webhook",
                "url": "https://93.184.215.14/hook",
                "secret": "ep-s3cr3t",
                "use_secret_for_signing": true,
                "custom_http_headers": [{"name": "X-Ep", "value": "v1"}]
            }]
        })
    }

    fn parse(v: Value) -> Result<Subscription, ArtifactoryError> {
        Subscription::parse(v.to_string().as_bytes())
    }

    fn refusal(v: Value) -> String {
        let err = parse(v).and_then(|s| s.validate()).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(err.body()["errors"][0]["status"], 400);
        err.messages[0].clone()
    }

    #[test]
    fn a_valid_document_gets_the_defaults() {
        let s = parse(doc()).unwrap();
        s.validate().unwrap();
        assert!(!s.debug);
        assert_eq!(s.scope, "local");
        let min = json!({"key": "ab", "event_filter": {"domain": "docker", "event_types": ["pushed"]},
                         "handlers": [{"handler_type": "webhook", "url": "https://x.example"}]});
        let s = parse(min).unwrap();
        assert!(s.enabled);
        assert_eq!(s.event_filter.criteria, json!({}));
        s.validate().unwrap();
    }

    #[test]
    fn keys_follow_the_pattern() {
        for k in ["1bad", "a", "-a", "a b", "a.b", ""] {
            let mut d = doc();
            d["key"] = json!(k);
            assert!(refusal(d).contains("key must match"), "{k}");
        }
        let mut d = doc();
        d["key"] = json!("a".repeat(MAX_KEY_LEN + 1));
        assert!(refusal(d).contains("at most"));
        for k in ["ab", "A1", "plat-wh_x-123"] {
            assert!(validate_key(k).is_ok(), "{k}");
        }
    }

    #[test]
    fn unknown_domain_and_event_types_are_refused() {
        let mut d = doc();
        d["event_filter"]["domain"] = json!("nosuchdomain");
        assert!(refusal(d).contains("domain"));
        let mut d = doc();
        d["event_filter"]["event_types"] = json!(["nosuchevent"]);
        assert!(refusal(d).contains("isn't supported by the domain"));
        let mut d = doc();
        d["event_filter"]["event_types"] = json!([]);
        assert!(refusal(d).contains("must not be empty"));
        let mut d = doc();
        d["event_filter"]["criteria"] = json!([1]);
        assert!(refusal(d).contains("criteria"));
    }

    #[test]
    fn docker_types_pattern_is_checked_before_support() {
        let mut d = doc();
        d["event_filter"]["domain"] = json!("docker");
        d["event_filter"]["event_types"] = json!(["pushed", "deleted"]);
        parse(d.clone()).unwrap().validate().unwrap();
        d["event_filter"]["event_types"] = json!(["pushed", "ep_bogus"]);
        assert!(refusal(d.clone()).contains("isn't supported by the domain"));
        d["event_filter"]["event_types"] = json!(["Ep-Bad", "ep_bogus"]);
        assert_eq!(
            refusal(d.clone()),
            format!("event type #1 must match: {EVENT_TYPE_PATTERN}")
        );
        d["event_filter"]["event_types"] = json!(["pushed", "Ep-Bad"]);
        assert!(refusal(d).starts_with("event type #2 must match"));
    }

    #[test]
    fn handlers_are_required_and_checked() {
        let mut d = doc();
        d["handlers"] = json!([]);
        assert!(refusal(d).contains("handlers must not be empty"));
        let mut d = doc();
        d["handlers"][0]["url"] = json!(" ");
        assert!(refusal(d).contains("url is required"));
        let mut d = doc();
        d["handlers"][0]["url"] = json!(format!("https://x.example/{}", "a".repeat(MAX_URL_LEN)));
        assert!(refusal(d).contains("at most"));
        let mut d = doc();
        d["handlers"][0]["custom_http_headers"] = json!([{"name": "", "value": "x"}]);
        assert!(refusal(d).contains("needs a name"));
        let mut d = doc();
        d["handlers"] = json!([{"handler_type": "custom-webhook", "url": "https://x.example",
                                "method": "TRACE"}]);
        assert!(refusal(d).contains("method"));
        let mut d = doc();
        d["handlers"] = json!([{"handler_type": "custom-webhook", "url": "https://x.example",
                                "secrets": [{"name": "a", "value": "1"}, {"name": "a", "value": "2"}]}]);
        assert!(refusal(d).contains("duplicate secret"));
        let mut d = doc();
        d["handlers"] = Value::Array(vec![doc()["handlers"][0].clone(); MAX_HANDLERS + 1]);
        assert!(refusal(d).contains("at most"));
        let mut d = doc();
        d["scope"] = json!("planet");
        assert!(refusal(d).contains("scope"));
    }

    #[test]
    fn shape_errors_are_bad_requests() {
        for v in [
            json!({"key": "ab"}),
            json!({"key": "ab", "event_filter": {"domain": "artifact"},
                   "handlers": [{"handler_type": "carrier-pigeon", "url": "x"}]}),
            json!([1, 2]),
        ] {
            assert_eq!(parse(v).unwrap_err().status, StatusCode::BAD_REQUEST);
        }
        assert_eq!(
            Subscription::parse(b"{not json").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn webhook_secret_is_masked() {
        let out = parse(doc()).unwrap().masked();
        let h = &out["handlers"][0];
        assert_eq!(h["handler_type"], "webhook");
        assert_eq!(h["secret"], "");
        assert_eq!(h["secret_configured"], true);
        assert_eq!(h["use_secret_for_signing"], true);
        assert_eq!(h["custom_http_headers"][0]["value"], "v1");
        assert_eq!(out["event_filter"]["criteria"]["anyRemote"], false);
        assert_eq!(out["debug"], false);
        assert_eq!(out["scope"], "local");
        assert!(!out.to_string().contains("ep-s3cr3t"));

        let mut d = doc();
        d["handlers"][0]["secret"] = json!("");
        let out = parse(d).unwrap().masked();
        assert_eq!(out["handlers"][0]["secret_configured"], false);
    }

    /// Review M6: PUT of a GET'd document keeps the stored secret; without
    /// one stored, `secret_configured: true` claims nothing.
    #[test]
    fn a_put_of_the_read_out_keeps_the_secret() {
        let stored = parse(doc()).unwrap();
        let previous = super::super::api::secret_values(&stored);
        let read_out = stored.masked();
        let mut again: Subscription = Subscription::parse(read_out.to_string().as_bytes()).unwrap();
        again.restore_secrets(previous.as_ref());
        assert_eq!(
            again.handlers,
            stored
                .handlers
                .iter()
                .cloned()
                .map(|h| match h {
                    Handler::Webhook(mut w) => {
                        w.secret_configured = true;
                        Handler::Webhook(w)
                    }
                    other => other,
                })
                .collect::<Vec<_>>()
        );
        assert_eq!(again.masked()["handlers"][0]["secret_configured"], true);
        assert!(super::super::api::signing_secret(&again.handlers[0]).is_some());

        let mut fresh: Subscription = Subscription::parse(read_out.to_string().as_bytes()).unwrap();
        fresh.restore_secrets(None);
        assert_eq!(fresh.masked()["handlers"][0]["secret_configured"], false);
        assert!(super::super::api::signing_secret(&fresh.handlers[0]).is_none());

        // An explicit new secret wins over the stored one.
        let mut d = read_out.clone();
        d["handlers"][0]["secret"] = json!("new-one");
        let mut changed = Subscription::parse(d.to_string().as_bytes()).unwrap();
        changed.restore_secrets(previous.as_ref());
        assert_eq!(
            super::super::api::signing_secret(&changed.handlers[0]),
            Some("new-one")
        );
    }

    #[test]
    fn a_custom_secret_without_a_value_keeps_the_stored_one() {
        let mut s: Subscription = Subscription::parse(
            json!({
                "key": "ab", "event_filter": {"domain": "artifact", "event_types": ["deployed"]},
                "handlers": [{"handler_type": "custom-webhook", "url": "https://x.example",
                              "secrets": [{"name": "tok"}, {"name": "new", "value": "n"}]}]
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        s.restore_secrets(Some(&json!({"handlers": [{"secrets": {"tok": "old"}}]})));
        let Handler::Custom(c) = &s.handlers[0] else {
            panic!()
        };
        assert_eq!(c.secrets[0].value, "old");
        assert_eq!(c.secrets[1].value, "n");
    }

    #[test]
    fn custom_webhook_keeps_templates_and_hides_secret_values() {
        let mut d = doc();
        d["event_filter"]["event_types"] = json!(["deployed", "deleted"]);
        d["handlers"] = json!([{
            "handler_type": "custom-webhook", "url": "https://x.example", "method": "POST",
            "payload": "{\"repo\":\"{{ .data.repo_key }}\"}",
            "secrets": [{"name": "tok", "value": "ep-hidden-value"}],
            "http_headers": [{"name": "Authorization", "value": "Bearer {{ .secrets.tok }}"}]
        }]);
        let s = parse(d).unwrap();
        s.validate().unwrap();
        let out = s.masked();
        let h = &out["handlers"][0];
        assert_eq!(h["handler_type"], "custom-webhook");
        assert_eq!(h["method"], "POST");
        assert_eq!(h["payload"], "{\"repo\":\"{{ .data.repo_key }}\"}");
        assert_eq!(h["http_headers"][0]["value"], "Bearer {{ .secrets.tok }}");
        assert_eq!(h["secrets"], json!([{"name": "tok"}]));
        assert!(!out.to_string().contains("ep-hidden-value"));
    }

    #[tokio::test]
    async fn handler_urls_must_reach_a_public_address() {
        for url in [
            "https://ep-no-such-host.invalid/hook",
            "http://127.0.0.1/hook",
            "http://169.254.169.254/latest",
            "ftp://93.184.215.14/x",
        ] {
            let mut d = doc();
            d["handlers"][0]["url"] = json!(url);
            let err = parse(d).unwrap().check_handler_urls().await.unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{url}");
            assert!(err.messages[0].starts_with("handler #1"), "{url}");
        }
        parse(doc()).unwrap().check_handler_urls().await.unwrap();
    }
}
