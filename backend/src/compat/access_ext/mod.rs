//! Access (`/access/api/v1`) endpoints of the tools wave that the access
//! wave (`compat::access`) does not serve: the AWS token exchange and the
//! log shipping configuration.
//!
//! The tools wave's ports of projects, environments, roles, permissions,
//! groups v2, LDAP, OIDC and the Access version were dropped at the
//! integration merge (2026-12-07): `compat::access` owns those routes.

pub mod aws;
pub mod logshipping;
pub mod yielded;

/// The Access extension routes, served through [`yielded`] (never
/// registered as routes of the compat router itself).
pub fn routes() -> axum::Router<crate::api::SharedState> {
    aws::routes().merge(logshipping::routes())
}

/// Whether `method path` is an Access exchange reachable without
/// credentials (the AWS token; the OIDC token exchange is
/// `compat::platform::anonymous`'s).
pub fn is_credentialless_endpoint(method: &axum::http::Method, path: &str) -> bool {
    aws::is_aws_token_endpoint(method, path)
}
