//! Impact analysis on demand (plan task 7.3; REQ-XRAY-DATA-100, 126).
//!
//! - `POST /xray/api/v1/triggerImpactByCveAsync/<cve>` and
//!   `triggerImpactByVulnIdAsync/<issue id>` check the media type first
//!   (`415 Content-Type is wrong or missing`) and answer
//!   `{"info":"Impact analysis has been successfully triggered on <n> blobs
//!   for cve <id>"}`, `n` being the number of distinct blobs (sha256) of live
//!   artifacts with a finding for that issue. Impact here is computed on
//!   read from the stored findings, so nothing is queued.
//! - `POST /xray/api/v1/impactPoc` answers `[]` (its input is not
//!   determinable, REQ-XRAY-DATA-126).
//! - `POST /xray/api/v1/impact` answers an empty `200` when there is nothing
//!   to compute (`{}`); with `{"vulnerabilities":[...]}` it answers the
//!   impacted artifacts per vulnerability (the impact search's row shape),
//!   `[]` when none is known.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::xray::sbom_search::{impact_doc, impacted, readable_rows, Search};
use crate::compat::xray::summary::internal;
use crate::compat::xray::wire::{info, parse_object, require_json_type, BodyError};

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/xray/api/v1/triggerImpactByCveAsync/{id}",
            post(trigger_by_cve),
        )
        .route(
            "/xray/api/v1/triggerImpactByVulnIdAsync/{id}",
            post(trigger_by_vuln_id),
        )
        .route("/xray/api/v1/impactPoc", post(impact_poc))
        .route("/xray/api/v1/impact", post(impact))
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// The trigger's `info` text.
pub fn triggered(blobs: i64, id: &str) -> String {
    format!("Impact analysis has been successfully triggered on {blobs} blobs for cve {id}")
}

/// The vulnerability ids of an `/impact` body (`vulnerabilities`, strings
/// only, trimmed, empty ones dropped).
pub fn vulnerabilities(body: &Map<String, Value>) -> Vec<String> {
    body.get("vulnerabilities")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// An `/impact` body: empty is `{}` (no body at all too).
fn body_object(body: &Bytes) -> Result<Map<String, Value>, XrayError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    parse_object(body, BodyError::Json)
}

// ---------------------------------------------------------------------------
// Store reads
// ---------------------------------------------------------------------------

/// Distinct blobs of live artifacts with a finding for `id` (issue id, key
/// or alias such as a CVE).
async fn blob_count(db: &arsenal_store::StorePool, id: &str) -> arsenal_store::Result<i64> {
    arsenal_store::query_scalar(
        "SELECT count(DISTINCT COALESCE(a.checksum_sha256::text, a.id::text)) \
         FROM compat_xr_findings f \
         JOIN compat_xr_issues i ON i.issue_id = f.issue_id \
         JOIN artifacts a ON a.id = f.artifact_id AND a.is_deleted = false \
         WHERE i.issue_id = $1 OR i.issue_key = $1 OR $1 = ANY(i.aliases)",
    )
    .bind(id)
    .fetch_one(db)
    .await
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn trigger(state: &SharedState, headers: &HeaderMap, id: &str) -> Response {
    let run = async {
        require_json_type(headers)?;
        let id = id.trim();
        let n = blob_count(&state.db, id).await.map_err(internal)?;
        Ok::<_, XrayError>(info(StatusCode::OK, triggered(n, id)))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn trigger_by_cve(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    trigger(&state, &headers, &id).await
}

async fn trigger_by_vuln_id(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    trigger(&state, &headers, &id).await
}

async fn impact_poc(CompatUser(_auth): CompatUser, headers: HeaderMap) -> Response {
    match require_json_type(&headers) {
        Ok(()) => Json(json!([])).into_response(),
        Err(e) => e.into_response(),
    }
}

/// The most vulnerability ids one `/impact` call looks up.
const MAX_IDS: usize = 100;

async fn impact(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let run = async {
        require_json_type(&headers)?;
        let ids = vulnerabilities(&body_object(&body)?);
        if ids.is_empty() {
            return Ok::<_, XrayError>(StatusCode::OK.into_response());
        }
        let mut out = Vec::new();
        for id in ids.into_iter().take(MAX_IDS) {
            let rows = impacted(&state.db, &Search::Vulnerability(id.clone()))
                .await
                .map_err(internal)?;
            let rows = readable_rows(&state, &auth, rows).await?;
            if rows.is_empty() {
                continue;
            }
            let impacted: Vec<Value> = rows.iter().map(impact_doc).collect();
            out.push(json!({ "vulnerability": id, "impacted_artifacts": impacted }));
        }
        Ok(Json(Value::Array(out)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trigger_text_names_blobs_and_id() {
        assert_eq!(
            triggered(2, "CVE-2020-8203"),
            "Impact analysis has been successfully triggered on 2 blobs for cve CVE-2020-8203"
        );
    }

    #[test]
    fn impact_bodies_name_their_vulnerabilities() {
        let b = |v: Value| v.as_object().cloned().unwrap();
        assert!(vulnerabilities(&b(json!({}))).is_empty());
        assert_eq!(
            vulnerabilities(&b(json!({"vulnerabilities":[" CVE-1 ", 3, "", "XRAY-2"]}))),
            vec!["CVE-1", "XRAY-2"]
        );
        assert!(vulnerabilities(&b(json!({"vulnerabilities":"CVE-1"}))).is_empty());
    }

    #[test]
    fn an_empty_impact_body_is_an_empty_object() {
        assert!(body_object(&Bytes::from_static(b"  ")).unwrap().is_empty());
        assert!(body_object(&Bytes::from_static(b"{}")).unwrap().is_empty());
        assert!(body_object(&Bytes::from_static(b"nope")).is_err());
    }

    #[tokio::test]
    async fn routes_are_mounted_behind_the_auth_layer() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use tower::ServiceExt;
        let state = crate::compat::tests::test_state();
        let app =
            crate::compat::router(&state, crate::compat::tests::test_native()).with_state(state);
        for uri in [
            "/xray/api/v1/triggerImpactByCveAsync/CVE-2020-8203",
            "/xray/api/v1/triggerImpactByVulnIdAsync/XRAY-1",
            "/xray/api/v1/impactPoc",
            "/xray/api/v1/impact",
        ] {
            let req = Request::builder()
                .method(Method::POST)
                .uri(uri)
                .body(Body::from("{}"))
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }
    }
}
