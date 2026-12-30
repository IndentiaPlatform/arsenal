//! Instance-wide admin and legacy user actions of the classic security API
//! (REQ-LATER-MISC-009..014, 035).
//!
//! Every route here is admin-only: an authenticated non-admin gets `403`
//! "Forbidden" (the original's text, not the compat layer's generic admin
//! message), anonymous the compat layer's `401` "Authentication is required".
//! The exception is the legacy `changePassword`, which a user may also call
//! for their own account.
//!
//! - locked users map onto the native lockout columns (migration 073):
//!   `GET /api/security/lockedUsers` lists `locked_until > now()`,
//!   `POST /api/security/unlockUsers` / `unlockAllUsers` reset them;
//! - the password expiry actions answer `400` "Password expiration is not
//!   enforced, please enable it first" while the `password.expiry.enabled`
//!   switch is off (the trial's default); when on they set or clear the
//!   native `must_change_password`;
//! - `changePassword` verifies the old password and goes through the native
//!   password change (policy, history, audit, credential invalidation);
//! - the replication block, signed-URL key, metadata reindex and trash
//!   property jobs are accepted no-ops with a text confirmation;
//! - `GET|PUT /api/config/storage/checksumReplication` is a stored JSON
//!   object (`204` while never written);
//! - `GET /api/keystore` (and `/ui/keystore`) reports no instance keystore;
//! - `GET /api/gpg/key/public` answers `404`: the fork has no platform GPG
//!   signing key (repository key pairs live elsewhere).

use axum::body::Bytes;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::settings;
use crate::api::handlers::users as native;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::{is_unscoped_admin, CompatUser};
use crate::compat::error::{error_for_path, ArtifactoryError};
use crate::services::auth_service::AuthService;

/// The original's refusal text for a non-admin.
pub const FORBIDDEN: &str = "Forbidden";
/// Password expiry actions while the policy is off.
pub const EXPIRY_OFF: &str = "Password expiration is not enforced, please enable it first";
/// `unlockUsers` / `unlockAllUsers` confirmation.
pub const UNLOCKED: &str = "Specified users were successfully unlocked";
/// `changePassword` confirmation.
pub const PASSWORD_CHANGED: &str = "Password has been successfully changed";
/// `GET /api/gpg/key/public` without a platform key.
pub const NO_GPG_KEY: &str = "No public gpg file exists in Artifactory";
/// Settings key of the checksum-replication storage setting.
pub const CHECKSUM_REPLICATION: &str = "storage.checksum_replication";

/// An instance-wide admin; a non-admin (or a repository-restricted admin
/// token) gets `403` "Forbidden", anonymous `401`.
pub struct Admin(pub AuthExtension);

impl<S: Send + Sync> FromRequestParts<S> for Admin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let CompatUser(ext) = CompatUser::from_request_parts(parts, state).await?;
        if is_unscoped_admin(&ext) {
            Ok(Self(ext))
        } else {
            Err(error_for_path(
                parts.uri.path(),
                StatusCode::FORBIDDEN,
                FORBIDDEN,
            ))
        }
    }
}

/// A `200 text/plain` confirmation.
pub fn text(message: &str) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain")],
        message.to_string(),
    )
        .into_response()
}

fn internal(context: &str, e: impl std::fmt::Display) -> Response {
    tracing::error!("compat later admin: {context}: {e}");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
        .into_response()
}

/// A JSON array of user names (`unlockUsers`, `expirePassword`).
pub fn parse_names(body: &[u8]) -> Result<Vec<String>, ArtifactoryError> {
    let names: Vec<String> = serde_json::from_slice(body).map_err(|_| {
        ArtifactoryError::bad_request("Request body must be a JSON array of user names")
    })?;
    Ok(names
        .into_iter()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect())
}

// ------------------------------------------------------------ lockout ----

async fn locked_users(State(state): State<SharedState>, _: Admin) -> Response {
    let rows: Result<Vec<String>, _> = arsenal_store::query_scalar(
        "SELECT username FROM users WHERE locked_until IS NOT NULL AND locked_until > now() \
         ORDER BY username",
    )
    .fetch_all(&state.db)
    .await;
    match rows {
        Ok(names) => Json(names).into_response(),
        Err(e) => internal("locked users", e),
    }
}

/// Reset the native lockout of `names` (`None` = every user).
async fn unlock(state: &SharedState, names: Option<&[String]>) -> Response {
    let done = match names {
        Some(names) => {
            arsenal_store::query(
                "UPDATE users SET failed_login_attempts = 0, locked_until = NULL, \
                 last_failed_login_at = NULL WHERE username = ANY($1)",
            )
            .bind(names)
            .execute(&state.db)
            .await
        }
        None => {
            arsenal_store::query(
                "UPDATE users SET failed_login_attempts = 0, locked_until = NULL, \
                 last_failed_login_at = NULL \
                 WHERE failed_login_attempts <> 0 OR locked_until IS NOT NULL",
            )
            .execute(&state.db)
            .await
        }
    };
    match done {
        Ok(_) => text(UNLOCKED),
        Err(e) => internal("unlock users", e),
    }
}

async fn unlock_users(State(state): State<SharedState>, _: Admin, body: Bytes) -> Response {
    match parse_names(&body) {
        Ok(names) => unlock(&state, Some(&names)).await,
        Err(e) => e.into_response(),
    }
}

async fn unlock_all_users(State(state): State<SharedState>, _: Admin) -> Response {
    unlock(&state, None).await
}

// ----------------------------------------------------- password expiry ----

/// `400` JSON refusal while password expiry is off.
pub fn expiry_off() -> Response {
    ArtifactoryError::bad_request(EXPIRY_OFF).into_response()
}

/// Set `must_change_password` for `names` (`None` = every local user).
async fn set_expired(state: &SharedState, names: Option<&[String]>, expired: bool) -> Response {
    if !settings::password_expiry_enabled(&state.db).await {
        return expiry_off();
    }
    let done = match names {
        Some(names) => {
            arsenal_store::query(
                "UPDATE users SET must_change_password = $1, updated_at = now() \
                 WHERE password_hash IS NOT NULL AND username = ANY($2)",
            )
            .bind(expired)
            .bind(names)
            .execute(&state.db)
            .await
        }
        None => {
            arsenal_store::query(
                "UPDATE users SET must_change_password = $1, updated_at = now() \
                 WHERE password_hash IS NOT NULL",
            )
            .bind(expired)
            .execute(&state.db)
            .await
        }
    };
    match done {
        Ok(_) if expired => text("Successfully expired password"),
        Ok(_) => text("Successfully unexpired password"),
        Err(e) => internal("password expiry", e),
    }
}

async fn expire_password_of(
    State(state): State<SharedState>,
    _: Admin,
    Path(user): Path<String>,
) -> Response {
    set_expired(&state, Some(&[user]), true).await
}

async fn unexpire_password_of(
    State(state): State<SharedState>,
    _: Admin,
    Path(user): Path<String>,
) -> Response {
    set_expired(&state, Some(&[user]), false).await
}

async fn expire_passwords(State(state): State<SharedState>, _: Admin, body: Bytes) -> Response {
    if !settings::password_expiry_enabled(&state.db).await {
        return expiry_off();
    }
    match parse_names(&body) {
        Ok(names) => set_expired(&state, Some(&names), true).await,
        Err(e) => e.into_response(),
    }
}

async fn expire_all_passwords(State(state): State<SharedState>, _: Admin) -> Response {
    set_expired(&state, None, true).await
}

// ----------------------------------------------------- change password ----

/// Body of the legacy `changePassword`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePassword {
    #[serde(default)]
    pub user_name: String,
    #[serde(default)]
    pub old_password: String,
    #[serde(default)]
    pub new_password1: String,
    #[serde(default)]
    pub new_password2: String,
}

/// The request's own rules, before any lookup.
pub fn validate_change(req: &ChangePassword) -> Result<(), &'static str> {
    if req.user_name.trim().is_empty() {
        return Err("User name is required");
    }
    if req.old_password.is_empty() {
        return Err("Old password is required");
    }
    if req.new_password1.is_empty() {
        return Err("New password is required");
    }
    if req.new_password1 != req.new_password2 {
        return Err("New passwords do not match");
    }
    Ok(())
}

/// Whether `caller` may change `user`'s password: admins any, users their own.
pub fn may_change(caller: &AuthExtension, user: &str) -> bool {
    is_unscoped_admin(caller) || caller.username == user
}

async fn change_password(
    State(state): State<SharedState>,
    CompatUser(caller): CompatUser,
    body: Bytes,
) -> Response {
    let req: ChangePassword = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => return ArtifactoryError::bad_request("Invalid request body").into_response(),
    };
    if let Err(msg) = validate_change(&req) {
        return ArtifactoryError::bad_request(msg).into_response();
    }
    let user = req.user_name.trim();
    if !may_change(&caller, user) {
        return ArtifactoryError::forbidden(FORBIDDEN).into_response();
    }
    let row: Option<(uuid::Uuid, Option<String>)> =
        match arsenal_store::query_as("SELECT id, password_hash FROM users WHERE username = $1")
            .bind(user)
            .fetch_optional(&state.db)
            .await
        {
            Ok(r) => r,
            Err(e) => return internal("change password lookup", e),
        };
    let Some((id, hash)) = row else {
        return ArtifactoryError::not_found(format!("User '{user}' does not exist"))
            .into_response();
    };
    let Some(hash) = hash else {
        return ArtifactoryError::bad_request("Cannot change password for SSO users")
            .into_response();
    };
    match AuthService::verify_password(&req.old_password, &hash).await {
        Ok(true) => {}
        Ok(false) => {
            return ArtifactoryError::bad_request("Old password is incorrect").into_response()
        }
        Err(e) => return ArtifactoryError::from(e).into_response(),
    }
    let change = native::ChangePasswordRequest {
        current_password: Some(req.old_password),
        new_password: req.new_password1,
    };
    match native::change_password_inner(&state, &caller, id, change).await {
        Ok(()) => text(PASSWORD_CHANGED),
        Err(e) => ArtifactoryError::from(e).into_response(),
    }
}

// ---------------------------------------------------- no-op admin jobs ----

/// The confirmation of an accepted no-op admin action, by route.
pub fn noop_message(action: &str) -> &'static str {
    match action {
        "replications/block" => "Replications were successfully blocked",
        "replications/unblock" => "Replications were successfully unblocked",
        "signed/url/key" => "Signed URL key was successfully refreshed",
        "metadata_server/reindex" => "Metadata server reindex was triggered",
        _ => "Delete directory trash property job was started",
    }
}

fn noop(action: &'static str) -> impl Fn(Admin) -> std::future::Ready<Response> + Clone {
    move |_| std::future::ready(text(noop_message(action)))
}

// ------------------------------------------------ storage and keystore ----

async fn get_checksum_replication(State(state): State<SharedState>, _: Admin) -> Response {
    match settings::get(&state.db, CHECKSUM_REPLICATION).await {
        Ok(Some(v)) if v.is_object() => Json(v).into_response(),
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => internal("checksum replication read", e),
    }
}

async fn put_checksum_replication(
    State(state): State<SharedState>,
    _: Admin,
    body: Bytes,
) -> Response {
    let value: Value = match serde_json::from_slice(&body) {
        Ok(v @ Value::Object(_)) => v,
        _ => {
            return ArtifactoryError::bad_request("Request body must be a JSON object")
                .into_response()
        }
    };
    match settings::set(&state.db, CHECKSUM_REPLICATION, &value).await {
        Ok(()) => Json(value).into_response(),
        Err(e) => internal("checksum replication write", e),
    }
}

/// The keystore state: the fork keeps no instance-wide keystore.
pub fn keystore_body() -> Value {
    json!({ "keyStoreExist": false, "keyStorePairNames": [] })
}

async fn keystore(_: Admin) -> Response {
    Json(keystore_body()).into_response()
}

async fn gpg_public_key() -> Response {
    ArtifactoryError::not_found(NO_GPG_KEY).into_response()
}

/// Routes behind the compat auth layer, merged by [`super::routes`].
pub fn routes() -> Router<SharedState> {
    const SEC: &str = "/artifactory/api/security";
    const AUTHZ: &str = "/artifactory/api/security/users/authorization";
    Router::new()
        .route(&format!("{SEC}/lockedUsers"), get(locked_users))
        .route(&format!("{SEC}/unlockUsers"), post(unlock_users))
        .route(&format!("{SEC}/unlockAllUsers"), post(unlock_all_users))
        .route(
            &format!("{AUTHZ}/expirePassword/{{user}}"),
            post(expire_password_of),
        )
        .route(
            &format!("{AUTHZ}/unexpirePassword/{{user}}"),
            post(unexpire_password_of),
        )
        .route(&format!("{AUTHZ}/expirePassword"), post(expire_passwords))
        .route(
            &format!("{AUTHZ}/expirePasswordForAllUsers"),
            post(expire_all_passwords),
        )
        .route(&format!("{AUTHZ}/changePassword"), post(change_password))
        .route(
            "/artifactory/api/system/replications/block",
            post(noop("replications/block")),
        )
        .route(
            "/artifactory/api/system/replications/unblock",
            post(noop("replications/unblock")),
        )
        .route(
            "/artifactory/api/signed/url/key",
            post(noop("signed/url/key")),
        )
        .route(
            "/artifactory/api/metadata_server/reindex",
            post(noop("metadata_server/reindex")),
        )
        .route(
            "/artifactory/api/deleteDirectoryTrashProperty/start",
            post(noop("deleteDirectoryTrashProperty/start")),
        )
        .route(
            "/artifactory/api/config/storage/checksumReplication",
            get(get_checksum_replication).put(put_checksum_replication),
        )
        .route("/artifactory/api/keystore", get(keystore))
        // The UI read answers the same (moved here from the access wave's
        // canned table, R.1: its admin refusal text differs).
        .route("/artifactory/ui/keystore", get(keystore))
        .route("/artifactory/api/gpg/key/public", get(gpg_public_key))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::auth::CompatPrincipal;
    use crate::compat::later::edge::tests::parts;
    use crate::compat::tests::test_state;
    use crate::models::access_scope::AccessScope;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    fn user(name: &str, is_admin: bool) -> AuthExtension {
        AuthExtension {
            username: name.into(),
            is_admin,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        }
    }

    async fn call(
        principal: CompatPrincipal,
        method: Method,
        path: &str,
        body: &str,
    ) -> (StatusCode, Option<String>, Value) {
        let app: Router = routes().with_state(test_state());
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::from(body.to_string()))
            .unwrap();
        req.extensions_mut().insert(principal);
        let resp = app.oneshot(req).await.unwrap();
        let (status, ct, text) = parts(resp).await;
        let json = serde_json::from_str(&text).unwrap_or(Value::Null);
        (status, ct, json)
    }

    const ADMIN_ONLY: [(&str, &str); 11] = [
        ("POST", "/artifactory/api/security/unlockAllUsers"),
        ("POST", "/artifactory/api/security/unlockUsers"),
        ("GET", "/artifactory/api/security/lockedUsers"),
        ("POST", "/artifactory/api/system/replications/block"),
        ("POST", "/artifactory/api/system/replications/unblock"),
        ("POST", "/artifactory/api/signed/url/key"),
        ("POST", "/artifactory/api/metadata_server/reindex"),
        (
            "POST",
            "/artifactory/api/security/users/authorization/expirePasswordForAllUsers",
        ),
        (
            "POST",
            "/artifactory/api/deleteDirectoryTrashProperty/start",
        ),
        ("PUT", "/artifactory/api/config/storage/checksumReplication"),
        ("GET", "/artifactory/api/keystore"),
    ];

    #[tokio::test]
    async fn non_admins_get_403_forbidden() {
        for (m, p) in ADMIN_ONLY {
            let method = Method::from_bytes(m.as_bytes()).unwrap();
            let (status, _, body) =
                call(CompatPrincipal::User(user("bob", false)), method, p, "{}").await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{m} {p}");
            assert_eq!(body["errors"][0]["message"], FORBIDDEN, "{m} {p}");
        }
    }

    #[tokio::test]
    async fn anonymous_gets_401_on_the_keystore() {
        for p in ["/artifactory/api/keystore"] {
            let (status, _, body) = call(CompatPrincipal::Anonymous, Method::GET, p, "").await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{p}");
            assert_eq!(body["errors"][0]["message"], "Authentication is required");
        }
    }

    #[tokio::test]
    async fn admin_reads_the_keystore_and_runs_noop_jobs() {
        let admin = || CompatPrincipal::User(user("admin", true));
        for p in ["/artifactory/api/keystore"] {
            let (status, _, body) = call(admin(), Method::GET, p, "").await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body, keystore_body());
        }
        let (status, ct, _) = call(
            admin(),
            Method::POST,
            "/artifactory/api/system/replications/block",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(ct.unwrap().starts_with("text/plain"));
    }

    #[tokio::test]
    async fn gpg_public_key_is_absent() {
        let (status, _, body) = call(
            CompatPrincipal::User(user("admin", true)),
            Method::GET,
            "/artifactory/api/gpg/key/public",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["errors"][0]["message"], NO_GPG_KEY);
    }

    #[tokio::test]
    async fn change_password_refuses_bad_bodies_before_any_lookup() {
        let p = "/artifactory/api/security/users/authorization/changePassword";
        let me = || CompatPrincipal::User(user("bob", false));
        let (status, _, _) = call(me(), Method::POST, p, "nope").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let body = r#"{"userName":"bob","oldPassword":"a","newPassword1":"b","newPassword2":"c"}"#;
        let (status, _, json) = call(me(), Method::POST, p, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["errors"][0]["message"], "New passwords do not match");
        let other = r#"{"userName":"eve","oldPassword":"a","newPassword1":"b","newPassword2":"b"}"#;
        let (status, _, json) = call(me(), Method::POST, p, other).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json["errors"][0]["message"], FORBIDDEN);
    }

    #[test]
    fn names_parse_from_a_json_array() {
        assert_eq!(
            parse_names(br#"["a", " b ", ""]"#).unwrap(),
            vec!["a".to_string(), "b".to_string()]
        );
        assert!(parse_names(b"{}").is_err());
        assert!(parse_names(b"").is_err());
    }

    #[test]
    fn change_rules() {
        let req = |u: &str, o: &str, n1: &str, n2: &str| ChangePassword {
            user_name: u.into(),
            old_password: o.into(),
            new_password1: n1.into(),
            new_password2: n2.into(),
        };
        assert!(validate_change(&req("u", "o", "n", "n")).is_ok());
        assert_eq!(
            validate_change(&req(" ", "o", "n", "n")),
            Err("User name is required")
        );
        assert_eq!(
            validate_change(&req("u", "", "n", "n")),
            Err("Old password is required")
        );
        assert_eq!(
            validate_change(&req("u", "o", "", "")),
            Err("New password is required")
        );
        assert_eq!(
            validate_change(&req("u", "o", "n", "m")),
            Err("New passwords do not match")
        );
        assert!(may_change(&user("admin", true), "bob"));
        assert!(may_change(&user("bob", false), "bob"));
        assert!(!may_change(&user("bob", false), "eve"));
    }

    #[test]
    fn noop_messages_are_distinct() {
        let all = [
            "replications/block",
            "replications/unblock",
            "signed/url/key",
            "metadata_server/reindex",
            "deleteDirectoryTrashProperty/start",
        ]
        .map(noop_message);
        let unique: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(unique.len(), all.len());
    }

    #[test]
    fn expiry_off_is_a_400() {
        assert_eq!(expiry_off().status(), StatusCode::BAD_REQUEST);
    }
}
