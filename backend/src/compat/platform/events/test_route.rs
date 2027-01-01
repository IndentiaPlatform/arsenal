//! Plan task 9.4: `POST /event/api/v1/subscriptions/test`
//! (REQ-PLATFORM-012).
//!
//! The body is a subscription document; it is validated like a create but
//! never stored. Every event type is delivered once, as a test event, to
//! every handler through the fork's SSRF-guarded webhook client (connect-time
//! address check, guarded redirects). The answer holds one entry per event
//! type: `{"event_type","result","message","details"}`, `result` being
//! `success` when every handler answered `2xx` and `failure` otherwise;
//! `details` records each handler's HTTP status or error.

use axum::{body::Bytes, extract::State, Json};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::services::webhook_signing;

use super::api::{admin, checked, ApiResult};
use super::subscriptions::{Handler, NameValue, Subscription};

/// Header carrying the HMAC-SHA256 of the body for a signing `webhook`
/// handler, as the platform's webhook client sends it.
pub const SIGNATURE_HEADER: &str = "X-JFrog-Event-Auth";

/// The handler of the test route.
pub async fn test(
    caller: crate::compat::platform::auth::BearerOnly,
    State(_state): State<SharedState>,
    body: Bytes,
) -> ApiResult<Json<Vec<Value>>> {
    admin(&caller)?;
    let sub = checked(&body).await?;
    let client = crate::services::http_client::webhook_client();
    let mut out = Vec::with_capacity(sub.event_filter.event_types.len());
    // One test delivery per distinct event type (review m10).
    let mut seen = std::collections::BTreeSet::new();
    for event_type in &sub.event_filter.event_types {
        if !seen.insert(event_type.as_str()) {
            continue;
        }
        let mut outcomes = Vec::with_capacity(sub.handlers.len());
        for (i, h) in sub.handlers.iter().enumerate() {
            let req = request(&sub, event_type, h);
            outcomes.push(Outcome::of(i + 1, h.url(), send(&client, req).await));
        }
        out.push(entry(event_type, &outcomes));
    }
    Ok(Json(out))
}

/// One prepared delivery.
#[derive(Debug, PartialEq)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The test event a `webhook` handler receives.
pub fn test_payload(sub: &Subscription, event_type: &str) -> Value {
    json!({
        "domain": sub.event_filter.domain,
        "event_type": event_type,
        "subscription_key": sub.key,
        "source": "jfrog/artifact-keeper",
        "test": true,
        "data": {"message": "This is a test event"},
    })
}

/// Replace `{{ .secrets.<name> }}` (spacing free) with the named secret.
pub fn render_secrets(template: &str, secrets: &[NameValue]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start..].find("}}") else {
            break;
        };
        let inner = rest[start + 2..start + len].trim();
        let value = inner
            .strip_prefix(".secrets.")
            .and_then(|n| secrets.iter().find(|s| s.name == n.trim()));
        out.push_str(&rest[..start]);
        match value {
            Some(s) => out.push_str(&s.value),
            None => out.push_str(&rest[start..start + len + 2]),
        }
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

/// Build the delivery of `event_type` to handler `h`.
pub fn request(sub: &Subscription, event_type: &str, h: &Handler) -> Request {
    match h {
        Handler::Webhook(w) => {
            let body = test_payload(sub, event_type).to_string().into_bytes();
            let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
            headers.extend(
                w.custom_http_headers
                    .iter()
                    .map(|p| (p.name.clone(), p.value.clone())),
            );
            if let Some(secret) = super::api::signing_secret(h) {
                headers.push((
                    SIGNATURE_HEADER.to_string(),
                    webhook_signing::compute_legacy_signature(secret, &body),
                ));
            }
            Request {
                method: "POST".into(),
                url: w.url.clone(),
                headers,
                body,
            }
        }
        Handler::Custom(c) => Request {
            method: c.method.to_ascii_uppercase(),
            url: render_secrets(&c.url, &c.secrets),
            headers: c
                .http_headers
                .iter()
                .map(|p| (p.name.clone(), render_secrets(&p.value, &c.secrets)))
                .collect(),
            body: render_secrets(&c.payload, &c.secrets).into_bytes(),
        },
    }
}

/// What came back from one handler: an HTTP status or an error text.
pub type Delivery = Result<u16, String>;

async fn send(client: &reqwest::Client, req: Request) -> Delivery {
    let method = reqwest::Method::from_bytes(req.method.as_bytes()).map_err(|e| e.to_string())?;
    // Re-check at delivery time (DNS rebinding); the client re-checks the
    // connected address as well.
    let url = req.url.clone();
    tokio::task::spawn_blocking(move || {
        crate::api::validation::validate_outbound_webhook_url(&url, "Handler URL")
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.user_message())?;
    let mut builder = client
        .request(method, &req.url)
        .timeout(std::time::Duration::from_secs(10));
    for (n, v) in &req.headers {
        builder = builder.header(n, v);
    }
    if !req.body.is_empty() {
        builder = builder.body(req.body);
    }
    builder
        .send()
        .await
        .map(|r| r.status().as_u16())
        .map_err(|e| e.to_string())
}

/// One handler's outcome in the `details` of an entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub handler: usize,
    pub url: String,
    pub delivery: Delivery,
}

impl Outcome {
    pub fn of(handler: usize, url: &str, delivery: Delivery) -> Self {
        Self {
            handler,
            url: url.to_string(),
            delivery,
        }
    }

    pub fn ok(&self) -> bool {
        matches!(self.delivery, Ok(s) if (200..300).contains(&s))
    }

    fn detail(&self) -> Value {
        match &self.delivery {
            Ok(s) => json!({"handler": self.handler, "url": self.url, "status_code": s,
                            "result": if self.ok() { "success" } else { "failure" }}),
            Err(e) => json!({"handler": self.handler, "url": self.url, "error": e,
                             "result": "failure"}),
        }
    }

    fn failure_text(&self) -> Option<String> {
        if self.ok() {
            return None;
        }
        Some(match &self.delivery {
            Ok(s) => format!("handler #{} ({}) answered HTTP {s}", self.handler, self.url),
            Err(e) => format!("handler #{} ({}) failed: {e}", self.handler, self.url),
        })
    }
}

/// The result entry of one event type.
pub fn entry(event_type: &str, outcomes: &[Outcome]) -> Value {
    let failures: Vec<String> = outcomes.iter().filter_map(Outcome::failure_text).collect();
    let (result, message) = if failures.is_empty() {
        ("success", "Event was sent successfully".to_string())
    } else {
        ("failure", failures.join("; "))
    };
    json!({
        "event_type": event_type,
        "result": result,
        "message": message,
        "details": outcomes.iter().map(Outcome::detail).collect::<Vec<_>>(),
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn sub(handlers: Value) -> Subscription {
        Subscription::parse(
            json!({"key": "ab", "event_filter": {"domain": "artifact",
                   "event_types": ["deployed", "deleted"]}, "handlers": handlers})
            .to_string()
            .as_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn secrets_are_substituted_by_name() {
        let s = [NameValue {
            name: "tok".into(),
            value: "v".into(),
        }];
        assert_eq!(render_secrets("Bearer {{ .secrets.tok }}", &s), "Bearer v");
        assert_eq!(
            render_secrets("{{.secrets.tok}}-{{ .x }}", &s),
            "v-{{ .x }}"
        );
        assert_eq!(
            render_secrets("a {{ .secrets.no }} b", &s),
            "a {{ .secrets.no }} b"
        );
        assert_eq!(render_secrets("open {{ end", &s), "open {{ end");
    }

    #[test]
    fn webhook_requests_carry_headers_and_signature() {
        let s = sub(
            json!([{"handler_type": "webhook", "url": "https://x.example/h",
            "secret": "k", "use_secret_for_signing": true,
            "custom_http_headers": [{"name": "X-Ep", "value": "v1"}]}]),
        );
        let r = request(&s, "deployed", &s.handlers[0]);
        assert_eq!(r.method, "POST");
        assert_eq!(r.url, "https://x.example/h");
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(body["event_type"], "deployed");
        assert_eq!(body["subscription_key"], "ab");
        assert!(r.headers.contains(&("X-Ep".into(), "v1".into())));
        let sig = webhook_signing::compute_legacy_signature("k", &r.body);
        assert!(r.headers.contains(&(SIGNATURE_HEADER.into(), sig)));
        assert!(!String::from_utf8_lossy(&r.body).contains("\"k\""));
    }

    #[test]
    fn unsigned_webhooks_have_no_signature() {
        let s = sub(
            json!([{"handler_type": "webhook", "url": "https://x.example/h",
            "secret": "k"}]),
        );
        let r = request(&s, "deployed", &s.handlers[0]);
        assert!(r.headers.iter().all(|(n, _)| n != SIGNATURE_HEADER));
    }

    #[test]
    fn custom_requests_use_method_payload_and_secrets() {
        let s = sub(
            json!([{"handler_type": "custom-webhook", "url": "https://x.example/c",
            "method": "put", "payload": "{\"t\":\"{{ .secrets.tok }}\"}",
            "secrets": [{"name": "tok", "value": "v"}],
            "http_headers": [{"name": "Authorization", "value": "Bearer {{ .secrets.tok }}"}]}]),
        );
        let r = request(&s, "deleted", &s.handlers[0]);
        assert_eq!(r.method, "PUT");
        assert_eq!(r.body, b"{\"t\":\"v\"}");
        assert_eq!(
            r.headers,
            vec![("Authorization".to_string(), "Bearer v".to_string())]
        );
    }

    #[test]
    fn entries_succeed_only_when_every_handler_answers_2xx() {
        let ok = Outcome::of(1, "https://a", Ok(204));
        let e = entry("deployed", std::slice::from_ref(&ok));
        assert_eq!(e["result"], "success");
        assert_eq!(e["event_type"], "deployed");
        assert_eq!(e["details"][0]["status_code"], 204);

        let bad = Outcome::of(2, "https://b", Ok(404));
        let err = Outcome::of(3, "https://c", Err("connection refused".into()));
        let e = entry("deleted", &[ok, bad, err]);
        assert_eq!(e["result"], "failure");
        let m = e["message"].as_str().unwrap();
        assert!(m.contains("#2") && m.contains("HTTP 404"));
        assert!(m.contains("#3") && m.contains("connection refused"));
        assert_eq!(e["details"].as_array().unwrap().len(), 3);
        assert_eq!(e["details"][2]["error"], "connection refused");
        for d in e["details"].as_array().unwrap() {
            assert!(d.get("result").is_some());
        }
    }
}
