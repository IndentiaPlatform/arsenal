//! `/artifactory/ui/*` routes of the tools wave: the live logs of the system
//! log viewer ([`system_logs`], REQ-INTEGRATIONS-020).
//!
//! The rest of the Artifactory UI API (system log files, repository layouts,
//! Sumo Logic) is `compat::platform::ui` (access wave, REQ-ACCESS-108); the
//! tools wave's ports of those pages were dropped at the integration merge
//! (2026-12-07), together with its `/artifactory/ui/*rest` placeholder.

pub mod system_logs;

use axum::Router;

use crate::api::SharedState;

/// The live-log routes, mounted by [`super::router`] behind the compat auth.
pub fn routes() -> Router<SharedState> {
    system_logs::routes()
}
