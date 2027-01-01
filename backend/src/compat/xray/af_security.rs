//! Global security policies (plan task 9.5; REQ-XRAY-POLICIES-045, 073).
//!
//! - `GET /xray/api/v1/repositoriesPolicies`: repository name → the names of
//!   the policies its active watches apply (watches naming the repository).
//! - `GET|PUT /artifactory/api/security/userLockPolicy` `{enabled,
//!   loginAttempts}` and `GET|PUT /artifactory/api/security/configuration/
//!   passwordExpirationPolicy` `{enabled,passwordMaxAge,notifyByEmail}`.
//! - `PUT|PATCH /access/api/v1/config/security/password_policy` and
//!   `PUT .../user_lock_policy`, next to the reads of
//!   [`crate::compat::access::config`] and [`crate::compat::access::users`].
//!
//! The lockout and expiry are the fork's server configuration
//! (`ACCOUNT_LOCKOUT_THRESHOLD`, `PASSWORD_EXPIRY_DAYS`, the password policy
//! variables), read once at start. As in the Access configuration document, a
//! write is accepted when it leaves the enforced policy as it is (writing back
//! what `GET` answered is a `200`/`204`) and refused with `400` naming the
//! setting otherwise, so the API never reports a policy the server does not
//! enforce. `enabled` of the lock policy follows `loginAttempts` (observed).
//! The one stored value: while expiry is off, `passwordMaxAge` and
//! `notifyByEmail` are dormant (nothing expires), so they are kept in
//! `compat_xr_settings` under [`EXPIRY_KEY`] and read back as written.

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::access::config::{effective, merge_patch, plan_change};
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::bearer::access_plain;
use crate::compat::error::{AccessError, ArtifactoryError, XrayError};
use crate::error::AppError;

pub const LOCK_PATH: &str = "/artifactory/api/security/userLockPolicy";
pub const EXPIRY_PATH: &str = "/artifactory/api/security/configuration/passwordExpirationPolicy";
pub const ACC_PASSWORD_PATH: &str = "/access/api/v1/config/security/password_policy";
pub const ACC_LOCK_PATH: &str = "/access/api/v1/config/security/user_lock_policy";

pub const LOCK_UPDATED: &str = "UserLockPolicy was successfully updated";
pub const EXPIRY_UPDATED: &str = "Successfully updated password expiration policy";
/// `400` of an Access policy body that does not parse (observed).
pub const ACC_PARSE: &str = "Error occurred when parsing the json input";
pub const BAD_BODY: &str = "Failed to parse request body";
pub const LOCK_FIXED: &str = "The user lock policy is set by the server configuration \
     (ACCOUNT_LOCKOUT_THRESHOLD) and cannot be changed here";
pub const EXPIRY_FIXED: &str = "The password expiration policy is set by the server \
     configuration (PASSWORD_EXPIRY_DAYS) and cannot be changed here";

/// The `compat_xr_settings` row of the dormant expiry values.
pub const EXPIRY_KEY: &str = "af/passwordExpirationPolicy";
/// `passwordMaxAge` of a never-written, disabled policy (the original's default).
pub const DEFAULT_MAX_AGE: i64 = 60;

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/xray/api/v1/repositoriesPolicies",
            get(repositories_policies),
        )
        .route(LOCK_PATH, get(lock_read).put(lock_write))
        .route(EXPIRY_PATH, get(expiry_read).put(expiry_write))
        .route(
            ACC_PASSWORD_PATH,
            put(password_policy_write).patch(password_policy_write),
        )
        .route(ACC_LOCK_PATH, put(acc_lock_write))
}

// --- repositoriesPolicies ---------------------------------------------------

/// `{repo: [policy, ..]}` of `(repo, policy)` pairs, names sorted and unique.
pub fn repositories_map(pairs: &[(String, String)]) -> Value {
    let mut m: std::collections::BTreeMap<&str, std::collections::BTreeSet<&str>> =
        Default::default();
    for (repo, policy) in pairs {
        m.entry(repo).or_default().insert(policy);
    }
    let out: Map<String, Value> = m
        .into_iter()
        .map(|(r, ps)| (r.to_string(), json!(ps.into_iter().collect::<Vec<_>>())))
        .collect();
    Value::Object(out)
}

async fn repositories_policies(State(state): State<SharedState>, _u: CompatUser) -> Response {
    let pairs: Result<Vec<(String, String)>, arsenal_store::Error> = arsenal_store::query_as(
        r#"SELECT r.value->>'name', p.name FROM compat_xr_watches w CROSS JOIN LATERAL jsonb_array_elements(CASE WHEN jsonb_typeof(w.resources) = 'array' THEN w.resources ELSE '[]'::jsonb END) r JOIN compat_xr_watch_policies wp ON wp.watch_id = w.id JOIN compat_xr_policies p ON p.id = wp.policy_id WHERE w.active AND r.value->>'type' = 'repository' AND r.value->>'name' IS NOT NULL"#,
    )
    .fetch_all(&state.db)
    .await;
    match pairs {
        Ok(p) => Json(repositories_map(&p)).into_response(),
        Err(e) => XrayError::from(AppError::Database(e.to_string())).into_response(),
    }
}

// --- Artifactory lock policy ------------------------------------------------

/// The Artifactory lock policy of the native threshold.
pub fn lock_doc(threshold: u32) -> Value {
    json!({ "enabled": threshold > 0, "loginAttempts": threshold })
}

fn object(body: &[u8]) -> Result<Map<String, Value>, String> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(BAD_BODY.to_string()),
    }
}

/// Check a `PUT userLockPolicy` body against the native threshold. `enabled`
/// is ignored (it follows `loginAttempts`); a missing `loginAttempts` keeps
/// the current value.
pub fn plan_lock(threshold: u32, body: &[u8]) -> Result<(), String> {
    let m = object(body)?;
    let attempts = match m.get("loginAttempts") {
        None => u64::from(threshold),
        Some(v) => v.as_u64().ok_or_else(|| BAD_BODY.to_string())?,
    };
    if m.get("enabled").is_some_and(|v| !v.is_boolean()) {
        return Err(BAD_BODY.to_string());
    }
    if attempts == u64::from(threshold) {
        Ok(())
    } else {
        Err(LOCK_FIXED.to_string())
    }
}

fn af_bad(message: String) -> Response {
    ArtifactoryError::new(StatusCode::BAD_REQUEST, message).into_response()
}

fn text_ok(message: &'static str) -> Response {
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "text/plain")],
        message,
    )
        .into_response()
}

async fn lock_read(State(state): State<SharedState>, _a: CompatAdmin) -> Json<Value> {
    Json(lock_doc(state.config.account_lockout_threshold))
}

async fn lock_write(State(state): State<SharedState>, _a: CompatAdmin, body: Bytes) -> Response {
    match plan_lock(state.config.account_lockout_threshold, &body) {
        Ok(()) => text_ok(LOCK_UPDATED),
        Err(m) => af_bad(m),
    }
}

// --- Artifactory password expiration policy ---------------------------------

/// The expiry document: the native expiry when it is on, else the dormant
/// stored values over the defaults.
pub fn expiry_doc(days: u32, notify: bool, stored: Option<&Value>) -> Value {
    if days > 0 {
        return json!({ "enabled": true, "passwordMaxAge": days, "notifyByEmail": notify });
    }
    let max_age = stored
        .and_then(|s| s.get("passwordMaxAge"))
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_MAX_AGE);
    let notify = stored
        .and_then(|s| s.get("notifyByEmail"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    json!({ "enabled": false, "passwordMaxAge": max_age, "notifyByEmail": notify })
}

/// Apply a `PUT passwordExpirationPolicy` body to `current`. `Ok(Some(doc))`
/// is the dormant document to store, `Ok(None)` an unchanged native policy.
pub fn plan_expiry(current: &Value, days: u32, body: &[u8]) -> Result<Option<Value>, String> {
    let m = object(body)?;
    let mut desired = current.clone();
    for (k, v) in &m {
        let ok = match k.as_str() {
            "enabled" | "notifyByEmail" => v.is_boolean(),
            "passwordMaxAge" => v.as_i64().is_some_and(|n| n > 0),
            _ => continue,
        };
        if !ok {
            return Err(BAD_BODY.to_string());
        }
        desired[k.as_str()] = v.clone();
    }
    if days > 0 {
        return if &desired == current {
            Ok(None)
        } else {
            Err(EXPIRY_FIXED.to_string())
        };
    }
    if desired["enabled"] != json!(false) {
        return Err(EXPIRY_FIXED.to_string());
    }
    Ok(Some(json!({
        "passwordMaxAge": desired["passwordMaxAge"],
        "notifyByEmail": desired["notifyByEmail"],
    })))
}

async fn stored_expiry(db: &StorePool) -> Result<Option<Value>, arsenal_store::Error> {
    arsenal_store::query_scalar("SELECT value FROM compat_xr_settings WHERE name = $1")
        .bind(EXPIRY_KEY)
        .fetch_optional(db)
        .await
}

async fn current_expiry(state: &SharedState) -> Result<Value, arsenal_store::Error> {
    let c = &state.config;
    let notify = c.password_expiry_days > 0 && !c.password_expiry_warning_days.is_empty();
    let stored = stored_expiry(&state.db).await?;
    Ok(expiry_doc(c.password_expiry_days, notify, stored.as_ref()))
}

fn af_db(e: arsenal_store::Error) -> Response {
    ArtifactoryError::from(AppError::Database(e.to_string())).into_response()
}

async fn expiry_read(State(state): State<SharedState>, _a: CompatAdmin) -> Response {
    match current_expiry(&state).await {
        Ok(doc) => Json(doc).into_response(),
        Err(e) => af_db(e),
    }
}

async fn expiry_write(State(state): State<SharedState>, _a: CompatAdmin, body: Bytes) -> Response {
    let current = match current_expiry(&state).await {
        Ok(doc) => doc,
        Err(e) => return af_db(e),
    };
    match plan_expiry(&current, state.config.password_expiry_days, &body) {
        Ok(None) => text_ok(EXPIRY_UPDATED),
        Ok(Some(doc)) => {
            let stored = arsenal_store::query(
                "INSERT INTO compat_xr_settings (name, value) VALUES ($1, $2)
                 ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
            )
            .bind(EXPIRY_KEY)
            .bind(&doc)
            .execute(&state.db)
            .await;
            match stored {
                Ok(_) => text_ok(EXPIRY_UPDATED),
                Err(e) => af_db(e),
            }
        }
        Err(m) => af_bad(m),
    }
}

// --- Access security configuration writes -----------------------------------

/// Whether every key of `body` that `current` knows carries a value of the
/// same JSON kind (an integer for a number, a boolean for a boolean).
pub fn typed_like(current: &Value, body: &Map<String, Value>) -> bool {
    body.iter().all(|(k, v)| match current.get(k) {
        Some(Value::Number(_)) => v.is_i64() || v.is_u64(),
        Some(Value::Bool(_)) => v.is_boolean(),
        Some(_) => true,
        None => true,
    })
}

/// The subtree of the effective document at `pointer` with `body` merged in,
/// next to the whole desired document; `Err` when the body does not parse.
pub fn desired_with(
    effective: &Value,
    pointer: &str,
    body: &[u8],
) -> Result<(Value, Value), Response> {
    let parse_err = || access_plain(StatusCode::BAD_REQUEST, ACC_PARSE);
    let Ok(Value::Object(patch)) = serde_json::from_slice::<Value>(body) else {
        return Err(parse_err());
    };
    let current = effective.pointer(pointer).cloned().unwrap_or(Value::Null);
    if !typed_like(&current, &patch) {
        return Err(parse_err());
    }
    let mut sub = current;
    merge_patch(&mut sub, &Value::Object(patch));
    let mut desired = effective.clone();
    if let Some(slot) = desired.pointer_mut(pointer) {
        *slot = sub.clone();
    }
    Ok((sub, desired))
}

async fn access_write(state: &SharedState, pointer: &str, body: &[u8]) -> Result<Value, Response> {
    let current = effective(state)
        .await
        .map_err(IntoResponse::into_response)?;
    let (sub, desired) = desired_with(&current, pointer, body)?;
    plan_change(&current, &desired).map_err(AccessError::into_response)?;
    Ok(sub)
}

async fn password_policy_write(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    body: Bytes,
) -> Response {
    match access_write(&state, "/security/password_policy", &body).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(r) => r,
    }
}

async fn acc_lock_write(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    body: Bytes,
) -> Response {
    match access_write(&state, "/security/user_lock_policy", &body).await {
        Ok(sub) => Json(sub).into_response(),
        Err(r) => r,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::access::config::{document, Inputs};
    use crate::services::password_policy::PasswordPolicyConfig;

    fn doc() -> Value {
        document(&Inputs {
            anonymous: false,
            policy: PasswordPolicyConfig::default(),
            lock: (5, 30, 0),
            realms: vec![],
            default_expiry: 3600,
        })
    }

    async fn body_of(r: Response) -> (StatusCode, String) {
        let s = r.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let b = axum::body::to_bytes(r.into_body(), 64 * 1024)
            .await
            .unwrap();
        (s, String::from_utf8_lossy(&b).into_owned())
    }

    #[test]
    fn repositories_map_groups_sorted_unique_names() {
        let p = |r: &str, n: &str| (r.to_string(), n.to_string());
        let m = repositories_map(&[p("b", "s2"), p("a", "l1"), p("b", "s1"), p("b", "s2")]);
        assert_eq!(m, json!({ "a": ["l1"], "b": ["s1", "s2"] }));
        assert_eq!(repositories_map(&[]), json!({}));
    }

    #[test]
    fn lock_policy_enabled_follows_login_attempts() {
        assert_eq!(lock_doc(5), json!({ "enabled": true, "loginAttempts": 5 }));
        assert_eq!(lock_doc(0), json!({ "enabled": false, "loginAttempts": 0 }));
        assert_eq!(
            plan_lock(5, br#"{"enabled":false,"loginAttempts":5}"#),
            Ok(())
        );
        assert_eq!(plan_lock(5, br#"{"enabled":true}"#), Ok(()));
        assert_eq!(
            plan_lock(5, br#"{"loginAttempts":3}"#),
            Err(LOCK_FIXED.into())
        );
        for bad in [
            &b"x"[..],
            b"[]",
            br#"{"loginAttempts":"5"}"#,
            br#"{"enabled":1}"#,
        ] {
            assert_eq!(plan_lock(5, bad), Err(BAD_BODY.into()));
        }
    }

    #[test]
    fn expiry_doc_reads_native_or_dormant_values() {
        assert_eq!(
            expiry_doc(90, true, Some(&json!({"passwordMaxAge": 7}))),
            json!({ "enabled": true, "passwordMaxAge": 90, "notifyByEmail": true })
        );
        assert_eq!(
            expiry_doc(0, true, None),
            json!({ "enabled": false, "passwordMaxAge": 60, "notifyByEmail": false })
        );
        assert_eq!(
            expiry_doc(
                0,
                false,
                Some(&json!({"passwordMaxAge": 61, "notifyByEmail": true}))
            ),
            json!({ "enabled": false, "passwordMaxAge": 61, "notifyByEmail": true })
        );
    }

    #[test]
    fn expiry_writes_store_dormant_values_and_keep_native_ones() {
        let off = expiry_doc(0, false, None);
        assert_eq!(
            plan_expiry(
                &off,
                0,
                br#"{"enabled":false,"passwordMaxAge":61,"notifyByEmail":false}"#
            ),
            Ok(Some(
                json!({ "passwordMaxAge": 61, "notifyByEmail": false })
            ))
        );
        assert_eq!(
            plan_expiry(&off, 0, br#"{"enabled":true}"#),
            Err(EXPIRY_FIXED.into())
        );
        let on = expiry_doc(90, false, None);
        assert_eq!(plan_expiry(&on, 90, on.to_string().as_bytes()), Ok(None));
        assert_eq!(
            plan_expiry(&on, 90, br#"{"passwordMaxAge":91}"#),
            Err(EXPIRY_FIXED.into())
        );
        for bad in [
            &b"nope"[..],
            br#"{"passwordMaxAge":0}"#,
            br#"{"enabled":"no"}"#,
        ] {
            assert_eq!(plan_expiry(&off, 0, bad), Err(BAD_BODY.into()));
        }
    }

    #[test]
    fn typed_like_checks_known_keys_only() {
        let cur = json!({ "length": 8, "flag": false, "s": "x" });
        let m = |v: Value| v.as_object().unwrap().clone();
        assert!(typed_like(
            &cur,
            &m(json!({ "length": 9, "flag": true, "s": 1, "new": "y" }))
        ));
        assert!(!typed_like(&cur, &m(json!({ "length": "x" }))));
        assert!(!typed_like(&cur, &m(json!({ "length": 1.5 }))));
        assert!(!typed_like(&cur, &m(json!({ "flag": 0 }))));
    }

    #[tokio::test]
    async fn access_password_policy_patch_merges_and_refuses_bad_json() {
        let d = doc();
        let (sub, desired) = desired_with(&d, "/security/password_policy", br#"{"digit":0}"#)
            .ok()
            .unwrap();
        assert_eq!(sub, d["security"]["password_policy"]);
        assert!(plan_change(&d, &desired).is_ok());
        let (_, desired) = desired_with(&d, "/security/password_policy", br#"{"digit":1}"#)
            .ok()
            .unwrap();
        assert!(plan_change(&d, &desired).is_err());
        for bad in [&br#"{"length":"x"}"#[..], b"not json", b"[1]"] {
            let r = desired_with(&d, "/security/password_policy", bad)
                .err()
                .unwrap();
            let (s, b) = body_of(r).await;
            assert_eq!(s, StatusCode::BAD_REQUEST);
            assert_eq!(
                b,
                r#"{"errors":[{"code":"BAD_REQUEST","message":"Error occurred when parsing the json input"}]}"#
            );
        }
    }

    #[test]
    fn access_lock_policy_put_of_the_read_is_a_no_op() {
        let d = doc();
        let lock = d["security"]["user_lock_policy"].clone();
        for k in [
            "attempts",
            "secondsToUnlock",
            "passwordExpiryDays",
            "adminPasswordExpirable",
            "maxLoginDelayMillis",
            "baseLoginDelayMillis",
            "maxLoginDelayIncorrectAttempts",
            "clientLoginSuspensionEnabled",
        ] {
            assert!(lock.get(k).is_some(), "{k}");
        }
        let (sub, desired) = desired_with(
            &d,
            "/security/user_lock_policy",
            lock.to_string().as_bytes(),
        )
        .ok()
        .unwrap();
        assert_eq!(sub, lock);
        assert!(plan_change(&d, &desired).is_ok());
        let (_, desired) = desired_with(&d, "/security/user_lock_policy", br#"{"attempts":3}"#)
            .ok()
            .unwrap();
        assert!(plan_change(&d, &desired).is_err());
    }

    #[tokio::test]
    async fn text_answers_are_plain() {
        let (s, b) = body_of(text_ok(LOCK_UPDATED)).await;
        assert_eq!((s, b.as_str()), (StatusCode::OK, LOCK_UPDATED));
        let (s, b) = body_of(af_bad(LOCK_FIXED.into())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(b.contains("ACCOUNT_LOCKOUT_THRESHOLD"));
    }

    #[test]
    fn routes_build_without_conflicts() {
        let _ = routes();
    }
}
