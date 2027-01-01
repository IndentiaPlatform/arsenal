//! Scan maintenance calls (plan task 4.3; REQ-SCAN-044, REQ-XRAY-DATA-107).
//!
//! - `POST /xray/api/v1/applyWatch` with `{"watch_names":[..],"date_range":
//!   {"start_date","end_date"}}`: every named watch must exist (`404 Watch
//!   was not found` otherwise); then the watches are applied to the content
//!   already scanned, in the background, and the call answers `202`. The
//!   worker re-evaluates every evaluated artifact on its next round
//!   ([`crate::compat::scan::evaluate::touch`]), a superset of the date range.
//! - `POST /xray/api/v1/historyScan` with `{"watch_name"}`: an unknown watch
//!   gives `404 failed to get watch`; a known one is re-applied like above.
//! - `POST /xray/api/v1/cancelHistoryScan` with `{"watch_name"}`: the media
//!   type is checked first (`415 Content-Type is wrong or missing`), then an
//!   unknown watch gives `404 watch does not exist`. Applying runs in one
//!   worker round, so there is never anything left to cancel.
//!
//! `cancelRepositoryIndex/<repo>` lives in [`super::artifact_info`].

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use serde_json::{Map, Value};

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::scan::evaluate;
use crate::compat::xray::projects::db_error;
use crate::compat::xray::watch_model::NOT_FOUND;
use crate::compat::xray::wire::{info, parse_object, require_json_type, BodyError, XrayAdmin};

pub const APPLY_STARTED: &str = "History Scan is in progress";
pub const HISTORY_UNKNOWN: &str = "failed to get watch";
pub const HISTORY_STARTED: &str = "History scan started successfully";
pub const CANCEL_UNKNOWN: &str = "watch does not exist";
pub const CANCEL_DONE: &str = "History scan was cancelled successfully";
pub const WATCH_NAMES_MISSING: &str = "watch_names is missing";
pub const WATCH_NAME_MISSING: &str = "watch name is missing";

type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/applyWatch", post(apply_watch))
        .route("/xray/api/v1/historyScan", post(history_scan))
        .route("/xray/api/v1/cancelHistoryScan", post(cancel_history_scan))
}

/// The non-empty, de-duplicated `watch_names` of an applyWatch body.
pub fn watch_names(body: &Map<String, Value>) -> XResult<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    if let Some(Value::Array(items)) = body.get("watch_names") {
        for n in items {
            let Some(n) = n.as_str().map(str::trim).filter(|n| !n.is_empty()) else {
                return Err(XrayError::new(StatusCode::BAD_REQUEST, WATCH_NAMES_MISSING));
            };
            if !names.iter().any(|x| x == n) {
                names.push(n.to_owned());
            }
        }
    }
    if names.is_empty() {
        return Err(XrayError::new(StatusCode::BAD_REQUEST, WATCH_NAMES_MISSING));
    }
    Ok(names)
}

/// The `watch_name` of a history-scan body, if any.
pub fn watch_name(body: &Map<String, Value>) -> Option<&str> {
    body.get("watch_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
}

async fn watch_exists(db: &StorePool, name: &str) -> XResult<bool> {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM compat_xr_watches WHERE name = $1)",
    )
    .bind(name)
    .fetch_one(db)
    .await
    .map_err(db_error)
}

async fn apply(state: &SharedState, body: &Bytes) -> XResult<Response> {
    let body = parse_object(body, BodyError::Json)?;
    let names = watch_names(&body)?;
    for n in &names {
        if !watch_exists(&state.db, n).await? {
            return Err(XrayError::new(StatusCode::NOT_FOUND, NOT_FOUND));
        }
    }
    evaluate::touch(&state.db).await;
    Ok(info(StatusCode::ACCEPTED, APPLY_STARTED))
}

async fn apply_watch(State(state): State<SharedState>, _a: XrayAdmin, body: Bytes) -> Response {
    apply(&state, &body)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn history(state: &SharedState, body: &Bytes) -> XResult<Response> {
    let body = parse_object(body, BodyError::Json)?;
    let Some(name) = watch_name(&body) else {
        return Err(XrayError::new(StatusCode::BAD_REQUEST, WATCH_NAME_MISSING));
    };
    if !watch_exists(&state.db, name).await? {
        return Err(XrayError::new(StatusCode::NOT_FOUND, HISTORY_UNKNOWN));
    }
    evaluate::touch(&state.db).await;
    Ok(info(StatusCode::OK, HISTORY_STARTED))
}

async fn history_scan(State(state): State<SharedState>, _a: XrayAdmin, body: Bytes) -> Response {
    history(&state, &body)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn cancel_history(
    state: &SharedState,
    headers: &HeaderMap,
    body: &Bytes,
) -> XResult<Response> {
    require_json_type(headers)?;
    let body = parse_object(body, BodyError::Json)?;
    let known = match watch_name(&body) {
        Some(name) => watch_exists(&state.db, name).await?,
        None => false,
    };
    if !known {
        return Err(XrayError::new(StatusCode::NOT_FOUND, CANCEL_UNKNOWN));
    }
    Ok(info(StatusCode::OK, CANCEL_DONE))
}

async fn cancel_history_scan(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    cancel_history(&state, &headers, &body)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn watch_names_are_required_trimmed_and_unique() {
        assert_eq!(
            watch_names(&obj(json!({"watch_names": [" a ", "b", "a"]}))).unwrap(),
            vec!["a".to_owned(), "b".to_owned()]
        );
        for bad in [
            json!({}),
            json!({"watch_names": []}),
            json!({"watch_names": "a"}),
            json!({"watch_names": ["a", 1]}),
            json!({"watch_names": [" "]}),
        ] {
            let e = watch_names(&obj(bad.clone())).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn watch_name_reads_a_non_empty_string() {
        assert_eq!(watch_name(&obj(json!({"watch_name": " w "}))), Some("w"));
        assert_eq!(watch_name(&obj(json!({"watch_name": ""}))), None);
        assert_eq!(watch_name(&obj(json!({"watch_name": 3}))), None);
        assert_eq!(watch_name(&obj(json!({}))), None);
    }

    #[test]
    fn the_cancel_calls_check_the_media_type_first() {
        let headers = HeaderMap::new();
        let e = require_json_type(&headers).unwrap_err();
        assert_eq!(e.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn routes_are_mounted_behind_the_admin_guard() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use tower::ServiceExt;
        let state = crate::compat::tests::test_state();
        let app =
            crate::compat::router(&state, crate::compat::tests::test_native()).with_state(state);
        for p in [
            "/xray/api/v1/applyWatch",
            "/xray/api/v1/historyScan",
            "/xray/api/v1/cancelHistoryScan",
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri(p)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{p}");
        }
    }
}
