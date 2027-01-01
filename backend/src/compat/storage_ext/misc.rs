//! Retention (package archive) read API, `$AF/api/archive/v2` (plan 3.14,
//! REQ-AF-STORAGE-024).
//!
//! This instance has no retention policies and never archives packages, so
//! the read API answers from an empty store, shaped like the original:
//!
//! * `GET restore/packages/runs` and `GET restore/packages/runs/view`: `200`
//!   with an empty `runViews` and its `pagination`.
//! * `GET packages/policies/runs/view`: `400` naming `itemTypes` when that
//!   query parameter is missing, otherwise an empty page.
//! * `GET packages/policies/runs/<policy>/<trigger>`: `404`, no policy
//!   exists.
//!
//! All of them need an authenticated caller.

use axum::{
    extract::{Path, Query},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::HashMap;

use crate::api::SharedState;

use super::super::auth::CompatUser;
use super::super::error::ArtifactoryError;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

const BASE: &str = "/artifactory/api/archive/v2";
/// Page size when the request names none.
const DEFAULT_PAGE_SIZE: u64 = 25;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{BASE}/restore/packages/runs"), get(restore_runs))
        .route(
            &format!("{BASE}/restore/packages/runs/view"),
            get(restore_runs),
        )
        .route(
            &format!("{BASE}/packages/policies/runs/view"),
            get(policy_runs_view),
        )
        .route(
            &format!("{BASE}/packages/policies/runs/{{policy}}/{{trigger}}"),
            get(policy_run),
        )
}

type Params = Query<HashMap<String, String>>;

/// An empty page of runs, paged as the request asks (`page`, `pageSize`).
pub fn empty_page(params: &HashMap<String, String>) -> Value {
    let num = |key: &str, default: u64| {
        params
            .get(key)
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(default)
    };
    let page = num("page", 1);
    json!({
        "runViews": [],
        "pagination": {
            "pageSize": num("pageSize", DEFAULT_PAGE_SIZE),
            "currentPage": page,
            "lastPage": 1,
            "total": 0,
        }
    })
}

async fn restore_runs(CompatUser(_): CompatUser, Query(params): Params) -> Json<Value> {
    Json(empty_page(&params))
}

/// The `400` a policy-runs view without `itemTypes` gets.
pub fn check_item_types(params: &HashMap<String, String>) -> ApiResult<()> {
    match params.get("itemTypes").map(|v| v.trim()) {
        Some(v) if !v.is_empty() => Ok(()),
        _ => Err(ArtifactoryError::bad_request(
            "Required request parameter 'itemTypes' is not present",
        )),
    }
}

async fn policy_runs_view(
    CompatUser(_): CompatUser,
    Query(params): Params,
) -> ApiResult<Json<Value>> {
    check_item_types(&params)?;
    Ok(Json(empty_page(&params)))
}

/// No retention policy exists, so every policy run is unknown.
pub fn unknown_policy(policy: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("Policy '{policy}' was not found"))
}

async fn policy_run(
    CompatUser(_): CompatUser,
    Path((policy, _trigger)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Err(unknown_policy(&policy))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn empty_page_has_the_pagination_fields() {
        let body = empty_page(&HashMap::new());
        assert_eq!(body["runViews"], json!([]));
        let p = &body["pagination"];
        assert_eq!(p["pageSize"], DEFAULT_PAGE_SIZE);
        assert_eq!(p["currentPage"], 1);
        assert_eq!(p["lastPage"], 1);
        assert_eq!(p["total"], 0);
    }

    #[test]
    fn empty_page_follows_the_request() {
        let body = empty_page(&params(&[("page", "3"), ("pageSize", "10")]));
        assert_eq!(body["pagination"]["pageSize"], 10);
        assert_eq!(body["pagination"]["currentPage"], 3);
        let body = empty_page(&params(&[("page", "0"), ("pageSize", "x")]));
        assert_eq!(body["pagination"]["pageSize"], DEFAULT_PAGE_SIZE);
        assert_eq!(body["pagination"]["currentPage"], 1);
    }

    #[test]
    fn item_types_is_required() {
        let err = check_item_types(&HashMap::new()).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(err.body()["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("itemTypes"));
        assert!(check_item_types(&params(&[("itemTypes", " ")])).is_err());
        assert!(check_item_types(&params(&[("itemTypes", "npm")])).is_ok());
    }

    #[test]
    fn unknown_policy_is_404() {
        let err = unknown_policy("p1");
        assert_eq!(err.status, StatusCode::NOT_FOUND);
        assert!(err.body()["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("p1"));
    }

    /// The archive v2 routes register next to the storage routes (and the
    /// folder download route) without a router conflict.
    #[test]
    fn routes_coexist_with_the_storage_routes() {
        let _ = super::super::super::storage::routes();
    }
}
