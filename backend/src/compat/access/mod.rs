//! JFrog Access compatibility (`/access/api/{v1,v2}/...`): users, groups,
//! permissions v2, roles, environments, projects, tokens and SSO
//! configuration of the Access wave (`compat/PLAN-access.md`).
//!
//! Unknown `/access/...` paths stay with the compat placeholder
//! (`/access/*rest`, `501`), so this router only carries the routes the
//! wave implements. Static routes win over that catch-all.

use axum::Router;

use crate::api::SharedState;

pub mod auth_helpers;
pub mod authconfig;
pub mod aws;
pub mod certs;
pub mod common;
pub mod config;
pub mod environments;
pub mod federation;
pub mod groups;
pub mod ldap;
pub mod member_grants;
pub mod members;
pub mod misc;
pub mod oidc;
pub mod password_settings;
pub mod permissions;
pub mod project_helpers;
pub mod project_repos;
pub mod project_scope;
pub mod projects;
pub mod reference;
pub mod refresh;
pub mod registered;
pub mod roles;
pub mod saml;
pub mod schema;
pub mod scim;
pub mod scim_groups;
pub mod scim_users;
pub mod services;
pub mod system;
pub mod token_config;
pub mod tokens_ext;
pub mod transient;
pub mod users;

/// The Access wave's routes, merged inside the compat auth layer.
pub fn routes() -> Router<SharedState> {
    super::platform::options::with_allow(
        Router::new()
            .merge(users::routes())
            .merge(groups::routes())
            .merge(permissions::routes())
            .merge(roles::routes())
            .merge(environments::routes())
            .merge(projects::routes())
            .merge(members::routes())
            .merge(project_scope::routes())
            .merge(project_repos::routes())
            .merge(project_helpers::routes())
            .merge(token_config::routes())
            .merge(authconfig::routes())
            .merge(ldap::routes())
            .merge(saml::routes())
            .merge(oidc::routes())
            .merge(password_settings::routes())
            .merge(config::routes())
            .merge(auth_helpers::routes())
            .merge(scim::routes())
            .merge(scim_users::routes())
            .merge(scim_groups::routes())
            .merge(system::routes())
            .merge(certs::routes())
            .merge(federation::routes())
            .merge(aws::routes())
            .merge(misc::routes())
            .merge(services::routes())
            .merge(registered::routes()),
    )
}
