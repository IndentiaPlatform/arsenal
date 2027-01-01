//! `build` events raised by the build-info API (REQ-INTEGRATIONS-010):
//! `uploaded` after a publish, `promoted` after a promotion that recorded
//! its status, `deleted` per run a delete removed.
//!
//! `data` is `{build_name, build_number, build_started}`, `build_started`
//! being the run's `started` exactly as it was published.

use axum::http::{HeaderMap, Uri};
use serde_json::{json, Value};

use super::artifact::user_context;
use super::{emit, CompatEvent};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

/// `data` of a build event about run `number` of `name`; `body` is the
/// stored build-info.
pub fn build_data(name: &str, number: &str, body: &Value) -> Value {
    json!({
        "build_name": name,
        "build_number": number,
        "build_started": body.get("started").and_then(Value::as_str).unwrap_or(""),
    })
}

/// The platform origin of a request (`.jpd_origin`): `AK_EXTERNAL_URL`,
/// else the request's own authority. `X-Forwarded-Host`/`-Proto` are not
/// read: any peer can send them, and a receiver may call back to this
/// origin with its credentials (review 2026-12-06, finding 5).
pub fn origin(headers: &HeaderMap, uri: &Uri) -> String {
    crate::api::extractors::request_base_url_ignoring_forwarded(headers, Some(uri))
        .trim_end_matches('/')
        .to_string()
}

/// Raise `build.<event_type>` for each run `(number, body)` of `name`. One
/// indexed query when nobody subscribes.
pub async fn raise(
    state: &SharedState,
    caller: &AuthExtension,
    origin: &str,
    event_type: &str,
    name: &str,
    runs: &[(String, Value)],
) {
    if runs.is_empty() || !super::emit::wanted(&state.db, "build", event_type).await {
        return;
    }
    for (number, body) in runs {
        let mut ev =
            CompatEvent::new("build", event_type, build_data(name, number, body)).origin(origin);
        if let Some(actor) = user_context(Some(caller), None) {
            ev = ev.actor(actor);
        }
        emit(state, ev).await;
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_data_keeps_started_verbatim() {
        let d = build_data(
            "b",
            "7",
            &json!({"name": "b", "number": "7", "started": "2026-11-22T21:00:00.000+0000"}),
        );
        assert_eq!(
            d,
            json!({"build_name": "b", "build_number": "7",
                   "build_started": "2026-11-22T21:00:00.000+0000"})
        );
    }

    #[test]
    fn build_data_without_started_is_empty() {
        assert_eq!(build_data("b", "1", &json!({}))["build_started"], "");
    }

    #[test]
    fn origin_drops_the_trailing_slash() {
        let mut h = HeaderMap::new();
        h.insert("host", "example.test:8680".parse().unwrap());
        let o = origin(&h, &"/artifactory/api/build".parse().unwrap());
        assert!(!o.ends_with('/'));
        assert!(o.contains("example.test:8680"), "{o}");
        h.insert("x-forwarded-host", "evil.test".parse().unwrap());
        let o = origin(&h, &"/artifactory/api/build".parse().unwrap());
        assert!(!o.contains("evil.test"), "{o}");
    }
}
