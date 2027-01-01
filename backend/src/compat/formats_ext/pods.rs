//! CocoaPods extras Artifactory answers under `/artifactory/api/pods/<key>/`
//! (compat/PLAN-core.md 6.5; REQ-AF-STORAGE-033/042):
//!
//! - `GET deprecated_podspecs.txt`: the native CDN deprecation list (empty);
//! - `GET pod/pkg/<name>/<version>`: the pod archive, served by the native
//!   `pods/<name>-<version>.tar.gz`; an unknown pod is a `404` naming it;
//! - `GET all_pods.txt`: the pod names of the spec index. Only a virtual
//!   has one (`200 text/plain`); its names come from remote members' upstream
//!   spec repositories, which the fork does not index, and local pods never
//!   enter it, so the list is empty. A local or remote answers `404`.
//!
//! Every other `api/pods` path is left to the dispatcher's fallback.

use axum::{
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};

use crate::api::middleware::auth::AuthExtension;
use crate::api::middleware::auth::{extract_token, try_resolve_auth_outcome, AuthOutcome};
use crate::api::SharedState;
use crate::compat::auth::{readable_repo_ids, CompatAuthState};
use crate::compat::content::forward_native;
use crate::compat::error::ArtifactoryError;
use crate::compat::npm_api::refusal;
use crate::models::repository::RepositoryVisibility;

/// A CocoaPods request this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Extra {
    /// `deprecated_podspecs.txt`.
    Deprecated,
    /// `all_pods.txt`.
    AllPods,
    /// `pod/pkg/<name>/<version>`.
    Pod { name: String, version: String },
}

/// Classify `<key>/<rest>` (the part after `api/pods/`, still encoded).
pub fn classify(method: &Method, path: &str) -> Option<(String, Extra)> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let (key, rest) = path.split_once('/')?;
    if key.is_empty() {
        return None;
    }
    let extra = match rest {
        "deprecated_podspecs.txt" => Extra::Deprecated,
        "all_pods.txt" => Extra::AllPods,
        _ => {
            let segs: Vec<&str> = rest.strip_prefix("pod/pkg/")?.split('/').collect();
            match segs.as_slice() {
                [name, version] if valid(name) && valid(version) => Extra::Pod {
                    name: decode(name),
                    version: decode(version),
                },
                _ => return None,
            }
        }
    };
    Some((key.to_string(), extra))
}

fn valid(seg: &str) -> bool {
    let d = decode(seg);
    !d.is_empty() && d != "." && d != ".." && !d.contains(['/', '\\'])
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

/// The native archive path of a pod (`pods/<name>-<version>.tar.gz`).
pub fn archive_path(key: &str, name: &str, version: &str) -> String {
    format!(
        "/cocoapods/{key}/pods/{}-{}.tar.gz",
        urlencoding::encode(name),
        urlencoding::encode(version)
    )
}

pub fn missing_pod_message(repo: &str, name: &str, version: &str) -> String {
    format!("Pod '{name}' version '{version}' was not found in repository '{repo}'")
}

/// Serve a classified request.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    request: Request,
    key: &str,
    extra: Extra,
) -> Response {
    let repo = decode(key);
    match extra {
        Extra::Deprecated => {
            forward_native(
                native,
                request,
                &format!("/cocoapods/{key}/deprecated_podspecs.txt"),
            )
            .await
        }
        Extra::Pod { name, version } => {
            let target = archive_path(key, &name, &version);
            let response = forward_native(native, request, &target).await;
            if response.status() == StatusCode::NOT_FOUND {
                ArtifactoryError::not_found(missing_pod_message(&repo, &name, &version))
                    .into_response()
            } else {
                response
            }
        }
        Extra::AllPods => {
            let path = request.uri().path().to_string();
            let user =
                match try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true)
                    .await
                {
                    AuthOutcome::Resolved(user) => Some(user),
                    AuthOutcome::NoCredential => None,
                    outcome => return refusal(&path, outcome),
                };
            all_pods(state, user.as_ref(), &repo).await
        }
    }
}

async fn all_pods(state: &SharedState, user: Option<&AuthExtension>, repo: &str) -> Response {
    let row: Option<(uuid::Uuid, String, String, RepositoryVisibility)> = arsenal_store::query_as(
        "SELECT id, repo_type::text, format::text, visibility FROM repositories WHERE key = $1",
    )
    .bind(repo)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let not_found = || ArtifactoryError::not_found("Not Found").into_response();
    let Some((id, repo_type, format, visibility)) = row else {
        return not_found();
    };
    let readable = readable_repo_ids(state, user, &[(id, visibility)])
        .await
        .map(|ids| ids.contains(&id))
        .unwrap_or(false);
    if !readable || !has_spec_index(&repo_type, &format) {
        return not_found();
    }
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        String::new(),
    )
        .into_response()
}

/// Whether `all_pods.txt` is served: only a CocoaPods virtual has a spec
/// index.
pub fn has_spec_index(repo_type: &str, format: &str) -> bool {
    repo_type == "virtual" && format == "cocoapods"
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn c(method: Method, path: &str) -> Option<(String, Extra)> {
        classify(&method, path)
    }

    #[test]
    fn classifies_the_extras() {
        assert_eq!(
            c(Method::GET, "p/deprecated_podspecs.txt"),
            Some(("p".into(), Extra::Deprecated))
        );
        assert_eq!(
            c(Method::HEAD, "p/all_pods.txt"),
            Some(("p".into(), Extra::AllPods))
        );
        assert_eq!(
            c(Method::GET, "p/pod/pkg/Alamo%2BFire/1.0"),
            Some((
                "p".into(),
                Extra::Pod {
                    name: "Alamo+Fire".into(),
                    version: "1.0".into()
                }
            ))
        );
    }

    #[test]
    fn leaves_everything_else_alone() {
        assert_eq!(c(Method::PUT, "p/all_pods.txt"), None);
        assert_eq!(c(Method::GET, "p"), None);
        assert_eq!(c(Method::GET, "/all_pods.txt"), None);
        assert_eq!(c(Method::GET, "p/Specs/a/b"), None);
        assert_eq!(c(Method::GET, "p/pod/pkg/a"), None);
        assert_eq!(c(Method::GET, "p/pod/pkg/a/1.0/x"), None);
        assert_eq!(c(Method::GET, "p/pod/pkg/../1.0"), None);
        assert_eq!(c(Method::GET, "p/pod/pkg/a%2Fb/1.0"), None);
    }

    #[test]
    fn archive_path_and_message() {
        assert_eq!(
            archive_path("p", "Alamo+Fire", "1.0"),
            "/cocoapods/p/pods/Alamo%2BFire-1.0.tar.gz"
        );
        assert!(missing_pod_message("p", "afsnopod", "1.0").contains("afsnopod"));
    }

    #[test]
    fn only_a_cocoapods_virtual_has_a_spec_index() {
        assert!(has_spec_index("virtual", "cocoapods"));
        assert!(!has_spec_index("local", "cocoapods"));
        assert!(!has_spec_index("remote", "cocoapods"));
        assert!(!has_spec_index("virtual", "npm"));
    }
}
