//! Package formats beyond maven / npm / pypi / oci (`compat/PLAN-formats.md`).
//!
//! Everything this wave adds lives here. The MVP-owned compat modules reach
//! it only through one-line hooks (H1-H17 in the plan); each hook is a no-op
//! for package types this module does not own. The fork's native format
//! handlers are reused: requests are forwarded to them through the native
//! router, never re-implemented.
//!
//! Routes registered here are **specific** paths only
//! (`/artifactory/api/go/:key/*rest`, `/artifactory/api/security/keypair`,
//! ...). The compat catch-alls (`/artifactory/*rest`,
//! `/artifactory/api/storage/*rest`) stay below them, and an identical path
//! on both sides panics at router construction.

use axum::Router;

use crate::api::SharedState;

use super::content::Native;

pub mod api;
pub mod authz;
pub mod cloud;
pub mod federated;
pub mod hooks;
pub mod index;
pub mod jvm;
pub mod keypairs;
pub mod lang;
pub mod layouts;
pub mod lifecycle;
pub mod os;
pub mod reindex;
pub mod selfupstream;
pub mod sign;
pub mod smart;
pub mod types;
pub mod urls;

/// Admin/REST endpoints (key pairs, reindex, ...). Merged inside the compat
/// auth layer (hook H2).
pub fn rest_routes() -> Router<SharedState> {
    keypairs::routes().merge(jvm::rest_routes())
}

/// Package-client APIs (`/artifactory/api/<format>/<key>/...`). Merged next
/// to the content dispatcher, outside the compat auth layer: the native
/// visibility middleware authenticates the forwarded request (hook H3).
pub fn client_routes(state: &SharedState, native: &Native) -> Router<SharedState> {
    // Index scopes a restart left dirty are rebuilt once the server runs.
    index::queue::resume(state);
    authz::install(state);
    api::routes(state, native)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::{test_native, test_state};

    #[tokio::test]
    async fn format_routes_merge_with_the_content_catch_all() {
        // Route conflicts panic at construction time.
        let state = test_state();
        let native = test_native();
        let _: Router<SharedState> = rest_routes()
            .merge(client_routes(&state, &native))
            .merge(crate::compat::content::routes(&state, native));
    }
}
