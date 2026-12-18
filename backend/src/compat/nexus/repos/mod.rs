//! `/service/rest/v1/repositories...` (nexus-repos, N2): Nexus repository
//! documents over the fork's native repositories.

use axum::{
    routing::{get, post},
    Router,
};

use crate::api::SharedState;

pub mod actions;
pub mod blobstores;
pub mod browse;
pub mod cleanup;
pub mod cleanup_run;
pub mod cleanup_select;
pub mod evaluation;
pub mod formats;
pub mod groups;
pub mod handlers;
pub mod model;
pub mod native_sync;
pub mod routing;
pub mod store;
pub mod validate;

pub const REPOSITORIES: &str = "/service/rest/v1/repositories";
pub const REPOSITORY_SETTINGS: &str = "/service/rest/v1/repositorySettings";

/// Every repository route, relative to the server root.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .merge(blobstores::routes())
        .merge(cleanup::routes())
        .merge(cleanup_run::routes())
        .merge(evaluation::routes())
        .merge(routing::routes())
        .route(REPOSITORIES, get(handlers::list))
        .route(REPOSITORY_SETTINGS, get(handlers::settings))
        .route(
            &format!("{REPOSITORIES}/{{name}}"),
            get(handlers::get_summary).delete(handlers::delete),
        )
        .route(
            &format!("{REPOSITORIES}/{{name}}/invalidate-cache"),
            post(actions::invalidate_cache),
        )
        .route(
            &format!("{REPOSITORIES}/{{name}}/rebuild-index"),
            post(actions::rebuild_index),
        )
        .route(
            &format!("{REPOSITORIES}/{{name}}/browse"),
            get(browse::list).delete(browse::delete),
        )
        .route(
            &format!("{REPOSITORIES}/{{name}}/health-check"),
            post(actions::health_check_enable).delete(actions::health_check_disable),
        )
        .route(
            &format!("{REPOSITORIES}/{{format}}/{{type}}"),
            post(handlers::create),
        )
        .route(
            &format!("{REPOSITORIES}/{{format}}/{{type}}/{{name}}"),
            get(handlers::get_config).put(handlers::update),
        )
}
