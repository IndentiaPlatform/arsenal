//! Plan task 8.2 (REQ-PLATFORM-004, 005; REQ-FEDERATION-018, 019): the
//! OneModel service.
//!
//! - `GET /onemodel/api/v1/system/ping`: text `OK`;
//!   `.../system/{liveness,readiness}`: `{code:"OK"}`. Anonymous or Bearer;
//!   Basic and API keys answer `401 AUTHENTICATION_REQUIRED` ([`NoBasic`]).
//! - `POST /onemodel/api/v1/graphql`: a hand-written GraphQL responder over a
//!   static schema (`schema.rs`), Bearer only.
//! - `GET /onemodel/api/v1/supergraph/schema`: the schema as SDL, Bearer only.
//!
//! The three probes are on the anonymous table (`../anonymous.rs`); nothing
//! here writes or reads the database.

use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::Value;

use crate::api::SharedState;
use crate::compat::access::system::{liveness, readiness};

use super::auth::{BearerOnly, NoBasic};

pub mod exec;
pub mod parse;
pub mod schema;

const BASE: &str = "/onemodel/api/v1";

/// The routes of the OneModel service.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{BASE}/system/ping"), get(ping))
        .route(&format!("{BASE}/system/liveness"), get(live))
        .route(&format!("{BASE}/system/readiness"), get(ready))
        // `POST graphql` is `compat::graphql`'s (tools wave, REQ-INTEGRATIONS
        // 022..032); it hands `grid` queries to [`exec::execute`].
        .route(&format!("{BASE}/supergraph/schema"), get(supergraph))
}

pub(crate) async fn live(_: NoBasic) -> Json<Value> {
    liveness().await
}

pub(crate) async fn ready(_: NoBasic, state: State<SharedState>) -> Response {
    readiness(state).await
}

pub(crate) fn text(body: impl Into<String>) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body.into(),
    )
        .into_response()
}

pub(crate) async fn ping(_: NoBasic) -> Response {
    text("OK")
}

async fn supergraph(_: BearerOnly) -> Response {
    text(schema::sdl())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use axum::http::Method;

    #[test]
    fn only_the_probes_are_anonymous() {
        use super::super::anonymous::may_reach;
        for p in ["ping", "liveness", "readiness"] {
            let path = format!("/onemodel/api/v1/system/{p}");
            assert!(may_reach(&Method::GET, &path), "{path}");
            assert!(!may_reach(&Method::POST, &path), "{path}");
        }
        assert!(!may_reach(&Method::POST, "/onemodel/api/v1/graphql"));
        assert!(!may_reach(
            &Method::GET,
            "/onemodel/api/v1/supergraph/schema"
        ));
    }
}
