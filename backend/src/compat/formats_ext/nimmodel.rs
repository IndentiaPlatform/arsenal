//! NVIDIA NIM model extras Artifactory answers under
//! `/artifactory/api/nimmodel/<key>/` (compat/PLAN-core.md 6.7;
//! REQ-AF-STORAGE-032).
//!
//! A `nimmodel` repository is remote only and stored as a native generic
//! remote (the package type lives in `compat_repo_config`). `GET v2/orgs`
//! lists the NGC organisations the remote may browse. The fork holds no NGC
//! API key for the upstream, so the list is the anonymous one: empty, with
//! NGC's `paginationInfo`. Any other key (unknown, unreadable or not a
//! `nimmodel` repository) answers `404`; every other path is left to the
//! dispatcher's fallback.

use axum::{
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use crate::api::middleware::auth::{extract_token, try_resolve_auth_outcome, AuthOutcome};
use crate::api::SharedState;
use crate::compat::auth::{readable_repo_ids, CompatAuthState};
use crate::compat::error::ArtifactoryError;
use crate::compat::npm_api::refusal;
use crate::models::repository::RepositoryVisibility;

/// Package type wire name of the repositories this module serves.
pub const PACKAGE_TYPE: &str = "nimmodel";

/// The repository key of a `GET <key>/v2/orgs` (the part after
/// `api/nimmodel/`), else `None`.
pub fn orgs_key(method: &Method, path: &str) -> Option<String> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let key = path
        .strip_suffix("/v2/orgs")
        .or_else(|| path.strip_suffix("/v2/orgs/"))?;
    (!key.is_empty() && !key.contains('/')).then(|| key.to_string())
}

/// The organisation list without upstream credentials.
pub fn empty_orgs() -> Value {
    json!({
        "organizations": [],
        "paginationInfo": {
            "index": 0,
            "size": 0,
            "totalPages": 0,
            "totalResults": 0
        }
    })
}

/// Answers `GET api/nimmodel/<key>/v2/orgs`.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    request: Request,
    key: &str,
) -> Response {
    let path = request.uri().path().to_string();
    let user =
        match try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await {
            AuthOutcome::Resolved(user) => Some(user),
            AuthOutcome::NoCredential => None,
            outcome => return refusal(&path, outcome),
        };
    let repo = urlencoding::decode(key)
        .map(|k| k.into_owned())
        .unwrap_or_else(|_| key.to_string());
    let row: Option<(uuid::Uuid, RepositoryVisibility, Option<String>)> = arsenal_store::query_as(
        "SELECT r.id, r.visibility, c.package_type FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id WHERE r.key = $1",
    )
    .bind(&repo)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let not_found = || ArtifactoryError::not_found("Not Found").into_response();
    let Some((id, visibility, package_type)) = row else {
        return not_found();
    };
    if package_type.as_deref() != Some(PACKAGE_TYPE) {
        return not_found();
    }
    let readable = readable_repo_ids(state, user.as_ref(), &[(id, visibility)])
        .await
        .map(|ids| ids.contains(&id))
        .unwrap_or(false);
    if !readable {
        return not_found();
    }
    (StatusCode::OK, Json(empty_orgs())).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_the_orgs_route() {
        assert_eq!(
            orgs_key(&Method::GET, "nim1/v2/orgs").as_deref(),
            Some("nim1")
        );
        assert_eq!(
            orgs_key(&Method::HEAD, "nim1/v2/orgs/").as_deref(),
            Some("nim1")
        );
        assert_eq!(orgs_key(&Method::POST, "nim1/v2/orgs"), None);
        assert_eq!(orgs_key(&Method::GET, "nim1/v2/orgs/x"), None);
        assert_eq!(orgs_key(&Method::GET, "/v2/orgs"), None);
        assert_eq!(orgs_key(&Method::GET, "a/b/v2/orgs"), None);
    }

    #[test]
    fn empty_list_has_pagination() {
        let v = empty_orgs();
        assert_eq!(v["organizations"], json!([]));
        assert_eq!(v["paginationInfo"]["totalResults"], 0);
    }
}
