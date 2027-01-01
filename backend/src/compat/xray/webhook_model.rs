//! Xray webhook wire rules (plan task 1.4), pure functions only.
//!
//! - [`validate`] binds a create/update body (REQ-XRAY-POLICIES-040,
//!   REQ-XRAY-DATA-050): a name of letters, digits, `-`, `_` or `.` and an
//!   absolute `http(s)` URL, else `400 Webhook data is not valid, ...`.
//!   `headers` (or `custom_headers`) is a string map.
//! - [`Webhook::doc`] is the read. The password is never returned;
//!   `is_pwd_updated` is always `""`. `has_password` is `false` on the single
//!   read and tells whether a password is stored on the list read, as
//!   expected by the compatibility API.
//! - the conflict and not-found texts.

use axum::http::StatusCode;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::compat::error::XrayError;
use crate::compat::xray::wire::BodyError;

pub const INVALID: &str =
    "Webhook data is not valid, either Url is not valid or Name contains special characters";

/// A validated create/update body.
#[derive(Debug, Clone, PartialEq)]
pub struct WebhookInput {
    pub name: String,
    pub url: String,
    pub description: Option<String>,
    pub headers: Option<Map<String, Value>>,
    pub user_name: Option<String>,
    pub password: Option<String>,
    pub use_proxy: bool,
}

/// A stored webhook, as read back.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct Webhook {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    pub description: Option<String>,
    pub headers: Option<Value>,
    pub user_name: Option<String>,
    pub has_password: bool,
    pub use_proxy: bool,
}

/// Which read a document is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Single,
    List,
}

fn unbound() -> XrayError {
    BodyError::Json.to_error()
}

fn invalid() -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, INVALID)
}

pub fn name_taken(name: &str) -> XrayError {
    XrayError::new(
        StatusCode::CONFLICT,
        format!("Webhook with name {name} already exists"),
    )
}

pub fn url_taken(url: &str) -> XrayError {
    XrayError::new(
        StatusCode::CONFLICT,
        format!("Webhook with url {url} already exists"),
    )
}

/// `404` of a delete or update of an unknown webhook.
pub fn not_found(name: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("Webhook with name {name} not found"),
    )
}

/// `404` of a single read of an unknown webhook.
pub fn read_not_found() -> XrayError {
    XrayError::new(StatusCode::NOT_FOUND, "Failed to get requested webhook")
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub fn valid_url(raw: &str) -> bool {
    match url::Url::parse(raw.trim()) {
        Ok(u) => {
            matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty())
        }
        Err(_) => false,
    }
}

fn opt_string(body: &Map<String, Value>, key: &str) -> Result<Option<String>, XrayError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        _ => Err(unbound()),
    }
}

fn headers(body: &Map<String, Value>) -> Result<Option<Map<String, Value>>, XrayError> {
    let raw = match body.get("headers") {
        None | Some(Value::Null) => body.get("custom_headers"),
        some => some,
    };
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) if m.values().all(Value::is_string) => {
            Ok((!m.is_empty()).then(|| m.clone()))
        }
        _ => Err(unbound()),
    }
}

/// Binds and validates `body`; `path_name` (update) wins over the body's name.
pub fn validate(
    body: &Map<String, Value>,
    path_name: Option<&str>,
) -> Result<WebhookInput, XrayError> {
    let body_name = opt_string(body, "name")?;
    let url = opt_string(body, "url")?.unwrap_or_default();
    let description = opt_string(body, "description")?;
    let user_name = opt_string(body, "user_name")?;
    let password = opt_string(body, "password")?;
    let use_proxy = match body.get("use_proxy") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        _ => return Err(unbound()),
    };
    let headers = headers(body)?;
    let name = path_name
        .map(str::to_string)
        .or(body_name)
        .unwrap_or_default();
    if !valid_name(&name) || !valid_url(&url) {
        return Err(invalid());
    }
    Ok(WebhookInput {
        name,
        url: url.trim().to_string(),
        description,
        headers,
        user_name,
        password,
        use_proxy,
    })
}

impl Webhook {
    /// The read document; never carries the password.
    pub fn doc(&self, view: View) -> Value {
        let mut o = Map::new();
        o.insert("name".into(), json!(self.name));
        o.insert("url".into(), json!(self.url));
        if let Some(d) = &self.description {
            o.insert("description".into(), json!(d));
        }
        if let Some(h) = self.headers.as_ref().filter(|h| !h.is_null()) {
            o.insert("headers".into(), h.clone());
        }
        if let Some(u) = &self.user_name {
            o.insert("user_name".into(), json!(u));
        }
        o.insert("use_proxy".into(), json!(self.use_proxy));
        o.insert(
            "has_password".into(),
            json!(view == View::List && self.has_password),
        );
        o.insert("is_pwd_updated".into(), json!(""));
        Value::Object(o)
    }
}

/// The `(rule, webhook)` pairs a policy's normalised rules name, in order.
pub fn rule_webhooks(rules: &[Value]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for r in rules {
        let rule = r.get("name").and_then(Value::as_str).unwrap_or_default();
        let hooks = r
            .get("actions")
            .and_then(|a| a.get("webhooks"))
            .and_then(Value::as_array);
        for h in hooks.into_iter().flatten().filter_map(Value::as_str) {
            out.push((rule.to_string(), h.to_string()));
        }
    }
    out
}

/// The `400` of a rule that names a webhook that does not exist
/// (REQ-XRAY-POLICIES-040/075; the comparison is exact).
pub fn unrecognized(rule: &str, webhook: &str) -> XrayError {
    crate::compat::xray::policy_model::invalid(format!(
        "rule {rule} triggers an unrecognized webhook {webhook}"
    ))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn status(e: XrayError) -> StatusCode {
        e.into_response().status()
    }

    #[test]
    fn validate_binds_a_full_body() {
        let w = validate(
            &obj(
                json!({"name":"h-1.x_y","url":"http://127.0.0.1:9180/a","description":"d",
                "headers":{"X-A":"1"},"user_name":"u","password":"p","use_proxy":true}),
            ),
            None,
        )
        .unwrap();
        assert_eq!(w.name, "h-1.x_y");
        assert_eq!(w.url, "http://127.0.0.1:9180/a");
        assert_eq!(w.description.as_deref(), Some("d"));
        assert_eq!(w.headers.unwrap()["X-A"], "1");
        assert_eq!(w.user_name.as_deref(), Some("u"));
        assert_eq!(w.password.as_deref(), Some("p"));
        assert!(w.use_proxy);
    }

    #[test]
    fn validate_takes_custom_headers_and_the_path_name() {
        let w = validate(
            &obj(json!({"name":"other","url":"https://example.invalid/hook","custom_headers":{"K":"v"}})),
            Some("mine"),
        )
        .unwrap();
        assert_eq!(w.name, "mine");
        assert_eq!(w.headers.unwrap()["K"], "v");
        assert!(!w.use_proxy);
        assert!(w.user_name.is_none() && w.password.is_none());
    }

    #[test]
    fn validate_refuses_bad_urls_and_names() {
        for body in [
            json!({"name":"h","url":"not a url"}),
            json!({"name":"h","url":"ftp://x/y"}),
            json!({"name":"h"}),
            json!({"name":"h w","url":"http://x/y"}),
            json!({"name":"h/w","url":"http://x/y"}),
            json!({"url":"http://x/y"}),
        ] {
            let e = validate(&obj(body.clone()), None).unwrap_err();
            assert_eq!(e.message, INVALID, "{body}");
            assert_eq!(status(e), StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn validate_refuses_unbindable_shapes() {
        for body in [
            json!({"name":1,"url":"http://x/y"}),
            json!({"name":"h","url":"http://x/y","use_proxy":"yes"}),
            json!({"name":"h","url":"http://x/y","headers":["a"]}),
            json!({"name":"h","url":"http://x/y","headers":{"a":1}}),
        ] {
            let e = validate(&obj(body.clone()), None).unwrap_err();
            assert_eq!(status(e), StatusCode::UNSUPPORTED_MEDIA_TYPE, "{body}");
        }
    }

    fn hook(pw: bool, user: Option<&str>) -> Webhook {
        Webhook {
            id: Uuid::nil(),
            name: "h".into(),
            url: "http://x/a".into(),
            description: None,
            headers: None,
            user_name: user.map(str::to_string),
            has_password: pw,
            use_proxy: false,
        }
    }

    #[test]
    fn docs_hide_the_password_and_follow_the_observed_quirk() {
        let w = hook(true, Some("u"));
        let single = w.doc(View::Single);
        assert_eq!(
            single,
            json!({"name":"h","url":"http://x/a","user_name":"u","use_proxy":false,
                "has_password":false,"is_pwd_updated":""})
        );
        assert_eq!(w.doc(View::List)["has_password"], true);
        let bare = hook(false, None).doc(View::List);
        assert_eq!(bare["has_password"], false);
        assert!(bare.get("user_name").is_none() && bare.get("description").is_none());
        let mut with_headers = hook(false, None);
        with_headers.headers = Some(json!({"X-A":"1"}));
        with_headers.description = Some("c".into());
        let d = with_headers.doc(View::Single);
        assert_eq!(d["headers"], json!({"X-A":"1"}));
        assert_eq!(d["description"], "c");
    }

    #[test]
    fn errors_carry_the_observed_texts() {
        assert_eq!(
            name_taken("a").message,
            "Webhook with name a already exists"
        );
        assert_eq!(url_taken("u").message, "Webhook with url u already exists");
        assert_eq!(not_found("a").message, "Webhook with name a not found");
        assert_eq!(read_not_found().message, "Failed to get requested webhook");
        assert_eq!(
            unrecognized("r1", "W").message,
            "Found Invalid Policy: rule r1 triggers an unrecognized webhook W"
        );
        assert_eq!(status(name_taken("a")), StatusCode::CONFLICT);
    }

    #[test]
    fn rule_webhooks_lists_every_named_hook() {
        let rules = vec![
            json!({"name":"r1","actions":{"webhooks":["a","b"]}}),
            json!({"name":"r2","actions":{}}),
            json!({"name":"r3","actions":{"webhooks":["c"]}}),
        ];
        assert_eq!(
            rule_webhooks(&rules),
            vec![
                ("r1".to_string(), "a".to_string()),
                ("r1".into(), "b".into()),
                ("r3".into(), "c".into())
            ]
        );
    }
}
