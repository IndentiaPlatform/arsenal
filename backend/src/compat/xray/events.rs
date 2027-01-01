//! Custom issues over HTTP (plan task 3.5; REQ-XRAY-DATA-027).
//!
//! - `POST /xray/api/v1/events` (admin) adds a custom issue: `201`.
//! - `GET /xray/api/v2/events/<id>` answers it ([`custom::wire`]); an unknown
//!   id gives `404 {"error":"Failed to get vulnerability <id>"}`.
//! - `PUT /xray/api/v1/events/<id>` (admin) replaces it: `200`.
//! - `DELETE /xray/api/v1/events/<id>` (admin): `200 {"info":"Vulnerability
//!   with id <id> has been successfully deleted"}`.
//!
//! The model and the matcher are in [`crate::compat::scan::custom`]. Texts
//! of ours (no test asserts them): the create and update answers, and `409`
//! for a taken id.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::later::edge::router_404;
use crate::compat::scan::custom::{self, CustomIssue};
use crate::compat::xray::summary::internal;
use crate::compat::xray::wire::{info, XrayAdmin};

pub fn routes() -> Router<SharedState> {
    let r404 = || async { router_404() };
    Router::new()
        .route("/xray/api/v1/events", post(create).fallback(r404))
        .route(
            "/xray/api/v1/events/{id}",
            put(update).delete(remove).fallback(r404),
        )
        .route("/xray/api/v2/events/{id}", get(read).fallback(r404))
}

async fn create(
    _: XrayAdmin,
    State(state): State<SharedState>,
    body: Bytes,
) -> Result<Response, XrayError> {
    let issue = custom::parse(&body, None)?;
    if custom::exists(&state.db, &issue.id)
        .await
        .map_err(internal)?
        || !custom::create(&state.db, &issue).await.map_err(internal)?
    {
        return Err(XrayError::new(
            StatusCode::CONFLICT,
            format!("Vulnerability with id {} already exists", issue.id),
        ));
    }
    Ok(info(
        StatusCode::CREATED,
        format!(
            "Vulnerability with id {} has been successfully created",
            issue.id
        ),
    ))
}

async fn read(
    _: CompatUser,
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Response, XrayError> {
    let row = custom::get(&state.db, &id)
        .await
        .map_err(internal)?
        .ok_or_else(|| custom::not_found(&id))?;
    let issue = CustomIssue::from_row(&row);
    Ok(Json(custom::wire(&issue, &row.created_at, &row.updated_at)).into_response())
}

async fn update(
    _: XrayAdmin,
    State(state): State<SharedState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, XrayError> {
    let issue = custom::parse(&body, Some(&id))?;
    if !custom::update(&state.db, &issue).await.map_err(internal)? {
        return Err(custom::not_found(&id));
    }
    Ok(info(
        StatusCode::OK,
        format!("Vulnerability with id {id} has been successfully updated"),
    ))
}

async fn remove(
    _: XrayAdmin,
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Response, XrayError> {
    if !custom::delete(&state.db, &id).await.map_err(internal)? {
        return Err(custom::not_found(&id));
    }
    Ok(info(StatusCode::OK, custom::deleted_info(&id)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn other_methods_answer_the_router_404() {
        let app: Router = routes().with_state(crate::compat::tests::test_state());
        for (m, p) in [
            (Method::GET, "/xray/api/v1/events"),
            (Method::DELETE, "/xray/api/v2/events/X"),
            (Method::GET, "/xray/api/v1/events/X"),
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(m)
                        .uri(p)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{p}");
        }
    }

    #[tokio::test]
    async fn the_routes_need_credentials() {
        let app = crate::compat::router(
            &crate::compat::tests::test_state(),
            crate::compat::tests::test_native(),
        )
        .with_state(crate::compat::tests::test_state());
        for (m, p) in [
            (Method::POST, "/xray/api/v1/events"),
            (Method::GET, "/xray/api/v2/events/X"),
            (Method::PUT, "/xray/api/v1/events/X"),
            (Method::DELETE, "/xray/api/v1/events/X"),
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(m.clone())
                        .uri(p)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{m} {p}");
        }
    }
}
