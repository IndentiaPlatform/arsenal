//! Agent Packages (APM, plan C11) under `$AF/api/agentpackages/<key>/v1/...`.
//!
//! - `PUT v1/packages/<owner>/<name>/versions/<v>` (zip body) stores the
//!   package at `<owner>/<name>/<name>-<v>.zip` through the content layer
//!   (a virtual deploys into its `defaultDeploymentRepo`) and answers `201`
//!   `{package: "<owner>/<name>", version, digest: "sha256:<hex>"}`.
//! - `GET`/`HEAD .../versions/<v>/download` serves the stored zip (remotes and
//!   virtuals resolve it like any item); `GET .../versions/<v>` answers the
//!   same document as the publish.
//! - `GET`/`HEAD .../versions` (apm's resolver, JF-CLI-LATER-038) lists the
//!   stored versions as `{versions: [{version, digest, published_at}]}`;
//!   a package with no stored version answers `404`.
//! - A path deploy outside `<owner>/<name>/<name>-<v>.zip` is refused with
//!   `400` "Invalid path structure" ([`AgentPackagesHooks`]).
//!
//! Remote and virtual repositories are accepted, as on the original.

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, Deploy, FormatHooks};
use crate::compat::formats::lang::{content_uri, deploy_bytes, stored, upload_bytes};

/// Largest package accepted by the publish API.
const MAX_PACKAGE: usize = 512 << 20;

/// A package version's coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coordinates {
    pub owner: String,
    pub name: String,
    pub version: String,
}

impl Coordinates {
    /// `<owner>/<name>/<name>-<v>.zip`.
    pub fn storage_path(&self) -> String {
        format!(
            "{}/{}/{}-{}.zip",
            self.owner, self.name, self.name, self.version
        )
    }

    fn document(&self, sha256: &str) -> serde_json::Value {
        json!({
            "package": format!("{}/{}", self.owner, self.name),
            "version": self.version,
            "digest": format!("sha256:{sha256}"),
        })
    }
}

fn segment_ok(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains('\\')
}

/// The coordinates of a stored path `<owner>/<name>/<name>-<v>.zip`.
pub fn from_path(path: &str) -> Option<Coordinates> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let [owner, name, file] = parts.as_slice() else {
        return None;
    };
    let version = file
        .strip_suffix(".zip")?
        .strip_prefix(*name)?
        .strip_prefix('-')?;
    [owner, name, version]
        .iter()
        .all(|s| segment_ok(s))
        .then(|| Coordinates {
            owner: owner.to_string(),
            name: name.to_string(),
            version: version.to_string(),
        })
}

/// A request answered here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Publish(Coordinates),
    Info(Coordinates),
    Download(Coordinates),
    /// The versions of `<owner>/<name>`.
    Versions {
        owner: String,
        name: String,
    },
}

/// The route of `rest` (decoded, below the key).
pub fn route(method: &Method, rest: &str) -> Option<Route> {
    let rest = rest.trim_matches('/').strip_prefix("v1/packages/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    if let [o, n, "versions"] = parts.as_slice() {
        return (matches!(method, &Method::GET | &Method::HEAD) && segment_ok(o) && segment_ok(n))
            .then(|| Route::Versions {
                owner: o.to_string(),
                name: n.to_string(),
            });
    }
    let (owner, name, version, download) = match parts.as_slice() {
        [o, n, "versions", v] => (o, n, v, false),
        [o, n, "versions", v, "download"] => (o, n, v, true),
        _ => return None,
    };
    if ![owner, name, version].iter().all(|s| segment_ok(s)) {
        return None;
    }
    let c = Coordinates {
        owner: owner.to_string(),
        name: name.to_string(),
        version: version.to_string(),
    };
    match (method, download) {
        (&Method::PUT, false) => Some(Route::Publish(c)),
        (&Method::GET | &Method::HEAD, false) => Some(Route::Info(c)),
        (&Method::GET | &Method::HEAD, true) => Some(Route::Download(c)),
        _ => None,
    }
}

/// The agent packages API of a repository; `Err` hands anything else on.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let is_ours = hooks::repo(state, key)
        .await
        .is_some_and(|r| r.package_type == "agentpackages");
    let decoded = urlencoding::decode(rest)
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let route = match route(request.method(), &decoded) {
        Some(r) if is_ours => r,
        _ => return Err(Box::new(request)),
    };
    Ok(match route {
        Route::Download(c) => stored(request, &content_uri(key, &c.storage_path())).await,
        Route::Info(c) => info(request.headers(), key, &c).await,
        Route::Versions { owner, name } => versions(request.headers(), key, &owner, &name).await,
        Route::Publish(c) => publish(key, &c, request).await.unwrap_or_else(|resp| resp),
    })
}

async fn publish(key: &str, c: &Coordinates, request: Request) -> Result<Response, Response> {
    let headers = request.headers().clone();
    let bytes: Bytes = upload_bytes(request, None, MAX_PACKAGE).await?;
    if bytes.is_empty() {
        return Err(ArtifactoryError::bad_request("Empty package").into_response());
    }
    let sha256 = crate::services::artifact_service::ArtifactService::calculate_sha256(&bytes);
    deploy_bytes(&headers, key, &c.storage_path(), bytes).await?;
    Ok((StatusCode::CREATED, axum::Json(c.document(&sha256))).into_response())
}

/// The storage API answer for `path` of `key`, with the caller's
/// credentials: `Ok` the JSON of a success, `Err` the refusal as is.
async fn storage_info(
    headers: &HeaderMap,
    key: &str,
    path: &str,
) -> Result<serde_json::Value, Response> {
    let uri = format!(
        "/artifactory/api/storage{}",
        content_uri(key, path).trim_start_matches("/artifactory")
    );
    let not_found = || ArtifactoryError::not_found("Not Found").into_response();
    let request = crate::compat::formats::lang::sub_request(headers, &Method::GET, &uri)
        .ok_or_else(not_found)?;
    let resp = crate::compat::formats::selfupstream::oneshot(request)
        .await
        .unwrap_or_else(not_found);
    if !resp.status().is_success() {
        return Err(resp);
    }
    let body = crate::compat::formats::lang::body_text(resp).await;
    Ok(serde_json::from_str(&body).unwrap_or_default())
}

fn sha256_of(info: &serde_json::Value) -> String {
    info.pointer("/checksums/sha256")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

/// The publish document of a stored version (from the storage API, with the
/// caller's credentials).
async fn info(headers: &HeaderMap, key: &str, c: &Coordinates) -> Response {
    match storage_info(headers, key, &c.storage_path()).await {
        Ok(v) => axum::Json(c.document(&sha256_of(&v))).into_response(),
        Err(resp) => resp,
    }
}

/// The versions stored in a package folder listing (`children` of the
/// storage API), in listing order.
pub fn listed_versions(owner: &str, name: &str, folder: &serde_json::Value) -> Vec<Coordinates> {
    folder
        .get("children")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .filter(|c| c.get("folder").and_then(|f| f.as_bool()) != Some(true))
        .filter_map(|c| c.get("uri")?.as_str())
        .filter_map(|uri| from_path(&format!("{owner}/{name}/{}", uri.trim_matches('/'))))
        .collect()
}

/// One row of the versions list, from the file's storage info.
pub fn version_entry(c: &Coordinates, file: &serde_json::Value) -> serde_json::Value {
    json!({
        "version": c.version,
        "digest": format!("sha256:{}", sha256_of(file)),
        "published_at": file.get("created").and_then(|v| v.as_str()).unwrap_or_default(),
    })
}

/// `GET .../versions`: every stored version of `<owner>/<name>`.
async fn versions(headers: &HeaderMap, key: &str, owner: &str, name: &str) -> Response {
    let folder = match storage_info(headers, key, &format!("{owner}/{name}")).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let mut rows = Vec::new();
    for c in listed_versions(owner, name, &folder) {
        if let Ok(file) = storage_info(headers, key, &c.storage_path()).await {
            rows.push(version_entry(&c, &file));
        }
    }
    if rows.is_empty() {
        return ArtifactoryError::not_found("Not Found").into_response();
    }
    axum::Json(json!({ "versions": rows })).into_response()
}

/// The refusal of a path deploy outside the package layout.
pub fn layout_refusal(path: &str) -> Option<String> {
    from_path(path).is_none().then(|| {
        format!(
            "Invalid path structure: '{}'. Expected <owner>/<name>/<name>-<version>.zip",
            path.trim_matches('/')
        )
    })
}

/// Hooks of `agentpackages` repositories.
pub struct AgentPackagesHooks;

#[async_trait]
impl FormatHooks for AgentPackagesHooks {
    async fn before_deploy(&self, _state: &SharedState, deploy: Deploy<'_>) -> Option<Response> {
        layout_refusal(deploy.path)
            .map(|message| ArtifactoryError::bad_request(message).into_response())
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn c(o: &str, n: &str, v: &str) -> Coordinates {
        Coordinates {
            owner: o.into(),
            name: n.into(),
            version: v.into(),
        }
    }

    #[test]
    fn storage_layout() {
        let pkg = c("fcown", "fcpkg", "1.0.0");
        assert_eq!(pkg.storage_path(), "fcown/fcpkg/fcpkg-1.0.0.zip");
        assert_eq!(from_path("fcown/fcpkg/fcpkg-1.0.0.zip"), Some(pkg.clone()));
        assert_eq!(
            from_path("/fcown/fcpkg/fcpkg-1.2.0.zip").unwrap().version,
            "1.2.0"
        );
        assert_eq!(from_path("fcown/fcpkg/sub/fcpkg-1.1.0.zip"), None);
        assert_eq!(from_path("fcown/fcpkg/other-1.0.0.zip"), None);
        assert_eq!(from_path("fcown/fcpkg/fcpkg-.zip"), None);
        assert_eq!(from_path("fcown/fcpkg/fcpkg-1.0.0.tgz"), None);
        assert!(layout_refusal("fcown/fcpkg/sub/fcpkg-1.1.0.zip")
            .unwrap()
            .starts_with("Invalid path structure"));
        assert!(layout_refusal("fcown/fcpkg/fcpkg-1.2.0.zip").is_none());
        assert_eq!(
            pkg.document("ab"),
            json!({"package": "fcown/fcpkg", "version": "1.0.0", "digest": "sha256:ab"})
        );
    }

    #[test]
    fn versions_list_from_the_folder_listing() {
        let folder = json!({"children": [
            {"uri": "/n-1.0.0.zip", "folder": false},
            {"uri": "/sub", "folder": true},
            {"uri": "/other-1.0.0.zip", "folder": false},
            {"uri": "/n-2.0.0.zip", "folder": false},
        ]});
        let listed = listed_versions("o", "n", &folder);
        assert_eq!(listed, vec![c("o", "n", "1.0.0"), c("o", "n", "2.0.0")]);
        assert!(listed_versions("o", "n", &json!({})).is_empty());
        let file = json!({"created": "2026-12-08T06:10:13.000Z", "checksums": {"sha256": "ab"}});
        assert_eq!(
            version_entry(&listed[0], &file),
            json!({"version": "1.0.0", "digest": "sha256:ab", "published_at": "2026-12-08T06:10:13.000Z"})
        );
    }

    #[test]
    fn routes() {
        let pkg = c("o", "n", "1.0.0");
        assert_eq!(
            route(&Method::PUT, "v1/packages/o/n/versions/1.0.0"),
            Some(Route::Publish(pkg.clone()))
        );
        assert_eq!(
            route(&Method::GET, "/v1/packages/o/n/versions/1.0.0/download"),
            Some(Route::Download(pkg.clone()))
        );
        assert_eq!(
            route(&Method::HEAD, "v1/packages/o/n/versions/1.0.0"),
            Some(Route::Info(pkg))
        );
        assert_eq!(
            route(&Method::PUT, "v1/packages/o/n/versions/1.0.0/download"),
            None
        );
        assert_eq!(route(&Method::GET, "v1/packages/o/n"), None);
        assert_eq!(
            route(&Method::GET, "v1/packages/o/n/versions/"),
            Some(Route::Versions {
                owner: "o".into(),
                name: "n".into()
            })
        );
        assert_eq!(route(&Method::PUT, "v1/packages/o/n/versions"), None);
        assert_eq!(route(&Method::GET, "v1/packages/../n/versions"), None);
        assert_eq!(route(&Method::PUT, "v1/packages/o/../versions/1"), None);
        assert_eq!(route(&Method::DELETE, "v1/packages/o/n/versions/1"), None);
    }
}
