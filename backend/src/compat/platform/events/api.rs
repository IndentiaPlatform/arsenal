//! Plan task 9.2: the webhook subscription API of the event service
//! (REQ-PLATFORM-006..010, 023, 048).
//!
//! The subscription CRUD (`POST|GET /event/api/v1/subscriptions`,
//! `GET|PUT|DELETE /event/api/v1/subscriptions/<key>`) and its store
//! (`compat_event_subscriptions`, migration 1100, with the secrets in
//! `compat_event_subscription_secrets`) are the tools wave's
//! `compat::events::subscriptions`; this wave's own store
//! (`compat_pf_subscriptions`, 1040) was dropped by migration 1211.
//!
//! This module keeps `POST /event/api/v1/subscriptions/test`, a dry
//! delivery (see [`super::test_route`], 9.4), and the helpers it shares:
//! bearer only (anything else `401 AUTHENTICATION_REQUIRED`), admin only
//! (`403`).

use axum::{routing::post, Router};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::platform::auth::BearerOnly;
#[cfg(test)]
use crate::services::{auth_config_service, encryption};

use super::subscriptions::{Handler, NameValue, Subscription};

const SUBS: &str = "/event/api/v1/subscriptions";

/// Prefix of the native `webhooks.name` of a subscription handler.
pub const NATIVE_NAME_PREFIX: &str = "event-subscription:";

/// Subscription event → the native event the fork's producer emits. A
/// type without an equivalent maps to nothing: its native row never fires.
const NATIVE_EVENTS: &[(&str, &str, &str)] = &[
    ("artifact", "deployed", "artifact_uploaded"),
    ("artifact", "deleted", "artifact_deleted"),
];

/// The routes of the subscription API.
pub fn routes() -> Router<SharedState> {
    Router::new()
        // The subscription CRUD (`SUBS`, `SUBS/<key>`) is the tools wave's
        // `compat::events::subscriptions` (REQ-INTEGRATIONS-002..005, with
        // its delivery worker); this module keeps the dry-run test.
        .route(&format!("{SUBS}/test"), post(super::test_route::test))
}

pub(super) type ApiResult<T> = Result<T, ArtifactoryError>;

pub(super) fn admin(caller: &BearerOnly) -> ApiResult<Uuid> {
    let auth = &caller.0;
    // Instance-wide webhooks need an instance-wide admin: a
    // repository-restricted admin token is refused (review m9,
    // REQ-SECURITY-005).
    match crate::compat::auth::unscoped_admin_refusal(auth) {
        None => Ok(auth.user_id),
        Some(_) if !auth.is_admin => Err(ArtifactoryError::forbidden(
            "Only an administrator can manage webhook subscriptions",
        )),
        Some(refusal) => Err(ArtifactoryError::forbidden(refusal)),
    }
}

/// Parse and check a request body, network checks included.
pub(super) async fn checked(body: &[u8]) -> ApiResult<Subscription> {
    let sub = Subscription::parse(body)?;
    sub.validate()?;
    sub.check_handler_urls().await?;
    Ok(sub)
}

/// Whether the native delivery sends what the handler configures. The
/// native webhook only POSTs its own payload with static headers, so a
/// `custom-webhook` (own method, templated payload, `{{ .secrets.* }}` in
/// headers) would go out wrong — with a literal template where a credential
/// belongs. Its native row is kept disabled (review M5) until the native
/// delivery can render templates; `/subscriptions/test` still renders it.
pub fn natively_deliverable(h: &Handler) -> bool {
    matches!(h, Handler::Webhook(_))
}

/// The native `headers` of a handler: a `custom-webhook`'s templated
/// headers never reach a native row (see [`natively_deliverable`]).
#[cfg(test)]
fn stored_native_headers(h: &Handler) -> Option<Value> {
    natively_deliverable(h).then(|| native_headers(h)).flatten()
}

/// The native `webhooks.name` of handler `n` (1-based).
pub fn native_name(key: &str, n: usize) -> String {
    format!("{NATIVE_NAME_PREFIX}{key}#{n}")
}

/// The native events a subscription maps to, deduplicated, in order.
pub fn native_events(sub: &Subscription) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in &sub.event_filter.event_types {
        let native = NATIVE_EVENTS
            .iter()
            .find(|(d, e, _)| *d == sub.event_filter.domain && e == t)
            .map(|(_, _, n)| n.to_string());
        if let Some(n) = native.filter(|n| !out.contains(n)) {
            out.push(n);
        }
    }
    out
}

fn header_map(pairs: &[NameValue]) -> Option<Value> {
    (!pairs.is_empty()).then(|| {
        Value::Object(
            pairs
                .iter()
                .map(|p| (p.name.clone(), Value::String(p.value.clone())))
                .collect::<Map<_, _>>(),
        )
    })
}

/// The native `headers` of a handler.
pub fn native_headers(h: &Handler) -> Option<Value> {
    match h {
        Handler::Webhook(w) => header_map(&w.custom_http_headers),
        Handler::Custom(c) => header_map(&c.http_headers),
    }
}

/// The secret a `webhook` handler signs with, if any.
pub fn signing_secret(h: &Handler) -> Option<&str> {
    match h {
        Handler::Webhook(w) if w.use_secret_for_signing && !w.secret.is_empty() => Some(&w.secret),
        _ => None,
    }
}

/// The secret values of a subscription, one entry per handler, or `None`
/// when it carries none.
pub fn secret_values(sub: &Subscription) -> Option<Value> {
    let handlers: Vec<Value> = sub
        .handlers
        .iter()
        .map(|h| match h {
            Handler::Webhook(w) => json!({ "secret": w.secret }),
            Handler::Custom(c) => json!({
                "secrets": c.secrets.iter()
                    .map(|s| (s.name.clone(), Value::String(s.value.clone())))
                    .collect::<Map<_, _>>()
            }),
        })
        .collect();
    let any = sub.handlers.iter().any(|h| match h {
        Handler::Webhook(w) => !w.secret.is_empty(),
        Handler::Custom(c) => !c.secrets.is_empty(),
    });
    any.then(|| json!({ "handlers": handlers }))
}

#[cfg(test)]
fn encrypted_secrets(sub: &Subscription) -> Option<Vec<u8>> {
    secret_values(sub).map(|v| {
        encryption::encrypt_credentials(&v.to_string(), &auth_config_service::encryption_key())
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sub(v: Value) -> Subscription {
        Subscription::parse(v.to_string().as_bytes()).unwrap()
    }

    fn doc(domain: &str, types: Value, handlers: Value) -> Subscription {
        sub(
            json!({"key": "ab", "event_filter": {"domain": domain, "event_types": types},
                   "handlers": handlers}),
        )
    }

    fn hook(extra: Value) -> Value {
        let mut h = json!({"handler_type": "webhook", "url": "https://x.example"});
        h.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        h
    }

    #[test]
    fn artifact_events_map_onto_native_events() {
        let s = doc(
            "artifact",
            json!(["deployed", "moved", "deleted", "deployed"]),
            json!([hook(json!({}))]),
        );
        assert_eq!(native_events(&s), ["artifact_uploaded", "artifact_deleted"]);
        let s = doc("docker", json!(["pushed"]), json!([hook(json!({}))]));
        assert!(native_events(&s).is_empty());
    }

    #[test]
    fn native_rows_are_named_per_handler() {
        assert_eq!(native_name("ab", 2), "event-subscription:ab#2");
    }

    #[test]
    fn headers_become_a_map() {
        let s = doc(
            "artifact",
            json!(["deployed"]),
            json!([
                hook(json!({"custom_http_headers": [{"name": "X-Ep", "value": "v1"}]})),
                {"handler_type": "custom-webhook", "url": "https://x.example",
                 "http_headers": [{"name": "Authorization", "value": "Bearer {{ .secrets.tok }}"}]},
                hook(json!({}))
            ]),
        );
        assert_eq!(native_headers(&s.handlers[0]), Some(json!({"X-Ep": "v1"})));
        assert_eq!(
            native_headers(&s.handlers[1]),
            Some(json!({"Authorization": "Bearer {{ .secrets.tok }}"}))
        );
        assert_eq!(native_headers(&s.handlers[2]), None);
        // Review M5: the custom handler's templated headers and enabled flag
        // never reach the native row.
        assert!(natively_deliverable(&s.handlers[0]));
        assert!(!natively_deliverable(&s.handlers[1]));
        assert_eq!(
            stored_native_headers(&s.handlers[0]),
            Some(json!({"X-Ep": "v1"}))
        );
        assert_eq!(stored_native_headers(&s.handlers[1]), None);
    }

    #[test]
    fn only_signing_webhook_secrets_sign() {
        let s = doc(
            "artifact",
            json!(["deployed"]),
            json!([
                hook(json!({"secret": "s1", "use_secret_for_signing": true})),
                hook(json!({"secret": "s2"})),
                hook(json!({"use_secret_for_signing": true})),
                {"handler_type": "custom-webhook", "url": "https://x.example",
                 "secrets": [{"name": "tok", "value": "v"}]}
            ]),
        );
        let signing: Vec<_> = s.handlers.iter().map(signing_secret).collect();
        assert_eq!(signing, [Some("s1"), None, None, None]);
    }

    #[test]
    fn secret_values_are_kept_per_handler() {
        let s = doc(
            "artifact",
            json!(["deployed"]),
            json!([
                hook(json!({"secret": "s1"})),
                {"handler_type": "custom-webhook", "url": "https://x.example",
                 "secrets": [{"name": "tok", "value": "v"}]}
            ]),
        );
        assert_eq!(
            secret_values(&s),
            Some(json!({"handlers": [{"secret": "s1"}, {"secrets": {"tok": "v"}}]}))
        );
        let s = doc("artifact", json!(["deployed"]), json!([hook(json!({}))]));
        assert_eq!(secret_values(&s), None);
    }

    #[test]
    fn stored_secrets_decrypt_with_the_credential_key() {
        std::env::set_var("JWT_SECRET", "a-test-secret-that-is-at-least-32-bytes");
        let s = doc(
            "artifact",
            json!(["deployed"]),
            json!([hook(json!({"secret": "ep-s3cr3t"}))]),
        );
        let blob = encrypted_secrets(&s).unwrap();
        assert!(!String::from_utf8_lossy(&blob).contains("ep-s3cr3t"));
        let plain =
            encryption::decrypt_credentials(&blob, &auth_config_service::encryption_key()).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&plain).unwrap(),
            secret_values(&s).unwrap()
        );
    }
}
