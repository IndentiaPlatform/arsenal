//! JFrog Workers compatibility (wave `rest`, area `workers`): the event
//! catalogue, the Access events route and, behind a switch that is off by
//! default, the worker service itself.

pub mod access_events;
pub mod events;
pub mod service;
pub mod skills_evidence;

use axum::Router;

use crate::api::SharedState;

/// Routes behind the compat auth layer.
pub fn routes(state: &SharedState) -> Router<SharedState> {
    service::schedule::start(state);
    Router::new()
        .merge(events::routes())
        .merge(access_events::routes())
        .merge(skills_evidence::routes())
}

/// Routes outside the compat auth layer: the worker service and the
/// runtime worker-events route (both authenticate themselves).
pub fn edge_routes() -> Router<SharedState> {
    service::edge_routes()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::test_state;

    #[tokio::test]
    async fn workers_router_builds() {
        let _ = routes(&test_state());
    }
}
