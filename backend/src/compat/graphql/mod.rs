//! GraphQL endpoints: OneModel (`POST /onemodel/api/v1/graphql`,
//! REQ-INTEGRATIONS-022..027, 031, 032) and the deprecated metadata query
//! (`POST /metadata/api/v1/query`, REQ-INTEGRATIONS-028, [`metadata`]).
//!
//! No GraphQL crate is in the dependency tree, so a small parser
//! ([`parser`]) and executor ([`exec`]) serve the selected shapes: queries
//! with arguments, variables, fragments, `@skip`/`@include`, connections and
//! introspection. Errors are HTTP `200` with `errors[]` (`data:null` for
//! request and argument validation).
//!
//! OneModel is Bearer only: a Basic credential is refused by
//! [`super::auth::compat_auth_middleware`] before the handler (flat
//! `{"code":"Unauthorized","message":"Bearer authentication required"}`).

pub mod evidence;
pub mod exec;
pub mod metadata;
pub mod parser;
pub mod release_bundles;
pub mod schema;
pub mod stored_packages;

use axum::{
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};

use super::auth::CompatUser;
use super::bearer::BearerOnly;
use crate::api::SharedState;

/// The GraphQL routes, mounted by [`super::router`].
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/onemodel/api/v1/graphql", post(onemodel))
        .route("/metadata/api/v1/query", post(metadata_query))
}

/// Decode a GraphQL request body; a body that is not a JSON request object
/// answers `400` in the GraphQL error shape.
pub fn request_of(body: &[u8]) -> Result<exec::Request, Response> {
    serde_json::from_slice(body).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "errors": [{"message": format!("json request body could not be decoded: {e}")}],
                "data": null,
            })),
        )
            .into_response()
    })
}

async fn onemodel(
    State(state): State<SharedState>,
    _: BearerOnly,
    CompatUser(user): CompatUser,
    body: Bytes,
) -> Response {
    let req = match request_of(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let text = req.query.clone().unwrap_or_default();
    // The access wave's OneModel schema serves the federation `grid` root
    // (REQ-FEDERATION-018, 019): a query about it is answered there.
    if names_platform_schema(&text) {
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let (status, doc) = crate::compat::platform::onemodel::exec::execute(&body);
        return (status, Json(doc)).into_response();
    }
    let resolver = schema::OneModel {
        store: stored_packages::Store { state, user },
    };
    let mut out = exec::execute(&schema::ONEMODEL, &resolver, schema::Obj::Query, req).await;
    if text.contains("__schema") {
        // One schema: the root fields and types of both executors.
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let (_, platform) = crate::compat::platform::onemodel::exec::execute(&body);
        if let (Some(ours), Some(theirs)) = (
            out.pointer_mut("/data/__schema"),
            platform.pointer("/data/__schema"),
        ) {
            merge_named(ours, theirs);
        }
    }
    Json(out).into_response()
}

/// Whether `query` is about the federation `grid` root or its `Grid*` types,
/// which only `compat::platform::onemodel` knows.
pub fn names_platform_schema(query: &str) -> bool {
    query.contains("grid") || query.contains("Grid")
}

/// Merge `theirs` into `ours`: objects key by key, arrays of named entries
/// (`fields`, `types`) as a union by `name`; `ours` wins on a conflict.
pub fn merge_named(ours: &mut Value, theirs: &Value) {
    match (ours, theirs) {
        (Value::Object(o), Value::Object(t)) => {
            for (k, tv) in t {
                match o.get_mut(k) {
                    Some(ov) => merge_named(ov, tv),
                    None => {
                        o.insert(k.clone(), tv.clone());
                    }
                }
            }
        }
        (Value::Array(o), Value::Array(t)) => {
            let named = |v: &Value| v.get("name").and_then(Value::as_str).map(str::to_string);
            for tv in t {
                let Some(name) = named(tv) else { continue };
                match o
                    .iter_mut()
                    .find(|ov| named(ov).as_deref() == Some(name.as_str()))
                {
                    Some(ov) => merge_named(ov, tv),
                    None => o.push(tv.clone()),
                }
            }
        }
        _ => {}
    }
}

async fn metadata_query(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    body: Bytes,
) -> Response {
    let req = match request_of(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let resolver = metadata::Metadata {
        store: stored_packages::Store { state, user },
    };
    let out = exec::execute(&metadata::METADATA, &resolver, metadata::Obj::Query, req).await;
    (metadata::status_of(&out), Json(out)).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_queries_go_to_the_platform_schema() {
        assert!(names_platform_schema(
            "{ grid { getTopology(key:\"k\") { key } } }"
        ));
        assert!(names_platform_schema(
            "{ __type(name:\"GridMonitoringListStatus\") { kind } }"
        ));
        assert!(!names_platform_schema(
            "{ storedPackages { searchPackages { edges } } }"
        ));
        assert!(!names_platform_schema(
            "{ __schema { queryType { name } } }"
        ));
    }

    #[test]
    fn schemas_merge_by_name() {
        let mut ours = json!({"queryType": {"name": "Query", "fields": [
            {"name": "storedPackages"}, {"name": "evidence"}]}, "types": [{"name": "Query"}]});
        let theirs = json!({"queryType": {"name": "Query", "fields": [{"name": "grid"}]},
            "types": [{"name": "Query"}, {"name": "GridQueries"}]});
        merge_named(&mut ours, &theirs);
        let names = |v: &Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|f| f["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            names(&ours["queryType"]["fields"]),
            ["storedPackages", "evidence", "grid"]
        );
        assert_eq!(names(&ours["types"]), ["Query", "GridQueries"]);
    }

    #[test]
    fn request_decoding() {
        let r =
            request_of(br#"{"query":"{ a }","variables":{"x":1},"operationName":"Q"}"#).unwrap();
        assert_eq!(r.query.as_deref(), Some("{ a }"));
        assert_eq!(r.operation_name.as_deref(), Some("Q"));
        assert_eq!(
            request_of(b"not json").unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
    }
}
