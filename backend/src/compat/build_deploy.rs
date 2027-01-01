//! Deploying a build-info file into a build-info repository
//! (REQ-AF-BUILDS-025): `PUT /artifactory/<buildRepo>/<path>` and
//! `PUT /artifactory/api/build/buildUploadRedirect/<buildRepo>/<path>`.
//!
//! The body is parsed as a build-info, the run is registered as a publish
//! would register it ([`super::builds::register`]) and the file lands under
//! the canonical `<name>/<number>-<started millis>.json`, whatever path the
//! client used; the answer is the deploy result of that file.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;

use super::access_tokens::presented_secret;
use super::auth::CompatAuthState;
use super::build_runs::{Run, DEFAULT_BUILD_REPO};
use super::error::ArtifactoryError;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

/// Prefix of the redirect route, after `/artifactory/`.
pub const REDIRECT_PREFIX: &str = "api/build/buildUploadRedirect";

type ApiResult<T> = std::result::Result<T, Response>;

/// The refusal of anything that is not a build-info JSON file.
pub fn not_build_info(repo: &str) -> String {
    format!(
        "Repository {repo} rejected the artifact: \
         Build Info repositories only supports build-info.json files"
    )
}

fn refuse(status: StatusCode, message: impl Into<String>) -> Response {
    ArtifactoryError::new(status, message).into_response()
}

/// Split what follows [`REDIRECT_PREFIX`] into `(repo, path)`, both decoded;
/// `None` when either is missing.
pub fn split_redirect(rest: &str) -> Option<(String, String)> {
    let rest = rest.strip_prefix('/')?;
    let (repo, path) = rest.split_once('/')?;
    let path = path.trim_matches('/');
    if repo.is_empty() || path.is_empty() {
        return None;
    }
    let decode = |s: &str| {
        urlencoding::decode(s)
            .map(|d| d.into_owned())
            .unwrap_or_else(|_| s.to_string())
    };
    Some((decode(repo), decode(path)))
}

/// Whether a deployed path may hold a build-info file.
pub fn is_json_path(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|f| f.len() > ".json".len() && f.to_ascii_lowercase().ends_with(".json"))
}

/// Whether `key` is a build-info repository: the system one, or a compat
/// repository of package type `buildinfo`.
pub async fn is_build_repo(state: &SharedState, key: &str) -> bool {
    if key == DEFAULT_BUILD_REPO {
        return true;
    }
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM compat_repo_config c \
         JOIN repositories r ON r.id = c.repository_id \
         WHERE r.key = $1 AND lower(c.package_type) = $2)",
    )
    .bind(key)
    .bind(super::system_repos::BUILDINFO)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false)
}

/// `PUT api/build/buildUploadRedirect<rest>`.
pub async fn redirect(
    state: &SharedState,
    auth: &CompatAuthState,
    request: Request,
    rest: &str,
) -> Response {
    let Some((repo, path)) = split_redirect(rest) else {
        let repo = rest.trim_matches('/').split('/').next().unwrap_or_default();
        let repo = if repo.is_empty() {
            DEFAULT_BUILD_REPO
        } else {
            repo
        };
        return refuse(StatusCode::BAD_REQUEST, not_build_info(repo));
    };
    if !is_build_repo(state, &repo).await {
        return refuse(StatusCode::BAD_REQUEST, not_build_info(&repo));
    }
    deploy(state, auth, request, &repo, &path).await
}

/// `PUT /artifactory/<repo>/<path>` into a build-info repository.
pub async fn deploy(
    state: &SharedState,
    auth: &CompatAuthState,
    request: Request,
    repo: &str,
    path: &str,
) -> Response {
    try_deploy(state, auth, request, repo, path)
        .await
        .unwrap_or_else(|r| r)
}

async fn try_deploy(
    state: &SharedState,
    auth: &CompatAuthState,
    mut request: Request,
    repo: &str,
    path: &str,
) -> ApiResult<Response> {
    let user = super::builds::caller(auth, &mut request).await?;
    may_deploy(state, &user, repo).await?;
    if !is_json_path(path) {
        return Err(refuse(StatusCode::BAD_REQUEST, not_build_info(repo)));
    }
    let secret = presented_secret(request.headers());
    let base = super::repos::handlers::artifactory_base(request.headers(), request.uri());
    let (_, body) = request.into_parts();
    let bytes = super::builds::read_body(Body::new(body)).await?;
    let published = super::builds::validate(&bytes, Utc::now()).map_err(|e| {
        tracing::debug!(error = %e, repo, path, "deployed file is not a build-info");
        refuse(StatusCode::BAD_REQUEST, not_build_info(repo))
    })?;
    let p = super::builds::register(state, auth, &user, secret, published).await?;
    let run = Run {
        name: &p.name,
        number: &p.number,
        started: p.started,
        body: &p.body,
        build_id: None,
        created_by: user.user_id,
    };
    let stored = super::build_runs::store(state, repo, &run)
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, repo, "build-info file not stored");
            refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Build-info file not stored",
            )
        })?;
    super::replication::exec::on_deploy(state, repo, &stored);
    let item = super::content::deploy::find_item(state, repo, &stored)
        .await
        .ok_or_else(|| {
            refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Build-info file not stored",
            )
        })?;
    let body = super::content::deploy::created_body(&base, repo, &item);
    let location = body["downloadUri"].as_str().unwrap_or_default().to_string();
    let mut out = (StatusCode::CREATED, axum::Json(body)).into_response();
    if let Ok(v) = HeaderValue::from_str(&location) {
        out.headers_mut().insert(header::LOCATION, v);
    }
    Ok(out)
}

/// Whether `user` may deploy into `repo`; the refusal otherwise.
async fn may_deploy(state: &SharedState, user: &AuthExtension, repo: &str) -> ApiResult<()> {
    let found = crate::services::repository_service::RepositoryService::new(state.db.clone())
        .get_by_key(repo)
        .await
        .map_err(|_| {
            refuse(
                StatusCode::NOT_FOUND,
                format!("Repository {repo} not found"),
            )
        })?;
    if !super::auth::token_allows(user, "write:artifacts", Some(found.id)) {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "The token does not carry the write:artifacts scope",
        ));
    }
    let allowed = super::auth::may_access_repo(state, user, found.id, "write")
        .await
        .unwrap_or(false);
    if !allowed {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            format!(
                "User '{}' is not permitted to deploy into '{repo}'",
                user.username
            ),
        ));
    }
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_path_needs_repo_and_path() {
        assert_eq!(
            split_redirect("/artifactory-build-info/a%20b/1-2.json"),
            Some(("artifactory-build-info".into(), "a b/1-2.json".into()))
        );
        assert_eq!(split_redirect("/x"), None);
        assert_eq!(split_redirect("/x/"), None);
        assert_eq!(split_redirect(""), None);
        assert_eq!(split_redirect("x/y"), None);
    }

    #[test]
    fn only_json_files_are_build_info() {
        assert!(is_json_path("n/1-2.json"));
        assert!(is_json_path("zzz.JSON"));
        assert!(!is_json_path("n/x.txt"));
        assert!(!is_json_path("n/.json"));
        assert!(!is_json_path("n/"));
    }

    #[test]
    fn refusal_names_the_rule() {
        assert!(not_build_info("r")
            .contains("Build Info repositories only supports build-info.json files"));
        assert!(not_build_info("r").starts_with("Repository r "));
    }
}
