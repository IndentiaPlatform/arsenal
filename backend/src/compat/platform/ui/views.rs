//! Access web-UI views (plan task 12.2), registered through [`super::ui_route`]
//! under `/access/api/ui/...` and the gateway.
//!
//! Task 12.1 brings the first one, the signed-in user, which is what the UI
//! reads right after login.

use axum::{
    extract::State,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::security::users::{find_user, realm_of};

/// Base of the Access UI views.
pub const ACCESS_UI: &str = "/access/api/ui";

/// The Access UI view routes.
pub fn routes() -> Router<SharedState> {
    super::ui_route(
        Router::new(),
        &format!("{ACCESS_UI}/user/current"),
        get(current_user),
    )
}

/// The signed-in user's document: `{name, realm, status, admin, email}`.
/// `admin` is the effective one (an `admin_privileges` group counts, as the
/// compat auth layer already resolved it).
pub fn current_user_doc(name: &str, email: &str, realm: &str, admin: bool) -> Value {
    json!({
        "name": name,
        "email": email,
        "realm": realm,
        "status": "enabled",
        "admin": admin,
    })
}

async fn current_user(State(state): State<SharedState>, CompatUser(user): CompatUser) -> Response {
    let realm = match find_user(&state, &user.username).await {
        Ok(row) => row.map_or_else(|| realm_of(""), |r| realm_of(&r.auth_provider)),
        Err(e) => return e.into_response(),
    };
    Json(current_user_doc(
        &user.username,
        &user.email,
        &realm,
        user.is_admin,
    ))
    .into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_user_has_the_fields_the_ui_reads() {
        let doc = current_user_doc("admin", "a@x", "internal", true);
        for key in ["name", "realm", "status", "admin"] {
            assert!(doc.get(key).is_some(), "{key}");
        }
        assert_eq!(doc["admin"], true);
        assert_eq!(doc["status"], "enabled");
    }
}
