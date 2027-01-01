//! v2 authentication and external-status helpers (plan task 5.5,
//! REQ-ACCESS-067):
//!
//! - `GET /access/api/v2/authentication/login` and `.../reauthenticate`:
//!   web-UI session flows the fork does not run on the compat prefixes; a
//!   caller with an API credential gets `401` "HTTP 401 Unauthorized" (as on
//!   the original for a bearer caller), an anonymous one the compat
//!   layer's `401` challenge.
//! - `GET /access/api/v2/authentication/jfrog_client_login/token/<id>`: the
//!   fork never issues a client-login request (`registered.rs` answers its
//!   `request` route `501`), so polling any id is `400` "Failed to generate
//!   token".
//! - `GET /access/api/v2/users/<u>/external_status` (admin):
//!   `{"external_status": ...}`: `internal` for a local user, else the
//!   user's native active flag as `active`/`inactive`; an unknown user is
//!   `404` "User not found: <u>".

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::AccessError;

pub const LOGIN_PATH: &str = "/access/api/v2/authentication/login";
pub const REAUTH_PATH: &str = "/access/api/v2/authentication/reauthenticate";
pub const CLIENT_TOKEN_PATH: &str = "/access/api/v2/authentication/jfrog_client_login/token/{id}";
pub const EXTERNAL_STATUS_PATH: &str = "/access/api/v2/users/{name}/external_status";

/// The external status of a user from its native provider and active flag.
pub fn external_status(auth_provider: &str, is_active: bool) -> &'static str {
    match (auth_provider, is_active) {
        ("local", _) => "internal",
        (_, true) => "active",
        (_, false) => "inactive",
    }
}

async fn session_flow(CompatUser(_): CompatUser) -> AccessError {
    AccessError::new(StatusCode::UNAUTHORIZED, "HTTP 401 Unauthorized")
}

async fn client_token(CompatUser(_): CompatUser, Path(_id): Path<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, "Failed to generate token")
}

async fn status_of(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> Result<Json<Value>, AccessError> {
    let row: Option<(String, bool)> = arsenal_store::query_as(
        "SELECT auth_provider::text, is_active FROM users WHERE username = $1",
    )
    .bind(&name)
    .fetch_optional(&state.db)
    .await
    .map_err(AccessError::internal)?;
    let (provider, active) = row.ok_or_else(|| {
        AccessError::new(StatusCode::NOT_FOUND, format!("User not found: {name}"))
    })?;
    Ok(Json(
        json!({ "external_status": external_status(&provider, active) }),
    ))
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(LOGIN_PATH, get(session_flow))
        .route(REAUTH_PATH, get(session_flow))
        .route(CLIENT_TOKEN_PATH, get(client_token))
        .route(EXTERNAL_STATUS_PATH, get(status_of))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_status_follows_provider_and_flag() {
        assert_eq!(external_status("local", false), "internal");
        assert_eq!(external_status("ldap", true), "active");
        assert_eq!(external_status("saml", false), "inactive");
    }

    #[test]
    fn router_builds_without_overlap() {
        let _ = routes();
    }
}
