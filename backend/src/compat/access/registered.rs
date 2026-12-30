//! Access write routes that are registered for their methods (REQ-ACCESS-090,
//! plan task 3.7) but whose behaviour belongs to a later task or was never
//! compatibility spec. `OPTIONS` answers `200` + `Allow` (task 0.6);
//! an admin call answers `501` naming the route, a non-admin one `401/403`.
//!
//! Owners: the realm routes go with SSO (Phase 5), the `jfrog_client_login`
//! routes with the Access service routes (Phase 7); the bulk permission
//! delete and the `projects/enable` switches have no observed semantics yet.
//! (The stage rename moved to `stages.rs`, task 3.8.)

use axum::{
    http::{StatusCode, Uri},
    routing::{delete, post, put, MethodRouter},
    Router,
};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;

/// `(path, methods)` of every registered-only route.
pub const REGISTERED: &[(&str, &[&str])] = &[
    (
        "/access/api/v2/authentication/jfrog_client_login/request",
        &["POST"],
    ),
    (
        "/access/api/v2/authentication/jfrog_client_login/response",
        &["POST"],
    ),
    (
        "/access/api/v2/authentication/realms/{realm}",
        &["PUT", "DELETE"],
    ),
    (
        "/access/api/v2/groups/realms/{realm}/update/{name}",
        &["PUT"],
    ),
    (
        "/access/api/v2/users/realms/{realm}/update/{name}",
        &["PUT"],
    ),
    (
        "/access/api/v2/projects/enable/clientShareWithAllEnabled",
        &["PUT", "DELETE"],
    ),
    (
        "/access/api/v2/projects/enable/entities/{entity}",
        &["POST", "DELETE"],
    ),
];

/// The `501` answer of a registered-only route (also used for
/// `DELETE /access/api/v2/permissions` in the permissions router).
pub async fn not_implemented(CompatAdmin(_): CompatAdmin, uri: Uri) -> AccessError {
    AccessError::new(
        StatusCode::NOT_IMPLEMENTED,
        format!("Not implemented: {}", uri.path()),
    )
}

fn method_router(methods: &[&str]) -> MethodRouter<SharedState> {
    methods.iter().fold(MethodRouter::new(), |r, m| match *m {
        "POST" => r.merge(post(not_implemented)),
        "PUT" => r.merge(put(not_implemented)),
        "DELETE" => r.merge(delete(not_implemented)),
        other => panic!("unsupported method {other}"),
    })
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    REGISTERED.iter().fold(Router::new(), |r, (path, methods)| {
        r.route(path, method_router(methods))
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_route_has_a_known_method() {
        for (path, methods) in REGISTERED {
            assert!(path.starts_with("/access/api/v2/"), "{path}");
            assert!(!methods.is_empty(), "{path}");
            let _ = method_router(methods);
        }
    }

    #[test]
    fn router_builds_without_overlap() {
        let _ = routes();
    }
}
