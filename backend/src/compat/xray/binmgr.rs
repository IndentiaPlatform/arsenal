//! Binary managers and the indexed-repository set (plan task 2.1;
//! REQ-SCAN-006, 010, 011; REQ-XRAY-DATA-006, 095).
//!
//! There is one binary manager, `default`: this instance's Artifactory API.
//!
//! - `GET /xray/api/v1/binMgr` and `GET /xray/api/v2/binMgr[/<id>]` list
//!   it; the v2 form adds the build and release-bundle indexing objects
//!   ([`super::index_lists`]). An unknown id answers `404`.
//! - `GET|PUT /xray/api/v1/binMgr/<id>/repos` read and replace the indexed
//!   repository set ([`crate::compat::scan::index`]).

use axum::body::Bytes;
use axum::extract::{OriginalUri, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::repos::handlers::{all_views, artifactory_base};
use crate::compat::scan::index;
use crate::compat::system::ARTIFACTORY_VERSION;
use crate::compat::xray::index_lists;
use crate::compat::xray::wire::{info, parse_object, BodyError, XrayAdmin};

/// The one binary manager's id.
pub const BIN_MGR_ID: &str = "default";

/// The `info` of a successful `PUT .../repos`.
pub const REPOS_UPDATED: &str = "Indexed repositories were updated successfully";

/// The `400` of a `PUT .../repos` body without `indexed_repos`.
pub const REPOS_MISSING: &str = "indexed_repos is missing";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/binMgr", get(list_v1))
        .route("/xray/api/v2/binMgr", get(list_v2))
        .route("/xray/api/v2/binMgr/{id}", get(read_v2))
        .route(
            "/xray/api/v1/binMgr/{id}/repos",
            get(read_repos).put(put_repos),
        )
}

/// `404` for any id but [`BIN_MGR_ID`]; the original's text (it answers
/// `500`, REQ-XRAY-DATA-006 lets us answer `404`).
pub(crate) fn check_id(id: &str) -> Result<(), XrayError> {
    if id == BIN_MGR_ID {
        Ok(())
    } else {
        Err(XrayError::new(
            StatusCode::NOT_FOUND,
            format!("Failed to retrive Artifactory {id}"),
        ))
    }
}

/// The v1 entry: id, URL, version and licence state.
pub fn entry_v1(url: &str) -> Value {
    json!({
        "binMgrId": BIN_MGR_ID,
        "binMgrUrl": url,
        "version": ARTIFACTORY_VERSION,
        "license_valid": true,
    })
}

/// The v2 entry: the v1 entry plus the build and release-bundle indexing
/// objects ([`index_lists::manager_configs`]; release bundles v1 are never
/// indexed here).
pub fn entry_v2(url: &str, builds: Value, rbv2: Value) -> Value {
    let mut e = entry_v1(url);
    e["indexed_builds"] = builds;
    e["indexed_release_bundles"] = index_lists::config_object(&[], &Default::default());
    e["indexed_release_bundles_v2"] = rbv2;
    e
}

/// The v2 entry with the stored indexing lists.
async fn stored_entry_v2(state: &SharedState, url: &str) -> Result<Value, XrayError> {
    let (builds, rbv2) = index_lists::manager_configs(&state.db)
        .await
        .map_err(internal)?;
    Ok(entry_v2(url, builds, rbv2))
}

fn url_of(headers: &HeaderMap, uri: &Uri) -> String {
    artifactory_base(headers, uri)
}

async fn list_v1(_a: XrayAdmin, headers: HeaderMap, OriginalUri(uri): OriginalUri) -> Response {
    Json(json!([entry_v1(&url_of(&headers, &uri))])).into_response()
}

async fn list_v2(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Response {
    match stored_entry_v2(&state, &url_of(&headers, &uri)).await {
        Ok(e) => Json(json!([e])).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn read_v2(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Path(id): Path<String>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Response {
    let run = async {
        check_id(&id)?;
        stored_entry_v2(&state, &url_of(&headers, &uri)).await
    };
    match run.await {
        Ok(e) => Json(e).into_response(),
        Err(e) => e.into_response(),
    }
}

fn internal(e: impl std::fmt::Display) -> XrayError {
    tracing::warn!(error = %e, "compat xray index set failed");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

async fn read_repos(
    State(state): State<SharedState>,
    XrayAdmin(auth): XrayAdmin,
    Path(id): Path<String>,
) -> Response {
    let run = async {
        check_id(&id)?;
        let views = all_views(&state, &auth)
            .await
            .map_err(|e| internal(e.messages.join("; ")))?;
        Ok::<_, XrayError>(Json(index::index_doc(&views)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn put_repos(
    State(state): State<SharedState>,
    XrayAdmin(auth): XrayAdmin,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let run = async {
        check_id(&id)?;
        let body = parse_object(&body, BodyError::Json)?;
        let wanted = index::requested_set(&body)
            .ok_or_else(|| XrayError::new(StatusCode::BAD_REQUEST, REPOS_MISSING))?;
        let views = all_views(&state, &auth)
            .await
            .map_err(|e| internal(e.messages.join("; ")))?;
        for (view, on) in index::changes(&views, &wanted) {
            index::set_indexed(&state, view, on)
                .await
                .map_err(internal)?;
        }
        Ok::<_, XrayError>(info(StatusCode::OK, REPOS_UPDATED))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_carry_the_documented_keys() {
        let v1 = entry_v1("http://h/artifactory");
        assert_eq!(v1["binMgrId"], BIN_MGR_ID);
        assert_eq!(v1["binMgrUrl"], "http://h/artifactory");
        assert_eq!(v1["version"], ARTIFACTORY_VERSION);
        assert_eq!(v1["license_valid"], true);
        assert!(v1.get("indexed_builds").is_none());
        let empty = index_lists::config_object(&[], &Default::default());
        let v2 = entry_v2("http://h/artifactory", empty.clone(), empty);
        for k in [
            "indexed_builds",
            "indexed_release_bundles",
            "indexed_release_bundles_v2",
        ] {
            assert_eq!(v2[k]["config_type"], 0, "{k}");
            for f in ["names", "include_patterns", "exclude_patterns"] {
                assert_eq!(v2[k][f], json!([]), "{k}.{f}");
            }
        }
        assert_eq!(v2["binMgrId"], BIN_MGR_ID);
    }

    #[test]
    fn only_the_default_manager_exists() {
        assert!(check_id(BIN_MGR_ID).is_ok());
        let e = check_id("nosuch").unwrap_err().into_response();
        assert_eq!(e.status(), StatusCode::NOT_FOUND);
    }
}
