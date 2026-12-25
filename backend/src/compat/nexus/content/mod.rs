//! Repository content, `/repository/<name>/<path>` (N3).
//!
//! Nothing is stored or served here directly: the dispatcher resolves the
//! repository, applies the Nexus rules the native routes do not know
//! (offline, Nexus repository-view privileges, read-only groups and proxies,
//! routing rules), rewrites the URL onto the fork's native route for the
//! format and translates the native answer into the Nexus one.

pub mod alpine_hosted;
pub mod ansible_hosted;
pub mod apt;
pub mod apt_hosted;
pub mod apt_meta;
pub mod assets;
pub mod browse_html;
pub mod cargo;
pub mod cargo_hosted;
pub mod cocoapods_proxy;
pub mod components;
pub mod composer_hosted;
pub mod conan_hosted;
pub mod conda_hosted;
pub mod dispatch;
pub mod docker;
pub mod docker_assets;
pub mod docker_v1;
pub mod docker_v2;
pub mod gitlfs_hosted;
pub mod go_hosted;
pub mod headers;
pub mod helm;
pub mod helm_hosted;
pub mod huggingface_proxy;
pub mod maven;
pub mod migration_assets;
pub mod npm;
pub mod npm_doc;
pub mod npm_hosted;
pub mod nuget;
pub mod nuget_hosted;
pub mod nuget_meta;
pub mod nuget_symbols;
pub mod p2_proxy;
pub mod policy;
pub mod proxy;
pub mod pub_hosted;
pub mod pypi;
pub mod pypi_hosted;
pub mod pypi_index;
pub mod r_hosted;
pub mod rubygems_hosted;
pub mod rubygems_meta;
pub mod search;
pub mod search_params;
pub mod selected;
pub mod swift_hosted;
pub mod terraform_hosted;
pub mod upload;
pub mod upload_native;
pub mod upload_specs;
pub mod yum_hosted;
pub mod yum_meta;

pub use dispatch::routes;

use axum::{
    body::{Body, Bytes},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Extension, Router,
};

use crate::api::SharedState;
use crate::compat::spool;

const V1: &str = "/service/rest/v1";

/// An uploaded package of at most `max` bytes, held on disk
/// ([`crate::compat::spool`]) for the handler to look inside; the refusal
/// when it cannot be.
pub(super) async fn held(body: Body, max: usize) -> Result<Bytes, Response> {
    use crate::compat::nexus::error::NexusError;
    spool::hold(body, max).await.map_err(|e| match e {
        spool::SpoolError::TooLarge | spool::SpoolError::Read => {
            NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large").into_response()
        }
        spool::SpoolError::Disk(e) => {
            tracing::error!(error = %e, "an upload could not be written to temporary storage");
            NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response()
        }
    })
}

/// `/v1/assets`, `/v1/components`, `/v1/search*` (N3.2) (the upload writes through the content
/// dispatcher, hence `native`) and the upload specs (N3.1).
pub fn api_routes(native: axum::Router) -> Router<SharedState> {
    Router::new()
        .route(&format!("{V1}/assets"), get(assets::list))
        .route(
            &format!("{V1}/assets/{{id}}"),
            get(assets::get).delete(assets::delete),
        )
        .route(
            &format!("{V1}/components"),
            get(components::list).post(upload::upload),
        )
        .route(
            &format!("{V1}/components/{{id}}"),
            get(components::get).delete(components::delete),
        )
        .route(
            &format!("{V1}/formats/upload-specs"),
            get(upload_specs::list),
        )
        .route(
            &format!("{V1}/formats/{{format}}/upload-specs"),
            get(upload_specs::get),
        )
        .route(&format!("{V1}/search"), get(search::search))
        .route(&format!("{V1}/search/assets"), get(search::search_assets))
        .route(
            &format!("{V1}/search/assets/download"),
            get(search::download).post(search::method_not_allowed),
        )
        .route(
            &format!("{V1}/search/repositories"),
            get(search::repositories),
        )
        .route(&format!("{V1}/search/versions"), get(search::versions))
        .route(&format!("{V1}/search/suggest"), get(search::suggest))
        .merge(browse_html::routes())
        .merge(migration_assets::routes())
        .layer(Extension(dispatch::NativeRouter(native)))
}
