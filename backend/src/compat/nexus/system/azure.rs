//! `POST /v1/azureblobstore/test-connection` (REQ-NEXUS-SYSTEM-033).
//!
//! Nexus answers 204 when the account, key and container work and the
//! generic Siesta 400 otherwise (also for an empty object). The fork has
//! no Azure blob store backend that Nexus blob stores could be created on,
//! so no settings can pass the test: every call, whatever its body, is the
//! generic 400 (after authentication).

use axum::{http::StatusCode, response::Response, routing::post, Router};

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::error::{NexusError, NexusResult};

pub const AZURE_TEST_CONNECTION: &str = "/service/rest/v1/azureblobstore/test-connection";

pub fn routes() -> Router<SharedState> {
    Router::new().route(AZURE_TEST_CONNECTION, post(test_connection))
}

/// The outcome of a connection test: always the failure.
fn outcome() -> NexusResult<Response> {
    Err(NexusError::siesta(StatusCode::BAD_REQUEST))
}

async fn test_connection(_user: NexusUser) -> NexusResult<Response> {
    outcome()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_fails_the_test() {
        let e = outcome().unwrap_err();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
    }
}
