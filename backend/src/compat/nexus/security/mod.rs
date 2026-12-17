//! `/service/rest/v1/security/...` endpoints (nexus-security).

use axum::Router;

use crate::api::SharedState;

use super::authz::NativeCatalog;

pub mod basic;
pub mod csel;
pub mod csrf;
pub mod diagnostic;
pub mod ldap;
pub mod privileges;
pub mod realm_tokens;
pub mod realms;
pub mod roles;
pub mod selectors;
pub mod session;
pub mod settings;
pub mod ssl;
pub mod truststore;
pub mod users;

/// Every security route, relative to the server root.
pub fn routes() -> Router<SharedState> {
    users::routes()
        .merge(roles::routes())
        .merge(privileges::routes())
        .merge(selectors::routes())
        .merge(settings::routes())
        .merge(realms::routes())
        .merge(ssl::routes())
        .merge(truststore::routes())
        .merge(ldap::routes())
        .merge(diagnostic::routes())
        .merge(realm_tokens::routes())
}

/// Re-project every principal's Nexus grants onto the native permission
/// rows after a role or role-membership change (N0.3), so the native API,
/// the Artifactory layer and `/v2` see it on the next request. A failure is
/// logged: the Nexus layer itself never reads the projection.
pub async fn reproject(state: &SharedState) {
    let anonymous = settings::current(&state.db).await;
    let anonymous_user = anonymous.enabled.then_some(anonymous.user_id.as_str());
    let catalog = NativeCatalog {
        db: state.db.clone(),
    };
    if let Err(e) = super::projection::sync(
        &state.db,
        &state.permission_service,
        &catalog,
        anonymous_user,
    )
    .await
    {
        tracing::warn!(error = %e, "nexus: re-projecting native grants failed");
    }
}
