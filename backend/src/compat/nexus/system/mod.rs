//! `/service/rest/{v1,beta}/...` system endpoints (nexus-system).

use axum::Router;

use crate::api::SharedState;

pub mod access;
pub mod azure;
pub mod capabilities;
pub mod capability_effects;
pub mod data_store;
pub mod email;
pub mod eula;
pub mod http;
pub mod info;
pub mod iq;
pub mod license;
pub mod lifecycle;
pub mod malicious_risk;
pub mod metrics;
pub mod migration;
pub mod recovery;
pub mod repair;
pub mod schedule;
pub mod script;
pub mod secrets;
pub mod status;
pub mod support;
pub mod swagger;
pub mod task_catalog;
pub mod tasks;
pub mod telemetry;
pub mod usage;
pub mod webhooks;

/// Every system route, relative to the server root.
pub fn routes() -> Router<SharedState> {
    status::routes()
        .merge(status::check_routes())
        .merge(lifecycle::routes())
        .merge(tasks::routes())
        .merge(script::routes())
        .merge(email::routes())
        .merge(eula::routes())
        .merge(telemetry::routes())
        .merge(license::routes())
        .merge(support::routes())
        .merge(migration::routes())
        .merge(repair::routes())
        .merge(recovery::routes())
        .merge(data_store::routes())
        .merge(secrets::routes())
        .merge(http::routes())
        .merge(capabilities::routes())
        .merge(access::routes())
        .merge(iq::routes())
        .merge(usage::routes())
        .merge(malicious_risk::routes())
        .merge(azure::routes())
        .merge(metrics::routes())
        .merge(swagger::routes())
        .merge(info::routes())
}
