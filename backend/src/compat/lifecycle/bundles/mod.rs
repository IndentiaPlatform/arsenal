//! Release bundles v2 (phase 2 of `compat/PLAN-lifecycle.md`).
//!
//! Every route is mounted twice, under `/lifecycle/api/v2/release_bundle`
//! and `/artifactory/api/v2/release_bundle` ([`PREFIXES`]), from one
//! [`bundle_routes`] per prefix.

pub mod builds;
pub mod create;
pub mod delete;
pub mod drafts;
pub mod instance;
pub mod model;
pub mod query;
pub mod read;
pub mod search;
pub mod sign;
pub mod sources;
pub mod store;
pub mod tags;
pub mod ui;

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::Uri,
    response::{IntoResponse, Response},
    routing::{any, delete, get, post},
    Json, Router,
};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;

/// The two URL prefixes of the release bundle API.
pub const PREFIXES: [&str; 2] = [
    "/lifecycle/api/v2/release_bundle",
    "/artifactory/api/v2/release_bundle",
];

/// The release bundle routes under both prefixes.
pub fn routes(state: &SharedState) -> Router<SharedState> {
    unlayered().route_layer(axum::middleware::from_fn_with_state(
        state.clone(),
        super::authz::bundle_read_gate,
    ))
}

/// The release bundle routes under both prefixes without the read gate
/// (route-overlap tests build them without a state).
pub fn unlayered() -> Router<SharedState> {
    PREFIXES
        .iter()
        .fold(Router::new(), |r, prefix| r.merge(bundle_routes(prefix)))
}

/// The release bundle routes under one prefix.
fn bundle_routes(prefix: &str) -> Router<SharedState> {
    Router::new()
        .route(
            prefix,
            post(create)
                .patch(drafts::update)
                .fallback(super::not_implemented),
        )
        .route(&format!("{prefix}/{{*rest}}"), any(drafts::rest))
        .route(
            &format!("{prefix}/internal/draft_manifest/{{name}}/{{version}}"),
            get(drafts::draft_manifest),
        )
        .route(
            &format!("{prefix}/signatures/{{name}}/{{version}}"),
            get(signature),
        )
        .route(&format!("{prefix}/records/deleted"), get(delete::deleted))
        .route(&format!("{prefix}/records/{{name}}"), get(read::list))
        .route(
            &format!("{prefix}/records/{{name}}/{{version}}"),
            get(read::details).delete(delete::delete),
        )
        .route(
            &format!("{prefix}/records/{{name}}/{{version}}/restore"),
            post(delete::restore),
        )
        .route(
            &format!("{prefix}/records/{{name}}/{{version}}/tag"),
            axum::routing::put(tags::put).delete(tags::delete),
        )
        .route(
            &format!("{prefix}/statuses/{{name}}/{{version}}"),
            get(read::status),
        )
        .route(
            &format!("{prefix}/existence/{{name}}/{{version}}"),
            get(read::existence),
        )
        .route(&format!("{prefix}/names"), get(read::names))
        .route(&format!("{prefix}/search-by-artifact"), get(search::search))
        .route(&format!("{prefix}/groups"), get(read::groups_page))
        .merge(builds::routes(prefix))
        .merge(instance_routes(prefix))
        .merge(ui::routes(prefix))
}

/// The instance-level reads under one prefix (task 2.5).
fn instance_routes(prefix: &str) -> Router<SharedState> {
    Router::new()
        .route(&format!("{prefix}/config"), get(instance::config))
        .route(
            &format!("{prefix}/environments"),
            get(instance::environments),
        )
        .route(
            &format!("{prefix}/environments/all"),
            get(instance::environments),
        )
        .route(
            &format!("{prefix}/signing_keys"),
            get(instance::signing_keys),
        )
        .route(&format!("{prefix}/internal/names"), get(read::names))
        .route(
            &format!("{prefix}/internal/system/version"),
            get(instance::system_version),
        )
        .route(&format!("{prefix}/received"), get(instance::received))
        .route(
            &format!("{prefix}/received/{{name}}"),
            get(instance::received_versions),
        )
        .route(
            &format!("{prefix}/received/{{name}}/{{version}}"),
            get(instance::received_unknown).merge(delete(instance::received_unknown)),
        )
        .route(
            &format!("{prefix}/received/{{name}}/{{version}}/status"),
            get(instance::received_unknown),
        )
        .route(
            &format!("{prefix}/received/{{name}}/{{version}}/artifacts"),
            get(instance::received_artifacts),
        )
}

/// `GET $RB/signatures/<n>/<v>[?project=]`: the version's DSSE envelope
/// (task 2.3, REQ-LIFECYCLE-015).
async fn signature(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let query = create::CreateQuery::parse(uri.query());
    let repo_key = super::repo::bundle_repo_key(query.project.as_deref());
    let version = model::decode_segment(&version);
    match store::signature(&state.db, &repo_key, &name, &version).await {
        Ok(Some(dsse)) => Json(dsse).into_response(),
        Ok(None) => ArtifactoryError::not_found(format!(
            "Release bundle {name}/{version} not found in {repo_key}"
        ))
        .into_response(),
        Err(e) => ArtifactoryError::from(e).into_response(),
    }
}

/// `POST $RB`: validate (task 2.1) and create (task 2.2). `?async=` is
/// accepted; the work always completes before the answer.
async fn create(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    uri: Uri,
    body: Bytes,
) -> Response {
    let create = match model::parse_create(&body) {
        Ok(c) => c,
        Err(e) => return e.into_response(),
    };
    let query = create::CreateQuery::parse(uri.query());
    match create::create_version(&state, &user, &create, &query).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_mount_both_prefixes() {
        // Building the router panics on overlapping routes; both prefixes
        // must coexist with the module's fallbacks.
        let _: Router<SharedState> = super::super::fallbacks().merge(unlayered());
    }
}
