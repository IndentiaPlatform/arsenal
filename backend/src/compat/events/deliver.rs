//! The delivery worker: drains `compat_event_deliveries` (migration 1100)
//! and sends each queued event to its subscription's handlers
//! (REQ-INTEGRATIONS-006, -011, -034, -040, -041).
//!
//! - Predefined handler (`webhook`): `POST` of the envelope
//!   `{domain, event_type, data, subscription_key, jpd_origin, source}` as
//!   JSON, with the handler's `custom_http_headers`; `Content-Type` and
//!   `X-JFrog-Event-Auth` are always the platform's. With a `secret`, that
//!   header carries the lowercase hex HMAC-SHA256 of the body
//!   (`use_secret_for_signing:true`) or the secret itself; signing without a
//!   secret fails the delivery before anything is sent.
//! - Custom handler (`custom-webhook`): the handler `method` (default
//!   `POST`) to the literal `url`, `payload` and `http_headers` values
//!   rendered by [`super::template`] against the envelope plus `secrets`.
//!
//! One request per handler and event. A row is leased while it is sent
//! (`next_attempt_at` pushed out), so a second worker never sends it again;
//! a failed send is retried up to [`MAX_ATTEMPTS`] times.
//!
//! A handler URL on the platform's own origin (the `jpd_origin` the event
//! was recorded with) is delivered over the backend's own listener: the
//! outbound client's SSRF guard blocks loopback, and the platform calling
//! itself reaches nothing the subscription's owner (an admin) could not.
//! Every other URL goes through the SSRF-guarded webhook client.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arsenal_store::StorePool;
use reqwest::{Method, Url};
use serde_json::{json, Map, Value};

use super::template::{self, Context};
use crate::api::SharedState;
use crate::services::{http_client, webhook_secret_crypto, webhook_signing};

/// Sends per event before the row is marked `failed`.
pub const MAX_ATTEMPTS: i32 = 3;
/// How long a claimed row is hidden from other workers, in seconds.
const LEASE_SECS: f64 = 120.0;
/// Rows claimed per round.
const BATCH: i64 = 32;
/// Idle wait between empty rounds.
const POLL: Duration = Duration::from_secs(1);
/// Timeout of one handler request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// `.source` of every envelope.
pub const SOURCE: &str = "jfrog/jfrt@artifact-keeper";
/// The predefined handler's authentication header.
pub const AUTH_HEADER: &str = "X-JFrog-Event-Auth";

/// Start the worker once per process (no-op without a Tokio runtime and in
/// unit tests, which share one database queue).
pub fn start(state: &SharedState) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if cfg!(test) || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        STARTED.store(false, Ordering::SeqCst);
        return;
    };
    let worker = Worker::new(state.db.clone(), &state.config.bind_address);
    handle.spawn(worker.run());
}

/// One queued event, as claimed.
#[derive(Debug, Clone)]
pub struct Delivery {
    pub id: i64,
    pub subscription_key: String,
    pub domain: String,
    pub event_type: String,
    pub data: Value,
    pub attempts: i32,
    pub jpd_origin: Option<String>,
    /// Indexes of the handlers that already received this event (migration
    /// 1114): a retry sends only to the others.
    pub delivered: Vec<i32>,
}

impl Delivery {
    /// The delivered envelope.
    pub fn envelope(&self, origin: &str) -> Value {
        json!({
            "domain": self.domain,
            "event_type": self.event_type,
            "data": self.data,
            "subscription_key": self.subscription_key,
            "jpd_origin": origin,
            "source": SOURCE,
        })
    }
}

/// One HTTP request to send.
#[derive(Debug, Clone, PartialEq)]
pub struct Outbound {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What happened to a delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    /// Retry later (while attempts remain).
    Retry(String),
    /// Never retried.
    Fail(String),
}

fn name_value_pairs(handler: &Value, field: &str) -> Vec<(String, String)> {
    handler
        .get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|h| {
            let name = h.get("name")?.as_str()?.trim();
            let value = h.get("value").and_then(Value::as_str).unwrap_or("");
            (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
        })
        .collect()
}

fn handler_url(handler: &Value) -> Result<String, String> {
    handler
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "handler has no url".to_string())
}

/// The request of handler `handler` for `envelope`. `secrets` are the
/// handler's decrypted secrets by name (`""` = the predefined `secret`).
pub fn outbound(
    handler: &Value,
    envelope: &Value,
    secrets: &BTreeMap<String, String>,
) -> Result<Outbound, String> {
    let url = handler_url(handler)?;
    match handler
        .get("handler_type")
        .and_then(Value::as_str)
        .unwrap_or("webhook")
    {
        "webhook" => {
            let body = serde_json::to_vec(envelope).map_err(|e| e.to_string())?;
            let mut headers: Vec<(String, String)> =
                name_value_pairs(handler, "custom_http_headers")
                    .into_iter()
                    .filter(|(n, _)| {
                        !n.eq_ignore_ascii_case("content-type")
                            && !n.eq_ignore_ascii_case(AUTH_HEADER)
                    })
                    .collect();
            headers.push(("Content-Type".into(), "application/json".into()));
            let secret = secrets.get("").filter(|s| !s.is_empty());
            let signing = handler
                .get("use_secret_for_signing")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match (secret, signing) {
                (Some(s), true) => headers.push((
                    AUTH_HEADER.into(),
                    webhook_signing::compute_legacy_signature(s, &body),
                )),
                (Some(s), false) => headers.push((AUTH_HEADER.into(), s.clone())),
                (None, true) => return Err("signing requires a secret".into()),
                (None, false) => {}
            }
            Ok(Outbound {
                method: Method::POST,
                url,
                headers,
                body,
            })
        }
        "custom-webhook" => {
            let mut root = envelope.clone();
            let named: Map<String, Value> = secrets
                .iter()
                .filter(|(n, _)| !n.is_empty())
                .map(|(n, v)| (n.clone(), Value::String(v.clone())))
                .collect();
            root["secrets"] = Value::Object(named);
            let method = handler
                .get("method")
                .and_then(Value::as_str)
                .filter(|m| !m.is_empty())
                .unwrap_or("POST")
                .to_ascii_uppercase();
            let method = Method::from_bytes(method.as_bytes())
                .map_err(|_| format!("invalid handler method {method}"))?;
            let body = match handler.get("payload").and_then(Value::as_str) {
                Some(p) => template::render(p, &root, Context::Json)?.into_bytes(),
                None => Vec::new(),
            };
            let headers = name_value_pairs(handler, "http_headers")
                .into_iter()
                .map(|(n, v)| Ok((n, template::render(&v, &root, Context::Plain)?)))
                .collect::<Result<Vec<_>, String>>()?;
            Ok(Outbound {
                method,
                url,
                headers,
                body,
            })
        }
        other => Err(format!("handler type {other} is not supported")),
    }
}

/// Scheme, host and port of a URL (the port made explicit).
fn origin_of(url: &Url) -> Option<(String, String, u16)> {
    Some((
        url.scheme().to_string(),
        url.host_str()?.to_ascii_lowercase(),
        url.port_or_known_default()?,
    ))
}

/// The address the backend's own listener answers on.
pub fn own_listener(bind: &str) -> Option<SocketAddr> {
    let mut addr: SocketAddr = bind.parse().ok()?;
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr {
            SocketAddr::V4(_) => std::net::Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
        });
    }
    Some(addr)
}

/// When `url` is on the backend itself: the same request over the
/// backend's listener `own`, and the `Host` the original URL names.
///
/// The backend is the listener's own address (`http://<own>`, also as
/// `localhost`) or the operator's `external` URL (`AK_EXTERNAL_URL`), never
/// an origin derived from a request: a client-supplied `Host` or
/// `X-Forwarded-Host` must not be able to turn a handler's URL into a
/// delivery to the backend, carrying the handler's secret and auth headers
/// (review 2026-12-06, finding 5).
pub fn self_route(url: &Url, own: SocketAddr, external: Option<&str>) -> Option<(Url, String)> {
    let target = origin_of(url)?;
    let mut ours = vec![
        ("http".to_string(), own.ip().to_string(), own.port()),
        ("http".to_string(), "localhost".to_string(), own.port()),
    ];
    if let SocketAddr::V6(v6) = own {
        ours.push(("http".to_string(), format!("[{}]", v6.ip()), own.port()));
    }
    if let Some(ext) = external.and_then(|e| Url::parse(e).ok()) {
        ours.extend(origin_of(&ext));
    }
    if !ours.contains(&target) {
        return None;
    }
    let host = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str()?),
        None => url.host_str()?.to_string(),
    };
    let mut local = url.clone();
    local.set_scheme("http").ok()?;
    local.set_ip_host(own.ip()).ok()?;
    local.set_port(Some(own.port())).ok()?;
    Some((local, host))
}

/// The origin for `.jpd_origin` when the event did not record one.
fn fallback_origin(own: Option<SocketAddr>) -> String {
    crate::api::extractors::trusted_external_url()
        .map(|u| u.trim_end_matches('/').to_string())
        .or_else(|| own.map(|a| format!("http://{a}")))
        .unwrap_or_else(|| "http://localhost".into())
}

/// The draining loop and its HTTP clients.
pub struct Worker {
    db: StorePool,
    own: Option<SocketAddr>,
    outbound: reqwest::Client,
    local: reqwest::Client,
}

impl Worker {
    pub fn new(db: StorePool, bind: &str) -> Self {
        let local = http_client::plain_client_builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .expect("failed to build local event client");
        Self {
            db,
            own: own_listener(bind),
            outbound: http_client::webhook_client(),
            local,
        }
    }

    pub async fn run(self) {
        loop {
            match self.drain_once(None).await {
                Ok(n) if n > 0 => continue,
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "compat event delivery round failed"),
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Claim due rows (of subscription `only`, when given), send them,
    /// record the outcome; returns the rows handled.
    pub async fn drain_once(&self, only: Option<&str>) -> Result<usize, arsenal_store::Error> {
        let claimed = claim(&self.db, only).await?;
        let n = claimed.len();
        let results = futures::future::join_all(claimed.into_iter().map(|d| async move {
            let (outcome, delivered) = self.deliver(&d).await;
            (d, outcome, delivered)
        }))
        .await;
        for (d, outcome, delivered) in results {
            record(&self.db, &d, &outcome, &delivered).await?;
        }
        Ok(n)
    }

    /// Send `d` to every handler that has not received it yet: the outcome
    /// and the handlers that have it now.
    async fn deliver(&self, d: &Delivery) -> (Outcome, Vec<i32>) {
        let mut delivered = d.delivered.clone();
        let outcome = self.deliver_to(d, &mut delivered).await;
        (outcome, delivered)
    }

    async fn deliver_to(&self, d: &Delivery, delivered: &mut Vec<i32>) -> Outcome {
        let sub: Option<(Value, bool)> = match arsenal_store::query_as(
            "SELECT document, enabled FROM compat_event_subscriptions WHERE key = $1",
        )
        .bind(&d.subscription_key)
        .fetch_optional(&self.db)
        .await
        {
            Ok(s) => s,
            Err(e) => return Outcome::Retry(e.to_string()),
        };
        let Some((document, enabled)) = sub else {
            return Outcome::Fail("subscription no longer exists".into());
        };
        if !enabled {
            return Outcome::Fail("subscription is disabled".into());
        }
        let secrets = match load_secrets(&self.db, &d.subscription_key).await {
            Ok(s) => s,
            Err(e) => return Outcome::Retry(e),
        };
        let origin = d
            .jpd_origin
            .clone()
            .unwrap_or_else(|| fallback_origin(self.own));
        let envelope = d.envelope(&origin);
        let empty = BTreeMap::new();
        let handlers = document
            .get("handlers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut outcome = Outcome::Delivered;
        for (i, handler) in handlers.iter().enumerate() {
            if delivered.contains(&(i as i32)) {
                continue;
            }
            let own_secrets = secrets.get(&(i as i32)).unwrap_or(&empty);
            let result = match outbound(handler, &envelope, own_secrets) {
                Ok(req) => self.send(req).await,
                Err(e) => Outcome::Fail(e),
            };
            match (&outcome, result) {
                (_, Outcome::Delivered) => delivered.push(i as i32),
                (Outcome::Fail(_), _) => {}
                (_, other) => outcome = other,
            }
        }
        outcome
    }

    async fn send(&self, req: Outbound) -> Outcome {
        let Ok(url) = Url::parse(&req.url) else {
            return Outcome::Fail("invalid handler url".into());
        };
        let external = crate::api::extractors::trusted_external_url();
        let routed = self.own.and_then(|own| self_route(&url, own, external));
        let (client, url, host) = match routed {
            Some((local, host)) => (&self.local, local, Some(host)),
            None => {
                // IP literals never reach the client's SSRF resolver: check
                // them (and the scheme) as the native webhooks do.
                if let Err(e) =
                    crate::api::validation::validate_outbound_webhook_url(url.as_str(), "url")
                {
                    return Outcome::Fail(e.to_string());
                }
                (&self.outbound, url, None)
            }
        };
        let mut builder = client
            .request(req.method, url)
            .timeout(REQUEST_TIMEOUT)
            .body(req.body);
        for (name, value) in &req.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        if let Some(host) = host {
            builder = builder.header(reqwest::header::HOST, host);
        }
        match builder.send().await {
            Ok(r) if r.status().is_success() => Outcome::Delivered,
            Ok(r) => Outcome::Retry(format!("handler answered {}", r.status())),
            // reqwest's message names the full URL, and a handler URL may
            // carry a token in its path or query (Slack's `/services/T/B/X`):
            // neither the log nor `last_error` gets it (review finding 14).
            Err(e) => Outcome::Retry(e.without_url().to_string()),
        }
    }
}

type SecretsByHandler = BTreeMap<i32, BTreeMap<String, String>>;

async fn load_secrets(db: &StorePool, key: &str) -> Result<SecretsByHandler, String> {
    let rows: Vec<(i32, String, Vec<u8>)> = arsenal_store::query_as(
        "SELECT handler_index, name, secret_encrypted FROM compat_event_subscription_secrets \
          WHERE subscription_key = $1",
    )
    .bind(key)
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;
    let mut out = SecretsByHandler::new();
    for (index, name, cipher) in rows {
        let value = webhook_secret_crypto::decrypt_secret(&cipher).map_err(|e| e.to_string())?;
        out.entry(index).or_default().insert(name, value);
    }
    Ok(out)
}

/// Lease up to [`BATCH`] due rows: `attempts` counts this send, and the row
/// stays hidden for [`LEASE_SECS`] in case the worker dies mid-send.
pub async fn claim(
    db: &StorePool,
    only: Option<&str>,
) -> Result<Vec<Delivery>, arsenal_store::Error> {
    type Row = (
        i64,
        String,
        String,
        String,
        Value,
        i32,
        Option<String>,
        Vec<i32>,
    );
    let rows: Vec<Row> = arsenal_store::query_as(
        "UPDATE compat_event_deliveries d \
            SET attempts = d.attempts + 1, next_attempt_at = NOW() + make_interval(secs => $3) \
          WHERE d.id IN (SELECT id FROM compat_event_deliveries \
                          WHERE status = 'pending' AND next_attempt_at <= NOW() \
                            AND ($2::text IS NULL OR subscription_key = $2) \
                          ORDER BY next_attempt_at, id LIMIT $1 FOR UPDATE SKIP LOCKED) \
         RETURNING d.id, d.subscription_key, d.domain, d.event_type, d.data, d.attempts, \
                   d.jpd_origin, d.delivered_handlers",
    )
    .bind(BATCH)
    .bind(only)
    .bind(LEASE_SECS)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, subscription_key, domain, event_type, data, attempts, jpd_origin, delivered)| {
                Delivery {
                    id,
                    subscription_key,
                    domain,
                    event_type,
                    data,
                    attempts,
                    jpd_origin,
                    delivered,
                }
            },
        )
        .collect())
}

/// The row's next state: `(status, retry delay in seconds)`.
pub fn next_state(outcome: &Outcome, attempts: i32) -> (&'static str, i64) {
    match outcome {
        Outcome::Delivered => ("delivered", 0),
        Outcome::Retry(_) if attempts < MAX_ATTEMPTS => ("pending", 10 * i64::from(attempts)),
        _ => ("failed", 0),
    }
}

async fn record(
    db: &StorePool,
    d: &Delivery,
    outcome: &Outcome,
    delivered: &[i32],
) -> Result<(), arsenal_store::Error> {
    let (status, delay) = next_state(outcome, d.attempts);
    let error = match outcome {
        Outcome::Delivered => None,
        Outcome::Retry(e) | Outcome::Fail(e) => {
            tracing::info!(
                subscription = %d.subscription_key,
                event_type = %d.event_type,
                status,
                error = %e,
                "compat event delivery did not succeed"
            );
            Some(e.as_str())
        }
    };
    arsenal_store::query(
        "UPDATE compat_event_deliveries \
            SET status = $2, last_error = $3, \
                next_attempt_at = NOW() + make_interval(secs => $4), \
                delivered_at = CASE WHEN $2 = 'delivered' THEN NOW() END, \
                delivered_handlers = $5 \
          WHERE id = $1",
    )
    .bind(d.id)
    .bind(status)
    .bind(error)
    .bind(delay as f64)
    .bind(delivered)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn envelope() -> Value {
        json!({
            "domain": "artifact", "event_type": "deployed",
            "data": {"name": "a.txt", "size": 3},
            "subscription_key": "sk", "jpd_origin": "http://127.0.0.1:8680",
            "source": SOURCE,
        })
    }

    fn secrets(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn header<'a>(o: &'a Outbound, name: &str) -> Option<&'a str> {
        o.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn custom_handler_renders_payload_and_headers_but_not_the_url() {
        let h = json!({
            "handler_type": "custom-webhook", "method": "put",
            "url": "http://h/sink/lit-{{.event_type}}.json",
            "payload": "{\"et\":\"{{ .event_type }}\",\"raw\":\"{{ json .data }}\"}",
            "http_headers": [{"name": "Authorization", "value": "Bearer {{.secrets.tok}}"}],
            "secrets": [{"name": "tok"}],
        });
        let o = outbound(&h, &envelope(), &secrets(&[("tok", "T")])).unwrap();
        assert_eq!(o.method, Method::PUT);
        assert_eq!(o.url, "http://h/sink/lit-{{.event_type}}.json");
        assert_eq!(header(&o, "authorization"), Some("Bearer T"));
        let body: Value = serde_json::from_slice(&o.body).unwrap();
        assert_eq!(body["et"], "deployed");
        let raw: Value = serde_json::from_str(body["raw"].as_str().unwrap()).unwrap();
        assert_eq!(raw, envelope()["data"]);
        // The url is literal, and still reaches the server percent-encoded.
        let u = Url::parse(&o.url).unwrap();
        assert_eq!(u.path(), "/sink/lit-%7B%7B.event_type%7D%7D.json");
    }

    #[test]
    fn custom_handler_without_payload_or_method() {
        let h = json!({"handler_type": "custom-webhook", "url": "http://h/x"});
        let o = outbound(&h, &envelope(), &BTreeMap::new()).unwrap();
        assert_eq!(o.method, Method::POST);
        assert!(o.body.is_empty());
        let bad = json!({"handler_type": "custom-webhook", "url": "http://h/x", "payload": "{{ nope x }}"});
        assert!(outbound(&bad, &envelope(), &BTreeMap::new()).is_err());
        let bad = json!({"handler_type": "custom-webhook", "url": "http://h/x", "method": "B AD"});
        assert!(outbound(&bad, &envelope(), &BTreeMap::new()).is_err());
    }

    #[test]
    fn predefined_handler_posts_the_envelope_with_platform_headers() {
        let h = json!({
            "handler_type": "webhook", "url": "http://h/x",
            "custom_http_headers": [
                {"name": "X-Ep", "value": "1"},
                {"name": "content-type", "value": "text/plain"},
                {"name": "X-JFrog-Event-Auth", "value": "forged"},
            ],
        });
        let o = outbound(&h, &envelope(), &BTreeMap::new()).unwrap();
        assert_eq!(o.method, Method::POST);
        assert_eq!(
            serde_json::from_slice::<Value>(&o.body).unwrap(),
            envelope()
        );
        assert_eq!(header(&o, "x-ep"), Some("1"));
        assert_eq!(header(&o, "content-type"), Some("application/json"));
        assert_eq!(header(&o, AUTH_HEADER), None);
    }

    #[test]
    fn predefined_handler_secret_is_sent_or_signs_the_body() {
        let plain = json!({"handler_type": "webhook", "url": "http://h/x"});
        let o = outbound(&plain, &envelope(), &secrets(&[("", "s")])).unwrap();
        assert_eq!(header(&o, AUTH_HEADER), Some("s"));

        let signing =
            json!({"handler_type": "webhook", "url": "http://h/x", "use_secret_for_signing": true});
        let o = outbound(&signing, &envelope(), &secrets(&[("", "s")])).unwrap();
        let expected = webhook_signing::compute_legacy_signature("s", &o.body);
        assert_eq!(header(&o, AUTH_HEADER), Some(expected.as_str()));
        assert!(expected
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

        assert!(outbound(&signing, &envelope(), &BTreeMap::new()).is_err());
        let unknown = json!({"handler_type": "email", "url": "http://h/x"});
        assert!(outbound(&unknown, &envelope(), &BTreeMap::new()).is_err());
        assert!(outbound(&json!({}), &envelope(), &BTreeMap::new()).is_err());
    }

    #[test]
    fn urls_on_the_own_origin_go_to_the_listener() {
        let own = own_listener("0.0.0.0:8680").unwrap();
        assert_eq!(own.to_string(), "127.0.0.1:8680");
        assert_eq!(own_listener("[::]:80").unwrap().to_string(), "[::1]:80");
        assert!(own_listener("nonsense").is_none());

        let u = Url::parse("http://127.0.0.1:8680/artifactory/s/hook/a.json?x=1").unwrap();
        let (local, host) = self_route(&u, own, None).unwrap();
        assert_eq!(
            local.as_str(),
            "http://127.0.0.1:8680/artifactory/s/hook/a.json?x=1"
        );
        assert_eq!(host, "127.0.0.1:8680");
        let (_, host) = self_route(&u_of("http://localhost:8680/x"), own, None).unwrap();
        assert_eq!(host, "localhost:8680");

        // The operator's external URL is the backend too; a request-derived
        // origin never is.
        let u = Url::parse("https://Reg.Example.com/artifactory/s").unwrap();
        assert!(self_route(&u, own, None).is_none());
        let (local, host) = self_route(&u, own, Some("https://reg.example.com")).unwrap();
        assert_eq!(local.as_str(), "http://127.0.0.1:8680/artifactory/s");
        assert_eq!(host, "reg.example.com");

        // Another port, host or scheme is an outbound request.
        for other in [
            "http://127.0.0.1:5432/",
            "http://example.com:8680/",
            "https://127.0.0.1:8680/",
        ] {
            let u = Url::parse(other).unwrap();
            assert!(self_route(&u, own, None).is_none(), "{other}");
        }
        assert!(self_route(&u_of("http://a/"), own, Some("not a url")).is_none());
    }

    fn u_of(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn retries_are_bounded() {
        assert_eq!(next_state(&Outcome::Delivered, 1), ("delivered", 0));
        assert_eq!(next_state(&Outcome::Retry("x".into()), 1), ("pending", 10));
        assert_eq!(next_state(&Outcome::Retry("x".into()), 2), ("pending", 20));
        assert_eq!(
            next_state(&Outcome::Retry("x".into()), MAX_ATTEMPTS),
            ("failed", 0)
        );
        assert_eq!(next_state(&Outcome::Fail("x".into()), 1), ("failed", 0));
    }

    #[test]
    fn envelope_carries_the_platform_fields() {
        let d = Delivery {
            id: 1,
            subscription_key: "sk".into(),
            domain: "artifact".into(),
            event_type: "deployed".into(),
            data: json!({"name": "a.txt", "size": 3}),
            attempts: 1,
            jpd_origin: None,
            delivered: vec![],
        };
        assert_eq!(d.envelope("http://127.0.0.1:8680"), envelope());
        assert!(fallback_origin(own_listener("0.0.0.0:1")).starts_with("http"));
    }

    /// A sink on 127.0.0.1 that records every request it gets.
    async fn sink() -> (
        SocketAddr,
        std::sync::Arc<std::sync::Mutex<Vec<(String, String, String)>>>,
    ) {
        use axum::extract::Request;
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        let app = axum::Router::new().fallback(move |req: Request| {
            let log = log.clone();
            async move {
                let (parts, body) = req.into_parts();
                #[allow(clippy::disallowed_methods)]
                // STREAMING-EXEMPT: test sink, small bounded webhook bodies.
                let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
                let auth = parts
                    .headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                log.lock().unwrap().push((
                    format!("{} {}", parts.method, parts.uri),
                    auth,
                    String::from_utf8_lossy(&bytes).into_owned(),
                ));
                axum::http::StatusCode::CREATED
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (addr, seen)
    }

    #[tokio::test]
    async fn worker_delivers_once_to_the_own_listener_and_skips_disabled() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let (addr, seen) = sink().await;
        let origin = format!("http://{addr}");
        let tag = uuid::Uuid::new_v4().simple().to_string();
        let on = format!("dlv-{tag}");
        let off = format!("dlvoff-{tag}");
        let gone = format!("dlvgone-{tag}");
        for (key, enabled) in [(&on, true), (&off, false), (&gone, true)] {
            let doc = json!({"key": key, "handlers": [{
                "handler_type": "custom-webhook", "method": "PUT",
                "url": format!("{origin}/hook/{{{{.event_type}}}}.json"),
                "payload": "{\"et\":\"{{ .event_type }}\",\"jpd\":\"{{ .jpd_origin }}\",\"raw\":\"{{ json .data }}\"}",
                "http_headers": [{"name": "Authorization", "value": "Bearer {{.secrets.none}}"}],
            }]});
            arsenal_store::query(
                "INSERT INTO compat_event_subscriptions (key, domain, event_types, enabled, document) \
                 VALUES ($1, 'artifact', ARRAY['deployed'], $2, $3)",
            )
            .bind(key)
            .bind(enabled)
            .bind(doc)
            .execute(&db)
            .await
            .unwrap();
            arsenal_store::query(
                "INSERT INTO compat_event_deliveries (subscription_key, domain, event_type, data, jpd_origin) \
                 VALUES ($1, 'artifact', 'deployed', $2, $3)",
            )
            .bind(key)
            .bind(json!({"name": "a.txt", "size": 3}))
            .bind(&origin)
            .execute(&db)
            .await
            .unwrap();
        }

        let worker = Worker::new(db.clone(), &addr.to_string());
        assert_eq!(worker.drain_once(Some(&on)).await.unwrap(), 1);
        // Delivered rows are not claimed again.
        assert_eq!(worker.drain_once(Some(&on)).await.unwrap(), 0);
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].0, "PUT /hook/%7B%7B.event_type%7D%7D.json");
            assert_eq!(seen[0].1, "Bearer <no value>");
            let body: Value = serde_json::from_str(&seen[0].2).unwrap();
            assert_eq!(body["et"], "deployed");
            assert_eq!(body["jpd"], origin.as_str());
            assert_eq!(body["raw"], "{\"name\":\"a.txt\",\"size\":3}");
        }

        assert_eq!(worker.drain_once(Some(&off)).await.unwrap(), 1);
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "disabled subscription delivered"
        );

        let status = |key: String| {
            let db = db.clone();
            async move {
                arsenal_store::query_as::<_, (String, i32, Option<String>)>(
                    "SELECT status, attempts, last_error FROM compat_event_deliveries WHERE subscription_key = $1",
                )
                .bind(key)
                .fetch_one(&db)
                .await
                .unwrap()
            }
        };
        assert_eq!(status(on.clone()).await.0, "delivered");
        let (st, attempts, err) = status(off.clone()).await;
        assert_eq!((st.as_str(), attempts), ("failed", 1));
        assert!(err.unwrap().contains("disabled"));

        // Another origin than the handler's: no self-delivery.
        let dead = Worker::new(db.clone(), "127.0.0.1:1");
        arsenal_store::query("UPDATE compat_event_deliveries SET jpd_origin = 'http://127.0.0.1:1' WHERE subscription_key = $1")
            .bind(&gone)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(dead.drain_once(Some(&gone)).await.unwrap(), 1);
        // The handler URL is not the recorded origin any more: an outbound
        // request, and loopback is refused by the SSRF check, for good.
        let (st, attempts, err) = status(gone.clone()).await;
        assert_eq!((st.as_str(), attempts), ("failed", 1));
        assert!(err.is_some());
        assert_eq!(seen.lock().unwrap().len(), 1);

        // The own listener does not answer: retried later, not lost.
        let retry = format!("dlvretry-{tag}");
        arsenal_store::query(
            "INSERT INTO compat_event_subscriptions (key, domain, event_types, enabled, document) \
             VALUES ($1, 'artifact', ARRAY['deployed'], true, $2)",
        )
        .bind(&retry)
        .bind(json!({"handlers": [{"handler_type": "webhook", "url": "http://127.0.0.1:1/x"}]}))
        .execute(&db)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO compat_event_deliveries (subscription_key, domain, event_type, data, jpd_origin) \
             VALUES ($1, 'artifact', 'deployed', '{}', 'http://127.0.0.1:1')",
        )
        .bind(&retry)
        .execute(&db)
        .await
        .unwrap();
        assert_eq!(dead.drain_once(Some(&retry)).await.unwrap(), 1);
        let (st, attempts, err) = status(retry.clone()).await;
        assert_eq!((st.as_str(), attempts), ("pending", 1));
        assert!(err.is_some());
        // Not due yet: the next attempt waits.
        assert_eq!(dead.drain_once(Some(&retry)).await.unwrap(), 0);

        arsenal_store::query("DELETE FROM compat_event_subscriptions WHERE key = ANY($1)")
            .bind(vec![on, off, gone, retry])
            .execute(&db)
            .await
            .unwrap();
    }
}
