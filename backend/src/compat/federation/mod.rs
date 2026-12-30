//! Federated repositories and the federation service (`/pfed`) of the
//! Access wave (`compat/PLAN-access.md`).
//!
//! The federation service (`/pfed`), Mission Control (`/mc`) and the
//! bridge client are not deployed on a single JPD: their prefixes answer
//! the router's `404 page not found` ([`undeployed`]) instead of falling
//! through to the format routes.
//! Federated repositories themselves are [`members`]; push replications and
//! the local-to-federated conversion are [`replications`]; service-trust
//! pairing is [`trust`]; the status views are [`status`]; the
//! member-to-member and federation-internal routes are [`internal`]; queue
//! and member administration is [`admin`]. The attribute-mode operations
//! and fixed status answers of `api/federation` are [`attribute`].
//! Every federation path has exactly this one owner (review finding A3).

use axum::Router;

use crate::api::SharedState;

pub mod admin;
pub mod attribute;
pub mod internal;
pub mod members;
pub mod replications;
pub mod status;
pub mod trust;
pub mod undeployed;

/// The federation routes, merged inside the compat auth layer.
pub fn routes() -> Router<SharedState> {
    super::platform::options::with_allow(
        undeployed::authenticated_routes()
            .merge(replications::routes())
            .merge(trust::routes())
            .merge(status::routes())
            .merge(internal::routes())
            .merge(admin::routes())
            .merge(attribute::api_routes()),
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_routes_merge_without_conflicts() {
        let _ = routes();
    }
}
