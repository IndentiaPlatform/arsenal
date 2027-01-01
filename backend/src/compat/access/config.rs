//! Access configuration document and typed configuration reads (plan task
//! 5.5; REQ-ACCESS-063, 114).
//!
//! The fork has no free-form Access configuration: every value below is
//! derived from the native state it governs (password policy and lockout from
//! the server configuration, anonymous access from the guest-access policy,
//! the enabled realms from `ldap_configs`/`saml_configs`/`oidc_configs`, the
//! token thresholds from `access_tokens.rs`, the default token expiry from
//! `token_config.rs`). [`effective`] assembles them into one document:
//!
//! - `GET /access/api/v1/config` → `{"value": "<the document as JSON text>"}`;
//! - `PUT` replaces, `PATCH` merges (RFC 7386) a `{"value": "<JSON text>"}`
//!   document → `204`. A write is accepted only when the result differs from
//!   the effective document in nothing but the writable keys
//!   ([`WRITABLE`]: the default token expiry); any other difference is `400`
//!   naming the key, so the API never stores a switch the server would then
//!   ignore. Sending back what `GET` answered is a no-op `204`.
//! - The typed reads (`/config/<sub path>`, [`READS`]) answer the matching
//!   subtree of the same document, so the two views cannot drift.
//! - `PUT` on the subtrees of [`SUB_WRITES`] follows the same rule.
//!
//! Security: `PATCH /access/api/v1/config` is on the anonymous list
//! (`platform/anonymous.rs`) because the original answers an empty document
//! with `400` before authentication. [`patch_gate`] keeps it at that: an
//! empty body is `400` for everyone, every other anonymous call `401`, a
//! non-admin `403`. Every other route here is admin only.

use axum::{
    body::Bytes,
    extract::State,
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::access_tokens::{PERSIST_THRESHOLD_SECS, REVOCABLE_THRESHOLD_SECS};
use crate::compat::auth::{
    unauthorized, unscoped_admin_refusal, CompatAdmin, CompatPrincipal, AUTH_REQUIRED,
};
use crate::compat::error::{error_for_path, AccessError};
use crate::services::password_policy::PasswordPolicyConfig;

use super::{authconfig, environments, token_config, users};

/// The configuration document.
pub const CONFIG_PATH: &str = "/access/api/v1/config";

/// The answer to an empty document.
pub const EMPTY_MESSAGE: &str = "Invalid payload; 'config' is empty";
/// The answer to a `value` that is not a JSON object document.
pub const MALFORMED_MESSAGE: &str = "Invalid payload; 'config' is malformed";

/// Typed reads: `(path under /access/api/v1/config/, JSON pointer into the
/// document)`. The environments, lock policy, basic-authentication and
/// default-expiry reads keep their own routes (`environments.rs`,
/// `users.rs`, `authconfig.rs`, `token_config.rs`).
pub const READS: &[(&str, &str)] = &[
    ("permissions", "/permissions"),
    ("project/v2/client_enabled", "/project/v2/client_enabled"),
    (
        "project/v2/share_with_all_enabled",
        "/project/v2/share_with_all_enabled",
    ),
    ("security/anonymous", "/security/anonymous"),
    (
        "security/authentication/basic_authentication_enforce_mfa",
        "/security/authentication/basic_authentication_enforce_mfa",
    ),
    (
        "security/authentication/enabled_realms",
        "/security/authentication/enabled_realms",
    ),
    (
        "security/authentication/ldap",
        "/security/authentication/ldap",
    ),
    (
        "security/authentication/mtls",
        "/security/authentication/mtls",
    ),
    (
        "security/authentication/oauth",
        "/security/authentication/oauth",
    ),
    (
        "security/authentication/password_encryption",
        "/security/authentication/password_encryption",
    ),
    (
        "security/authentication/saml",
        "/security/authentication/saml",
    ),
    ("security/password_policy", "/security/password_policy"),
    (
        "security/password_policy_enabled",
        "/security/password_policy_enabled",
    ),
    ("security/tls", "/security/tls"),
    ("shared", "/shared"),
    ("token/allow_basic_auth", "/token/allow_basic_auth"),
    ("token/restricted_scope", "/token/restricted_scope"),
];

/// Subtrees that also take a `PUT` (REQ-ACCESS-114 routes).
pub const SUB_WRITES: &[&str] = &[
    "permissions",
    "security/authentication/basic_authentication_enforce_mfa",
    "security/authentication/mtls",
    "security/authentication/oauth",
];

/// Leaves a write may change, as JSON pointers into the document.
pub const WRITABLE: &[&str] = &["/token/default_expiry/default_token_expiration"];

/// The native values the document is derived from.
#[derive(Debug, Clone)]
pub struct Inputs {
    pub anonymous: bool,
    pub policy: PasswordPolicyConfig,
    /// `(threshold, duration minutes, password expiry days)`.
    pub lock: (u32, i64, u32),
    /// Realm names besides `internal` with an enabled provider.
    pub realms: Vec<&'static str>,
    pub default_expiry: i64,
}

fn count(required: bool) -> u32 {
    u32::from(required)
}

/// The configuration document of [`Inputs`].
pub fn document(i: &Inputs) -> Value {
    let p = &i.policy;
    let mut realms = vec!["internal"];
    realms.extend(i.realms.iter().copied());
    json!({
        "environments": environments::limits_document(),
        "permissions": { "v2_enabled": true },
        "project": { "v2": {
            "client_enabled": { "enabled": false },
            "share_with_all_enabled": { "enabled": false },
        }},
        "security": {
            "anonymous": { "enabled": i.anonymous },
            "password_policy": {
                "length": p.min_length,
                "max_length": p.max_length,
                "uppercase": count(p.require_uppercase),
                "lowercase": count(p.require_lowercase),
                "digit": count(p.require_digit),
                "special_char": count(p.require_special),
                // The native policy never compares the password with the name.
                "cannot_match_username": false,
            },
            // The minimum length is always enforced.
            "password_policy_enabled": { "enabled": true },
            "user_lock_policy": users::lock_policy_doc(i.lock.0, i.lock.1, i.lock.2),
            "tls": { "enabled": false },
            "authentication": {
                "basic_authentication_enabled": authconfig::basic_auth_doc(),
                "basic_authentication_enforce_mfa": { "basic_authentication_enforce_mfa": false },
                "enabled_realms": { "realms": realms },
                // Only clear-text passwords are accepted.
                "password_encryption": { "password_encryption": "UNSUPPORTED" },
                "ldap": {
                    "force-group-member-att-full-dn": false,
                    "apply-headless-validation": false,
                    "connect-timeout-millis": 10_000,
                    "read-timeout-millis": 15_000,
                },
                "mtls": {
                    "enabled": false,
                    "header_name": "",
                    "cache_expiry_secs": 0,
                    "extraction_regex": "",
                },
                "oauth": {
                    "auto-pair-users": false,
                    "skip-user-info-call": false,
                    "use-access-token": false,
                    "populate-groups-from-token": false,
                },
                "saml": { "persistUserGroups": false },
            },
        },
        "shared": {
            "client_cache_ttl_seconds_global": 0,
            "token_revocable_expiry_threshold": REVOCABLE_THRESHOLD_SECS,
            "token_minimum_revocable_expiry": PERSIST_THRESHOLD_SECS,
        },
        "token": {
            "default_expiry": { token_config::FIELD: i.default_expiry },
            // An access token is accepted as the Basic password (compat/auth.rs).
            "allow_basic_auth": { "enabled": true },
            "restricted_scope": { "enabled": false },
        },
    })
}

/// RFC 7386 JSON merge patch.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(p) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let t = target.as_object_mut().expect("object");
    for (k, v) in p {
        if v.is_null() {
            t.remove(k);
        } else {
            merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
        }
    }
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// JSON pointers (under `prefix`) of the leaves where `a` and `b` differ, in
/// key order; a key present on one side only is a difference at that key.
pub fn diff(prefix: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                let p = format!("{prefix}/{}", escape(k));
                match (x.get(k), y.get(k)) {
                    (Some(l), Some(r)) => diff(&p, l, r, out),
                    _ => out.push(p),
                }
            }
        }
        _ if a == b => {}
        _ => out.push(prefix.to_string()),
    }
}

fn bad(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

/// The change a write may apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub default_expiry: Option<i64>,
}

/// Check a desired document against the effective one: only [`WRITABLE`]
/// leaves may differ, and they must be valid.
pub fn plan_change(effective: &Value, desired: &Value) -> Result<Change, AccessError> {
    let mut changed = Vec::new();
    diff("", effective, desired, &mut changed);
    let mut change = Change {
        default_expiry: None,
    };
    for p in changed {
        if p == WRITABLE[0] {
            let v = desired.pointer(&p).cloned().unwrap_or(Value::Null);
            change.default_expiry = Some(token_config::parse_body(
                &json!({ token_config::FIELD: v }),
            )?);
            continue;
        }
        let key = p.trim_start_matches('/').replace('/', ".");
        return Err(bad(format!(
            "Configuration key '{key}' cannot be changed on this server"
        )));
    }
    Ok(change)
}

/// Whether a body is an empty configuration document: no body, `{}`, or an
/// empty / null `value`.
pub fn is_empty_document(body: &[u8]) -> bool {
    if body.iter().all(u8::is_ascii_whitespace) {
        return true;
    }
    let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    match m.get("value") {
        None => m.is_empty(),
        Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty() || s.trim() == "{}",
        Some(Value::Object(o)) => o.is_empty(),
        Some(_) => false,
    }
}

/// The document of a `{"value": "<JSON object text>"}` body (a `value`
/// given as an object is accepted too).
pub fn parse_document(body: &[u8]) -> Result<Value, AccessError> {
    if is_empty_document(body) {
        return Err(bad(EMPTY_MESSAGE));
    }
    let outer: Value = serde_json::from_slice(body).map_err(|_| bad(MALFORMED_MESSAGE))?;
    let doc = match outer.get("value") {
        Some(Value::String(s)) => {
            serde_json::from_str::<Value>(s).map_err(|_| bad(MALFORMED_MESSAGE))?
        }
        Some(v @ Value::Object(_)) => v.clone(),
        _ => return Err(bad(MALFORMED_MESSAGE)),
    };
    if !doc.is_object() {
        return Err(bad(MALFORMED_MESSAGE));
    }
    Ok(doc)
}

/// The decision for `PATCH /access/api/v1/config` before the handler does
/// anything: an empty document is `400` for every caller (observed: checked
/// before authentication), any other anonymous call `401`, a non-admin or a
/// repository-restricted token `403`.
pub fn patch_gate(
    principal: &CompatPrincipal,
    body: &[u8],
    path: &str,
) -> Result<AuthExtension, Response> {
    if is_empty_document(body) {
        return Err(bad(EMPTY_MESSAGE).into_response());
    }
    let user = match principal {
        CompatPrincipal::Anonymous => return Err(unauthorized(path, AUTH_REQUIRED)),
        CompatPrincipal::User(u) => u,
    };
    if let Some(message) = unscoped_admin_refusal(user) {
        return Err(error_for_path(path, StatusCode::FORBIDDEN, message).into_response());
    }
    Ok(user.clone())
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AccessError::internal(e)
}

/// The realms with an enabled native provider.
async fn enabled_realms(state: &SharedState) -> Result<Vec<&'static str>, AccessError> {
    let (ldap, saml, oidc): (bool, bool, bool) = arsenal_store::query_as(
        "SELECT EXISTS (SELECT 1 FROM ldap_configs WHERE is_enabled), \
                EXISTS (SELECT 1 FROM saml_configs WHERE is_enabled), \
                EXISTS (SELECT 1 FROM oidc_configs WHERE is_enabled)",
    )
    .fetch_one(&state.db)
    .await
    .map_err(db_err)?;
    Ok([(ldap, "ldap"), (saml, "saml"), (oidc, "oauth")]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect())
}

/// The effective configuration document.
pub async fn effective(state: &SharedState) -> Result<Value, AccessError> {
    let c = &state.config;
    Ok(document(&Inputs {
        anonymous: state.guest_access_policy.is_enabled().await,
        policy: PasswordPolicyConfig::from_config(c),
        lock: (
            c.account_lockout_threshold,
            c.account_lockout_duration_minutes,
            c.password_expiry_days,
        ),
        realms: enabled_realms(state).await?,
        default_expiry: token_config::default_expiry(&state.db).await,
    }))
}

async fn apply(
    state: &SharedState,
    admin: &AuthExtension,
    effective: &Value,
    desired: &Value,
) -> Result<StatusCode, AccessError> {
    let change = plan_change(effective, desired)?;
    if let Some(seconds) = change.default_expiry {
        token_config::store(&state.db, seconds, admin.user_id).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn read_all(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> Result<Json<Value>, AccessError> {
    let doc = effective(&state).await?;
    Ok(Json(json!({ "value": doc.to_string() })))
}

async fn replace_all(
    State(state): State<SharedState>,
    CompatAdmin(admin): CompatAdmin,
    body: Bytes,
) -> Result<StatusCode, AccessError> {
    let desired = parse_document(&body)?;
    let current = effective(&state).await?;
    apply(&state, &admin, &current, &desired).await
}

async fn patch_all(
    State(state): State<SharedState>,
    Extension(principal): Extension<CompatPrincipal>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let admin = match patch_gate(&principal, &body, uri.path()) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let result = async {
        let patch = parse_document(&body)?;
        let current = effective(&state).await?;
        let mut desired = current.clone();
        merge_patch(&mut desired, &patch);
        apply(&state, &admin, &current, &desired).await
    }
    .await;
    result.into_response()
}

/// The JSON pointer of a typed read below [`CONFIG_PATH`].
fn pointer_of(uri: &Uri) -> Option<&'static str> {
    let sub = uri.path().strip_prefix(CONFIG_PATH)?.trim_matches('/');
    READS.iter().find(|(p, _)| *p == sub).map(|(_, ptr)| *ptr)
}

async fn read_sub(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    uri: Uri,
) -> Result<Json<Value>, AccessError> {
    let ptr =
        pointer_of(&uri).ok_or_else(|| AccessError::new(StatusCode::NOT_FOUND, "Not found"))?;
    let doc = effective(&state).await?;
    Ok(Json(doc.pointer(ptr).cloned().unwrap_or(Value::Null)))
}

async fn write_sub(
    State(state): State<SharedState>,
    CompatAdmin(admin): CompatAdmin,
    uri: Uri,
    body: Bytes,
) -> Result<StatusCode, AccessError> {
    let ptr =
        pointer_of(&uri).ok_or_else(|| AccessError::new(StatusCode::NOT_FOUND, "Not found"))?;
    let sub: Value = serde_json::from_slice(&body).map_err(|_| bad("Invalid JSON body"))?;
    if !sub.is_object() {
        return Err(bad("Invalid JSON body"));
    }
    let current = effective(&state).await?;
    let mut desired = current.clone();
    if let Some(slot) = desired.pointer_mut(ptr) {
        *slot = sub;
    }
    apply(&state, &admin, &current, &desired).await
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    let r = Router::new().route(CONFIG_PATH, get(read_all).put(replace_all).patch(patch_all));
    READS.iter().fold(r, |r, (sub, _)| {
        let path = format!("{CONFIG_PATH}/{sub}");
        if SUB_WRITES.contains(sub) {
            r.route(&path, get(read_sub).put(write_sub))
        } else {
            r.route(&path, get(read_sub))
        }
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::access_scope::AccessScope;

    fn inputs() -> Inputs {
        Inputs {
            anonymous: true,
            policy: PasswordPolicyConfig {
                require_digit: true,
                ..PasswordPolicyConfig::default()
            },
            lock: (5, 15, 0),
            realms: vec!["ldap"],
            default_expiry: 3600,
        }
    }

    fn user(is_admin: bool) -> CompatPrincipal {
        CompatPrincipal::User(AuthExtension {
            username: "u".into(),
            is_admin,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        })
    }

    #[test]
    fn every_read_resolves_to_an_object() {
        let doc = document(&inputs());
        for (sub, ptr) in READS {
            assert!(doc.pointer(ptr).is_some_and(Value::is_object), "{sub}");
        }
        for sub in SUB_WRITES {
            assert!(READS.iter().any(|(p, _)| p == sub), "{sub}");
        }
    }

    #[test]
    fn typed_reads_carry_the_spec_fields() {
        let doc = document(&inputs());
        let pp = &doc["security"]["password_policy"];
        assert_eq!(pp["length"], json!(8));
        assert_eq!(pp["digit"], json!(1));
        assert_eq!(pp["uppercase"], json!(0));
        assert!(doc["shared"]["token_revocable_expiry_threshold"].is_number());
        assert_eq!(doc["security"]["anonymous"]["enabled"], json!(true));
        assert_eq!(
            doc["security"]["authentication"]["enabled_realms"]["realms"],
            json!(["internal", "ldap"])
        );
        let m = &doc["security"]["authentication"]["mtls"];
        for k in [
            "enabled",
            "header_name",
            "cache_expiry_secs",
            "extraction_regex",
        ] {
            assert!(m.get(k).is_some(), "{k}");
        }
        assert_eq!(
            doc.pointer(WRITABLE[0]),
            Some(&json!(3600)),
            "the writable leaf exists"
        );
    }

    #[test]
    fn merge_patch_follows_rfc7386() {
        let mut t = json!({"a": {"b": 1, "c": 2}, "d": 3});
        merge_patch(&mut t, &json!({"a": {"b": null, "e": 4}, "d": [1]}));
        assert_eq!(t, json!({"a": {"c": 2, "e": 4}, "d": [1]}));
    }

    #[test]
    fn diff_names_changed_added_and_removed_leaves() {
        let mut out = Vec::new();
        diff(
            "",
            &json!({"a": {"b": 1}, "c": 1, "x/y": 1}),
            &json!({"a": {"b": 2}, "d": 1, "x/y": 1}),
            &mut out,
        );
        assert_eq!(out, vec!["/a/b", "/c", "/d"]);
    }

    #[test]
    fn writing_back_the_effective_document_is_a_no_op() {
        let doc = document(&inputs());
        assert_eq!(
            plan_change(&doc, &doc).unwrap(),
            Change {
                default_expiry: None
            }
        );
    }

    #[test]
    fn only_the_default_expiry_may_change() {
        let doc = document(&inputs());
        let mut d = doc.clone();
        merge_patch(
            &mut d,
            &json!({"token": {"default_expiry": {"default_token_expiration": 60}}}),
        );
        assert_eq!(plan_change(&doc, &d).unwrap().default_expiry, Some(60));
        let mut neg = doc.clone();
        merge_patch(
            &mut neg,
            &json!({"token": {"default_expiry": {"default_token_expiration": -1}}}),
        );
        assert_eq!(
            plan_change(&doc, &neg).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        for patch in [
            json!({"security": {"anonymous": {"enabled": false}}}),
            json!({"security": {"authentication": {"mtls": {"enabled": true}}}}),
            json!({"extra": 1}),
            json!({"shared": null}),
        ] {
            let mut d = doc.clone();
            merge_patch(&mut d, &patch);
            let e = plan_change(&doc, &d).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{patch}");
        }
    }

    #[test]
    fn empty_documents_are_recognised() {
        for b in [
            &b""[..],
            b"  ",
            b"{}",
            br#"{"value":""}"#,
            br#"{"value":null}"#,
            br#"{"value":"{}"}"#,
            br#"{"value":{}}"#,
        ] {
            assert!(is_empty_document(b), "{}", String::from_utf8_lossy(b));
            assert_eq!(
                parse_document(b).unwrap_err().body()["errors"][0]["message"],
                json!(EMPTY_MESSAGE)
            );
        }
        for b in [&b"{bad"[..], br#"{"value":"x"}"#, br#"{"other":1}"#] {
            assert!(!is_empty_document(b), "{}", String::from_utf8_lossy(b));
        }
    }

    #[test]
    fn malformed_documents_are_refused() {
        for b in [
            &b"{bad"[..],
            br#"{"value":"{bad"}"#,
            br#"{"value":"[1]"}"#,
            br#"{"value":7}"#,
            br#"{"other":1}"#,
        ] {
            let e = parse_document(b).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
            assert_eq!(e.body()["errors"][0]["message"], json!(MALFORMED_MESSAGE));
        }
        assert_eq!(
            parse_document(br#"{"value":"{\"a\":1}"}"#).unwrap(),
            json!({"a": 1})
        );
    }

    #[test]
    fn anonymous_patch_is_400_only_for_an_empty_document_else_401() {
        let anon = CompatPrincipal::Anonymous;
        for b in [&b"{}"[..], b"", br#"{"value":""}"#] {
            let r = patch_gate(&anon, b, CONFIG_PATH).unwrap_err();
            assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        }
        for b in [
            &br#"{"value":"{\"a\":1}"}"#[..],
            b"{bad",
            br#"{"value":"{bad"}"#,
            br#"{"x":1}"#,
        ] {
            let r = patch_gate(&anon, b, CONFIG_PATH).unwrap_err();
            assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        }
    }

    #[test]
    fn non_admin_patch_is_403_and_admin_passes() {
        let body = br#"{"value":"{\"a\":1}"}"#;
        let r = patch_gate(&user(false), body, CONFIG_PATH).unwrap_err();
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert!(patch_gate(&user(true), body, CONFIG_PATH).is_ok());
    }

    #[test]
    fn pointer_of_maps_only_the_listed_reads() {
        let u: Uri = "/access/api/v1/config/security/tls".parse().unwrap();
        assert_eq!(pointer_of(&u), Some("/security/tls"));
        let u: Uri = "/access/api/v1/config/nope".parse().unwrap();
        assert_eq!(pointer_of(&u), None);
    }

    #[test]
    fn router_builds_without_overlap() {
        let _ = routes();
    }
}
