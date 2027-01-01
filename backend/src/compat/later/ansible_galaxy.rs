//! Ansible Galaxy remote: legacy roles (REQ-LATER-MISC-043).
//!
//! A remote `ansible` repository under `$AF/api/ansible/<r>/` proxies the
//! Galaxy v1 role API next to the v3 collection API the native handler
//! serves:
//!
//! - `api/` advertises both `v1/` and `v3/`;
//! - `api/v1/...` is forwarded to `<upstream>/api/v1/...` and every
//!   `download_url` in the answer is rewritten into the repository:
//!   `$AF/api/ansible/<r>/roles/downloads/<id>/<scheme>/<host>/<path>`;
//! - that download route (also under `transitive/`) fetches the role
//!   tarball from the Git host; it needs an authenticated caller (the
//!   absolute `download_url` carries no credentials, so anonymous is `401`).
//!   The caller is resolved from the headers ([`authz::permit`]): the
//!   format dispatch runs without the compat principal extension.
//!
//! Hooked from `compat/formats/cloud/ansible.rs::serve` (hook H17).

use axum::extract::Request;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::{unauthorized, AUTH_REQUIRED};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::urls::Bases;
use crate::compat::formats::{authz, hooks};
use crate::services::http_client::{proxy_client, read_body_capped};

/// Largest v1 API document passed through.
const MAX_API_DOC: usize = 16 << 20;

/// Largest role archive fetched.
const MAX_ROLE_ARCHIVE: usize = 256 << 20;

/// Git hosts a role archive may be fetched from (besides the upstream).
const GIT_HOSTS: &[&str] = &[
    "github.com",
    "codeload.github.com",
    "gitlab.com",
    "bitbucket.org",
];

/// What a request below `api/ansible/<r>/` asks of the legacy role layer.
#[derive(Debug, PartialEq, Eq)]
pub enum Route<'a> {
    /// `api` / `api/`: version discovery.
    Discovery,
    /// `api/v1/...`: forwarded to the upstream.
    V1(&'a str),
    /// `[transitive/]roles/downloads/<id>/<scheme>/<host/path>`.
    Download { url: String, host: &'a str },
}

/// Classify `rest` (below `api/ansible/<r>/`, no leading slash).
pub fn route(rest: &str) -> Option<Route<'_>> {
    if rest == "api" || rest == "api/" {
        return Some(Route::Discovery);
    }
    if rest.starts_with("api/v1/") || rest == "api/v1" {
        return Some(Route::V1(rest));
    }
    let rest = rest.strip_prefix("transitive/").unwrap_or(rest);
    let after = rest.strip_prefix("roles/downloads/")?;
    let (id, after) = after.split_once('/')?;
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let (scheme, target) = after.split_once('/')?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = target.split('/').next().filter(|h| !h.is_empty())?;
    if target.len() == host.len() || target.contains("..") {
        return None;
    }
    Some(Route::Download {
        url: format!("{scheme}://{target}"),
        host,
    })
}

/// The discovery document of a Galaxy remote: v1 roles and v3 collections.
pub fn discovery() -> Value {
    json!({
        "description": "GALAXY REST API",
        "current_version": "v1",
        "available_versions": {"v1": "v1/", "v3": "v3/"},
    })
}

/// The repository route serving the archive at `url` for role `role`.
pub fn download_url(base: &str, role: &str, url: &str) -> Option<String> {
    let (scheme, target) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") || target.is_empty() {
        return None;
    }
    Some(format!("{base}/roles/downloads/{role}/{scheme}/{target}"))
}

/// The role id of a `api/v1/roles/<id>/...` path.
pub fn path_role(rest: &str) -> Option<&str> {
    let id = rest.strip_prefix("api/v1/roles/")?.split('/').next()?;
    (!id.is_empty() && id.chars().all(|c| c.is_ascii_digit())).then_some(id)
}

/// Rewrite every `download_url` in `doc` into the repository (`base` is
/// `$AF/api/ansible/<r>`) and the upstream's absolute paging links onto
/// `base`. A role object (numeric `id` with `github_user`) names the role
/// for the URLs below it; else `role` (from the request path) does.
pub fn rewrite(doc: &mut Value, base: &str, upstream: &str, role: Option<&str>) {
    match doc {
        Value::Object(map) => {
            let own = map
                .get("github_user")
                .and(map.get("id"))
                .and_then(Value::as_u64)
                .map(|n| n.to_string());
            let role = own.as_deref().or(role);
            for (k, v) in map.iter_mut() {
                match (k.as_str(), &v) {
                    ("download_url", Value::String(s)) => {
                        if let Some(u) = role.and_then(|r| download_url(base, r, s)) {
                            *v = Value::String(u);
                        }
                    }
                    ("next" | "previous", Value::String(s)) => {
                        let up = upstream.trim_end_matches('/');
                        if let Some(tail) = s.strip_prefix(up) {
                            *v = Value::String(format!("{base}{tail}"));
                        }
                    }
                    _ => rewrite(v, base, upstream, role),
                }
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|v| rewrite(v, base, upstream, role)),
        _ => {}
    }
}

/// Whether a role archive may be fetched from `host`.
pub fn fetchable_host(host: &str, upstream: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let up_host = upstream
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(upstream)
        .split('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    GIT_HOSTS.contains(&host.as_str()) || (!up_host.is_empty() && host == up_host)
}

fn upstream_error(status: StatusCode, message: &str) -> Response {
    ArtifactoryError::new(status, message).into_response()
}

/// Serve the legacy role layer of a remote ansible repository; `Err` hands
/// the request back to the collection layer.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return Err(Box::new(request));
    }
    let Some(route) = route(rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "ansible" && r.rclass == "remote")
    else {
        return Err(Box::new(request));
    };
    let upstream: Option<String> =
        arsenal_store::query_scalar("SELECT upstream_url FROM repositories WHERE id = $1")
            .bind(repo.id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .flatten();
    let Some(upstream) = upstream.filter(|u| !u.is_empty()) else {
        return Err(Box::new(request));
    };
    let bases = Bases::of_request(request.headers(), request.uri());
    let base = format!("{}/api/ansible/{}", bases.af, repo.key);
    Ok(match route {
        Route::Discovery => axum::Json(discovery()).into_response(),
        Route::V1(path) => {
            let query = request.uri().query().map(|q| format!("?{q}"));
            forward_v1(&upstream, &base, path, query.as_deref().unwrap_or("")).await
        }
        Route::Download { url, host } => {
            let not_found = || ArtifactoryError::not_found("Not Found").into_response();
            let permitted =
                authz::permit(request.headers(), &repo.key, "read", "", not_found).await;
            match permitted {
                Ok(p) if p.user_id.is_some() => {}
                Ok(_) => return Ok(unauthorized(request.uri().path(), AUTH_REQUIRED)),
                Err(resp) => return Ok(resp),
            }
            if !fetchable_host(host, &upstream) {
                return Ok(ArtifactoryError::not_found("Not Found").into_response());
            }
            fetch_archive(&url).await
        }
    })
}

async fn forward_v1(upstream: &str, base: &str, path: &str, query: &str) -> Response {
    let url = format!("{}/{path}{query}", upstream.trim_end_matches('/'));
    let sent = proxy_client()
        .get(&url)
        .header(header::ACCEPT, "application/json")
        .send()
        .await;
    let resp = match sent {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(%url, error = %e, "ansible v1 upstream unreachable");
            return upstream_error(StatusCode::BAD_GATEWAY, "Failed to reach the remote");
        }
    };
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let body = match read_body_capped(resp, MAX_API_DOC).await {
        Ok(b) => b,
        Err(_) => return upstream_error(StatusCode::BAD_GATEWAY, "Remote answer too large"),
    };
    match serde_json::from_slice::<Value>(&body) {
        Ok(mut doc) => {
            rewrite(&mut doc, base, upstream, path_role(path));
            (status, axum::Json(doc)).into_response()
        }
        Err(_) => (status, body).into_response(),
    }
}

async fn fetch_archive(url: &str) -> Response {
    let resp = match proxy_client().get(url).send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(%url, error = %e, "ansible role archive unreachable");
            return upstream_error(StatusCode::BAD_GATEWAY, "Failed to reach the remote");
        }
    };
    if !resp.status().is_success() {
        let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::NOT_FOUND);
        return upstream_error(status, "Failed to retrieve the role archive");
    }
    match read_body_capped(resp, MAX_ROLE_ARCHIVE).await {
        Ok(bytes) => (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/x-gzip"),
            )],
            bytes,
        )
            .into_response(),
        Err(_) => upstream_error(StatusCode::BAD_GATEWAY, "Role archive too large"),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const B: &str = "http://h/artifactory/api/ansible/r";

    #[test]
    fn routes_are_classified() {
        assert_eq!(route("api/"), Some(Route::Discovery));
        assert_eq!(route("api"), Some(Route::Discovery));
        assert_eq!(route("api/v1/roles/"), Some(Route::V1("api/v1/roles/")));
        assert_eq!(route("api/v3/collections/"), None);
        let want = Some(Route::Download {
            url: "https://github.com/u/r/archive/1.0.tar.gz".into(),
            host: "github.com",
        });
        assert_eq!(
            route("roles/downloads/7/https/github.com/u/r/archive/1.0.tar.gz"),
            want
        );
        assert_eq!(
            route("transitive/roles/downloads/7/https/github.com/u/r/archive/1.0.tar.gz"),
            want
        );
        assert_eq!(route("roles/downloads/7/ftp/github.com/x"), None);
        assert_eq!(route("roles/downloads/7/https/github.com"), None);
        assert_eq!(route("roles/downloads/7/https/github.com/../x"), None);
        assert_eq!(route("roles/downloads//https/github.com/x"), None);
    }

    #[test]
    fn discovery_lists_v1_and_v3() {
        let d = discovery();
        assert_eq!(d["available_versions"]["v1"], "v1/");
        assert_eq!(d["available_versions"]["v3"], "v3/");
    }

    #[test]
    fn version_urls_point_into_the_repository() {
        let mut doc = json!({
            "count": 1,
            "next": "https://galaxy.ansible.com/api/v1/roles/7/versions/?page=2",
            "results": [{"id": "uuid", "download_url": "https://github.com/u/r/archive/1.0.tar.gz"}]
        });
        rewrite(
            &mut doc,
            B,
            "https://galaxy.ansible.com/",
            path_role("api/v1/roles/7/versions/"),
        );
        assert_eq!(
            doc["results"][0]["download_url"],
            format!("{B}/roles/downloads/7/https/github.com/u/r/archive/1.0.tar.gz")
        );
        assert_eq!(doc["next"], format!("{B}/api/v1/roles/7/versions/?page=2"));
    }

    #[test]
    fn role_objects_name_their_own_downloads() {
        let mut doc = json!({"results": [{
            "id": 42, "github_user": "u",
            "summary_fields": {"versions": [{"download_url": "https://github.com/u/r/archive/2.tar.gz"}]}
        }]});
        rewrite(&mut doc, B, "https://galaxy.ansible.com", None);
        assert_eq!(
            doc["results"][0]["summary_fields"]["versions"][0]["download_url"],
            format!("{B}/roles/downloads/42/https/github.com/u/r/archive/2.tar.gz")
        );
        // Without a role id the URL is left alone.
        let mut lone = json!({"download_url": "https://github.com/x.tar.gz"});
        rewrite(&mut lone, B, "https://galaxy.ansible.com", None);
        assert_eq!(lone["download_url"], "https://github.com/x.tar.gz");
    }

    #[test]
    fn path_role_is_numeric() {
        assert_eq!(path_role("api/v1/roles/10923/versions/"), Some("10923"));
        assert_eq!(path_role("api/v1/roles/?owner__username=u"), None);
        assert_eq!(path_role("api/v1/roles/abc/"), None);
    }

    #[test]
    fn archives_come_from_git_hosts_or_the_upstream() {
        let up = "https://galaxy.ansible.com";
        assert!(fetchable_host("github.com", up));
        assert!(fetchable_host("GitHub.com", up));
        assert!(fetchable_host("galaxy.ansible.com", up));
        assert!(!fetchable_host("169.254.169.254", up));
        assert!(!fetchable_host("internal.example", up));
        assert!(!download_url(B, "1", "file:///etc/passwd").is_some());
    }
}
