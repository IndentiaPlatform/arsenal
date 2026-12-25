//! Repository configuration API of the Artifactory URL space (PLAN 1.3).
//!
//! `PUT|GET|POST|DELETE /artifactory/api/repositories/<key>`,
//! `GET /artifactory/api/repositories` and
//! `GET /artifactory/api/repositories/configurations`.
//!
//! Core fields go through the fork's own repository handlers and services
//! (create, update, delete, upstream credentials, virtual members), so every
//! native invariant (storage placement, cache invalidation, audit, async
//! delete job) applies unchanged. The Artifactory-only fields live in
//! `compat_repo_config` (see [`store`]); the JSON mapping is in [`model`].

use self::docker_routing::save as save_docker_routing;
use axum::{
    routing::{get, put},
    Router,
};

use crate::api::SharedState;

pub mod cache_policy;
pub mod config_extra;
pub mod docker_routing;
pub mod handlers;
pub mod model;
pub mod pkg_extra;
pub mod priority;
pub mod registry_policy;
pub mod store;
pub mod type_fields;
pub mod v2;

/// The repository configuration routes, mounted by [`super::router`].
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/repositories", get(handlers::list))
        .route(
            "/artifactory/api/repositories/configurations",
            get(handlers::configurations),
        )
        .route(
            "/artifactory/api/repositories/{key}",
            get(handlers::get_one)
                .put(handlers::create)
                .post(handlers::update)
                .delete(handlers::delete),
        )
        .route(
            "/artifactory/api/repositories/{key}/registry-policy",
            get(registry_policy::get).put(registry_policy::put),
        )
        .route(
            "/artifactory/api/repositories/{key}/docker-routing",
            put(save_docker_routing),
        )
        .merge(v2::routes())
}
