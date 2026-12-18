//! The JFrog event service (`/event/api/v1`): webhook subscriptions, the
//! emitter the compat handlers call when something happens, the catalogue,
//! the subscription API and the delivery worker.

pub mod artifact;
pub mod build;
pub mod catalogue;
pub mod deliver;
pub mod docker;
pub mod emit;
pub mod property;
pub mod subscriptions;
pub mod template;

pub use emit::{emit, CompatEvent, UserContext};

/// The event service routes.
pub fn routes() -> axum::Router<crate::api::SharedState> {
    catalogue::routes().merge(subscriptions::routes())
}
