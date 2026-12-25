//! Component export (plan task 7.1; REQ-XRAY-DATA-030-037).
//!
//! `POST /xray/api/v2/component/exportDetails` takes
//! `{"package_type","component_name","path":"<repo>/<path>", <selectors>}` and
//! answers a zip of the selected documents, written by
//! [`crate::compat::scan::sbom::export`] from the artifact's stored scan.
//! The deprecated `v1` path validates the same keys and then answers
//! `400 Non of the export options were selected`.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use chrono::Utc;
use serde_json::json;
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::scan::report::artifact_rows;
use crate::compat::scan::sbom::export::{self, Extra, Input, Request};
use crate::compat::scan::view;
use crate::compat::xray::report_model::Kind;
use crate::compat::xray::summary::{by_path, enriched_issues, internal, scanned, NOT_INDEXED};
use crate::compat::xray::wire::{parse_object, BodyError};

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v2/component/exportDetails", post(export_v2))
        .route("/xray/api/v1/component/exportDetails", post(export_v1))
}

fn bad(text: &'static str) -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, text)
}

async fn export_v1(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    body: Bytes,
) -> Response {
    run(&state, &auth, &body, true)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn export_v2(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    body: Bytes,
) -> Response {
    run(&state, &auth, &body, false)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn run(
    state: &SharedState,
    auth: &AuthExtension,
    body: &[u8],
    v1: bool,
) -> Result<Response, XrayError> {
    let body = parse_object(body, BodyError::Json)?;
    let req = export::parse(&body, v1).map_err(bad)?;
    let not_found = || XrayError::new(StatusCode::NOT_FOUND, NOT_INDEXED);
    let (repo, path) = req
        .path
        .trim_matches('/')
        .split_once('/')
        .ok_or_else(not_found)?;
    let a = by_path(state, repo, path).await?.ok_or_else(not_found)?;
    if !scanned(state, auth, &a).await? {
        return Err(not_found());
    }
    let input = Input {
        serial: Uuid::new_v4(),
        created: Utc::now(),
        package_type: req.package_type.clone(),
        component_name: req.component_name.clone(),
        path: a.repo_path(),
        sha256: a.sha256.clone(),
        components: view::components(&state.db, a.id).await.map_err(internal)?,
        issues: enriched_issues(state, a.id).await?,
    };
    let extra = extra_rows(state, &req, &a).await?;
    let entries = export::entries(&req, &input, &extra).map_err(internal)?;
    let zip = export::zip(&entries).map_err(internal)?;
    let name = format!(
        "{}_Export.zip",
        export::prefix(&req.package_type, &input.sha256)
    );
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        zip,
    )
        .into_response())
}

/// The violation and operational-risk rows, in the report row shapes.
async fn extra_rows(
    state: &SharedState,
    req: &Request,
    a: &crate::compat::xray::summary::Located,
) -> Result<Extra, XrayError> {
    let mut extra = Extra::default();
    let s = &req.select;
    if s.table.is_none() {
        return Ok(extra);
    }
    if s.violations {
        extra.violations = artifact_rows(state, Kind::Violations, &json!({}), a)
            .await
            .map_err(internal)?;
    }
    if s.operational_risk {
        extra.operational_risk = artifact_rows(state, Kind::OperationalRisks, &json!({}), a)
            .await
            .map_err(internal)?;
    }
    Ok(extra)
}
