//! Access v2 user additions of the wave.
//!
//! - Plan task 1.1: the `effective_admin` field of the user document
//!   (REQ-ACCESS-001). The CRUD routes stay in the MVP module
//!   [`crate::compat::security::access_users`]; it calls [`decorate`] when it
//!   builds a document and pages its list through [`super::common::page`]
//!   (REQ-ACCESS-003).
//! - Plan task 1.2: password and lock routes (REQ-ACCESS-005, 006):
//!   - `PUT /access/api/v2/users/<u>/password` `{password}` goes through the
//!     native update path (password policy, history, token invalidation);
//!   - `POST /access/api/v2/users/<u>/password/expire` needs the expiry policy
//!     (`PASSWORD_EXPIRY_DAYS`): off → `400` "not enforced", on → the native
//!     `must_change_password` flag;
//!   - `POST /access/api/v2/users/<u>/unlock` clears the native lockout, `404`
//!     when the user is unknown or not locked; the legacy
//!     `POST /artifactory/api/security/unlockUsers/<u>` and
//!     `POST /access/api/v1/users/<u>/unlock` always answer `200`;
//!   - `GET /access/api/v1/config/security/user_lock_policy` reports the
//!     native lockout and expiry configuration (env, read-only: the fork keeps
//!     that policy in its config, not in `system_settings`).

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::{AccessError, ArtifactoryError};
use crate::compat::security::users::{apply_update, find_user, Flags};
use crate::error::AppError;
use crate::services::auth_service::AuthService;

/// The password and lock routes of plan task 1.2.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/access/api/v2/users/{name}/password", put(set_password))
        .route(
            "/access/api/v2/users/{name}/password/expire",
            post(expire_password),
        )
        .route("/access/api/v2/users/{name}/unlock", post(unlock))
        .route("/access/api/v1/users/{name}/unlock", post(unlock_legacy))
        // REQ-ACCESS-090: the original also takes the name last.
        .route("/access/api/v1/users/unlock/{name}", post(unlock_legacy))
        .route(
            "/artifactory/api/security/unlockUsers/{name}",
            post(unlock_legacy_af),
        )
        .route(
            "/access/api/v1/config/security/user_lock_policy",
            get(lock_policy),
        )
}

/// The `password` of a `PUT .../password` body; `400` when missing or empty.
pub fn password_of(body: &[u8]) -> Result<String, AccessError> {
    let parsed: Value = serde_json::from_slice(body)
        .map_err(|_| AccessError::new(StatusCode::BAD_REQUEST, "Invalid JSON body"))?;
    match parsed.get("password") {
        Some(Value::String(p)) if !p.is_empty() => Ok(p.clone()),
        _ => Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            "'password' is required",
        )),
    }
}

fn user_not_found(name: &str) -> AccessError {
    AccessError::new(StatusCode::NOT_FOUND, format!("User not found: {name}"))
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

/// `PUT /access/api/v2/users/<u>/password`.
pub async fn set_password(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> Result<StatusCode, AccessError> {
    let password = password_of(&body)?;
    let row = find_user(&state, &name)
        .await?
        .ok_or_else(|| user_not_found(&name))?;
    let mut update = Map::new();
    update.insert("password".into(), json!(password));
    apply_update(&state, &auth, &row, &update, Flags::of(&row)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The refusal of an expire request while the expiry policy is off.
pub fn expiry_refusal(expiry_days: u32) -> Option<AccessError> {
    (expiry_days == 0).then(|| {
        AccessError::new(
            StatusCode::BAD_REQUEST,
            "Password expiration policy is not enforced",
        )
    })
}

/// `POST /access/api/v2/users/<u>/password/expire`.
pub async fn expire_password(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> Result<StatusCode, AccessError> {
    if let Some(refusal) = expiry_refusal(state.config.password_expiry_days) {
        return Err(refusal);
    }
    let done =
        arsenal_store::query("UPDATE users SET must_change_password = true WHERE username = $1")
            .bind(&name)
            .execute(&state.db)
            .await
            .map_err(db_err)?;
    if done.rows_affected() == 0 {
        return Err(user_not_found(&name));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The native lockout state of `name`: `None` when the user is unknown.
async fn locked_until(
    state: &SharedState,
    name: &str,
) -> Result<Option<Option<DateTime<Utc>>>, AccessError> {
    arsenal_store::query_scalar::<_, Option<DateTime<Utc>>>(
        "SELECT locked_until FROM users WHERE username = $1",
    )
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

/// Clear the native lockout of `name` (no-op for an unknown user).
async fn clear_lock(state: &SharedState, name: &str) -> Result<(), AccessError> {
    arsenal_store::query(
        "UPDATE users SET failed_login_attempts = 0, locked_until = NULL WHERE username = $1",
    )
    .bind(name)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// `POST /access/api/v2/users/<u>/unlock`: `404` unless the user is locked.
pub async fn unlock(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> Result<StatusCode, AccessError> {
    let until = locked_until(&state, &name)
        .await?
        .ok_or_else(|| user_not_found(&name))?;
    if !AuthService::is_account_locked(until, Utc::now()) {
        return Err(AccessError::new(
            StatusCode::NOT_FOUND,
            format!("User '{name}' is not locked"),
        ));
    }
    clear_lock(&state, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /access/api/v1/users/<u>/unlock`: legacy form, always `200`.
pub async fn unlock_legacy(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> Result<StatusCode, AccessError> {
    clear_lock(&state, &name).await?;
    Ok(StatusCode::OK)
}

/// `POST /artifactory/api/security/unlockUsers/<u>`: always `200`.
pub async fn unlock_legacy_af(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> Result<Response, ArtifactoryError> {
    clear_lock(&state, &name)
        .await
        .map_err(|e| ArtifactoryError::new(e.status, "Failed to unlock user"))?;
    Ok((StatusCode::OK, format!("Completed unlocking user: {name}")).into_response())
}

/// The lock / expiry policy document of the native configuration.
pub fn lock_policy_doc(threshold: u32, duration_minutes: i64, expiry_days: u32) -> Value {
    json!({
        "enabled": threshold > 0,
        "attempts": threshold,
        "loginAttempts": threshold,
        "secondsToUnlock": duration_minutes.max(0) * 60,
        "passwordExpiryDays": expiry_days,
        // Expiry applies to every local user; the fork has no login delay.
        "adminPasswordExpirable": true,
        "maxLoginDelayMillis": 0,
        "baseLoginDelayMillis": 0,
        "maxLoginDelayIncorrectAttempts": 0,
        "clientLoginSuspensionEnabled": false,
    })
}

/// `GET /access/api/v1/config/security/user_lock_policy`.
pub async fn lock_policy(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> Json<Value> {
    let c = &state.config;
    Json(lock_policy_doc(
        c.account_lockout_threshold,
        c.account_lockout_duration_minutes,
        c.password_expiry_days,
    ))
}

/// `effective_admin`: an admin, or a member of a group with
/// `admin_privileges`.
pub fn effective_admin(is_admin: bool, via_admin_group: bool) -> bool {
    is_admin || via_admin_group
}

/// Whether `user_id` belongs to a group whose compat config grants
/// `admin_privileges` (see [`super::groups::in_admin_group`]).
pub async fn in_admin_group(state: &SharedState, user_id: Uuid) -> Result<bool, AccessError> {
    super::groups::in_admin_group(&state.db, user_id)
        .await
        .map_err(db_err)
}

/// Add `effective_admin` to an Access v2 user document.
pub async fn decorate(
    state: &SharedState,
    user_id: Uuid,
    is_admin: bool,
    doc: &mut Value,
) -> Result<(), AccessError> {
    let via_group = !is_admin && in_admin_group(state, user_id).await?;
    set_effective_admin(doc, effective_admin(is_admin, via_group));
    let active: Option<bool> =
        arsenal_store::query_scalar("SELECT is_active FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&state.db)
            .await
            .map_err(db_err)?;
    set_status(doc, active.unwrap_or(true));
    Ok(())
}

/// Write `status` from the native `is_active` flag (a SCIM or admin
/// deactivation shows as `disabled`).
pub fn set_status(doc: &mut Value, is_active: bool) {
    if let Some(map) = doc.as_object_mut() {
        let status = if is_active { "enabled" } else { "disabled" };
        map.insert("status".into(), json!(status));
    }
}

/// Write `effective_admin` into `doc` (pure half of [`decorate`]).
pub fn set_effective_admin(doc: &mut Value, value: bool) {
    if let Some(map) = doc.as_object_mut() {
        map.insert("effective_admin".into(), json!(value));
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_follows_is_active() {
        let mut d = json!({"status": "enabled"});
        set_status(&mut d, false);
        assert_eq!(d["status"], "disabled");
        set_status(&mut d, true);
        assert_eq!(d["status"], "enabled");
    }

    #[test]
    fn effective_admin_is_admin_or_admin_group() {
        assert!(!effective_admin(false, false));
        assert!(effective_admin(true, false));
        assert!(effective_admin(false, true));
        assert!(effective_admin(true, true));
    }

    #[test]
    fn set_effective_admin_adds_the_field() {
        let mut doc = json!({"username": "a", "admin": false});
        set_effective_admin(&mut doc, true);
        assert_eq!(doc["effective_admin"], true);
        assert_eq!(doc["username"], "a");
        let mut not_object = json!([]);
        set_effective_admin(&mut not_object, true);
        assert_eq!(not_object, json!([]));
    }

    #[test]
    fn password_body_needs_a_non_empty_password() {
        assert_eq!(password_of(br#"{"password":"Pw1!x"}"#).unwrap(), "Pw1!x");
        for bad in [
            &b"{}"[..],
            br#"{"password":""}"#,
            br#"{"password":1}"#,
            b"nope",
        ] {
            let err = password_of(bad).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn expire_is_refused_while_the_policy_is_off() {
        let err = expiry_refusal(0).expect("refused");
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(err.body().to_string().contains("not enforced"));
        assert!(expiry_refusal(90).is_none());
    }

    #[test]
    fn lock_policy_reports_the_native_config() {
        let doc = lock_policy_doc(5, 30, 0);
        assert_eq!(doc["enabled"], true);
        assert_eq!(doc["attempts"], 5);
        assert_eq!(doc["loginAttempts"], 5);
        assert_eq!(doc["secondsToUnlock"], 1800);
        assert_eq!(doc["passwordExpiryDays"], 0);
        let off = lock_policy_doc(0, -1, 30);
        assert_eq!(off["enabled"], false);
        assert_eq!(off["secondsToUnlock"], 0);
        assert_eq!(off["passwordExpiryDays"], 30);
    }

    #[test]
    fn routes_build_without_conflicts() {
        let _ = routes();
    }
}
