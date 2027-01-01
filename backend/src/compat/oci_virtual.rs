//! Container pushes through a virtual repository (REQ-OCI-041).
//!
//! Artifactory stores an image pushed to `<host>/<virtual>/<name>:<tag>` in
//! the virtual's `defaultDeploymentRepo`. The fork's registry refuses every
//! push into a virtual (`405 UNSUPPORTED`), so [`virtual_push_layer`] rewrites
//! the push requests of a virtual that has a deployment target onto that
//! target before the registry sees them. Everything else about the push
//! (authentication, the write permission check on the target, upload
//! sessions, the `Location` headers that then name the target) is the native
//! registry's. A virtual without a deployment target keeps the native
//! refusal.
//!
//! Reads through a virtual (REQ-OCI-040) are the native virtual resolution.

use axum::{
    extract::{Request, State},
    http::{Method, Uri},
    middleware::Next,
    response::Response,
};

use super::oci::RegistryRoot;
use crate::api::SharedState;

/// Whether `method` on the repository-relative registry path `rest`
/// (`<image>/blobs/uploads/...` or `<image>/manifests/<ref>`) writes content.
pub fn is_push(method: &Method, rest: &str) -> bool {
    if !matches!(*method, Method::POST | Method::PUT | Method::PATCH) {
        return false;
    }
    let rest = rest.trim_start_matches('/');
    let image_then = |marker: &str| {
        rest.find(marker)
            .is_some_and(|i| i > 0 && !rest[..i].is_empty())
    };
    image_then("/blobs/uploads") || image_then("/manifests/")
}

/// The repository key and the repository-relative rest of a `/v2` push path,
/// `None` for anything that is not a push.
fn push_target<'a>(method: &Method, path: &'a str) -> Option<(&'a str, &'a str)> {
    let (key, rest) = path.strip_prefix("/v2/")?.split_once('/')?;
    (!key.is_empty() && !key.starts_with('_') && is_push(method, rest)).then_some((key, rest))
}

/// `uri` with its path's repository key replaced by `key`; the query stays.
fn retarget(uri: &Uri, key: &str, rest: &str) -> Option<Uri> {
    let path = format!("/v2/{key}/{rest}");
    let pq = match uri.query() {
        Some(q) => format!("{path}?{q}"),
        None => path,
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(pq.parse().ok()?);
    Uri::from_parts(parts).ok()
}

/// [`push_target`] when the native `/v2` root speaks Artifactory; with the
/// switch off a native push into a virtual keeps the native refusal (the
/// `/artifactory/api/docker/<key>/v2` alias retargets in `content`).
fn root_push_target<'a>(
    root: RegistryRoot,
    method: &Method,
    path: &'a str,
) -> Option<(&'a str, &'a str)> {
    root.0.then(|| push_target(method, path)).flatten()
}

/// State of [`virtual_push_layer`].
#[derive(Clone)]
pub struct VirtualPush {
    pub state: SharedState,
    pub root: RegistryRoot,
}

/// Request layer on the registry: with [`RegistryRoot`] on, a push into a
/// virtual with a `defaultDeploymentRepo` is a push into that repository.
pub async fn virtual_push_layer(
    State(VirtualPush { state, root }): State<VirtualPush>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Some((key, rest)) = root_push_target(root, request.method(), request.uri().path()) {
        let key = urlencoding::decode(key)
            .map(|k| k.into_owned())
            .unwrap_or_else(|_| key.to_string());
        if let Some(target) = super::content::virtual_deploy_target(&state, &key).await {
            let target = urlencoding::encode(&target).into_owned();
            let rest = rest.to_string();
            if let Some(uri) = retarget(request.uri(), &target, &rest) {
                *request.uri_mut() = uri;
            }
        }
    }
    next.run(request).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pushes_are_uploads_and_manifest_writes() {
        for (m, p) in [
            (Method::POST, "app/blobs/uploads/"),
            (Method::PATCH, "team/app/blobs/uploads/0191"),
            (Method::PUT, "app/blobs/uploads/0191?digest=sha256:aa"),
            (Method::PUT, "app/manifests/1"),
        ] {
            assert!(is_push(&m, p), "{m} {p}");
        }
        for (m, p) in [
            (Method::GET, "app/manifests/1"),
            (Method::HEAD, "app/blobs/sha256:aa"),
            (Method::DELETE, "app/manifests/1"),
            (Method::PUT, "manifests/1"),
            (Method::POST, "/blobs/uploads/"),
            (Method::PUT, "app/tags/list"),
        ] {
            assert!(!is_push(&m, p), "{m} {p}");
        }
    }

    #[test]
    fn push_target_splits_the_key() {
        assert_eq!(
            push_target(&Method::POST, "/v2/virt/app/blobs/uploads/"),
            Some(("virt", "app/blobs/uploads/"))
        );
        assert_eq!(
            push_target(&Method::PUT, "/v2/virt/team/app/manifests/7"),
            Some(("virt", "team/app/manifests/7"))
        );
        assert_eq!(push_target(&Method::GET, "/v2/virt/app/manifests/7"), None);
        assert_eq!(push_target(&Method::POST, "/v2/token"), None);
        assert_eq!(push_target(&Method::GET, "/v2/_catalog"), None);
        assert_eq!(push_target(&Method::PUT, "/artifactory/api/x"), None);
    }

    #[test]
    fn native_pushes_are_retargeted_only_when_the_root_speaks_artifactory() {
        let native = RegistryRoot(false);
        let compat = RegistryRoot(true);
        let path = "/v2/virt/app/blobs/uploads/";
        assert_eq!(root_push_target(native, &Method::POST, path), None);
        assert_eq!(
            root_push_target(compat, &Method::POST, path),
            Some(("virt", "app/blobs/uploads/"))
        );
        assert_eq!(
            root_push_target(native, &Method::PUT, "/v2/virt/app/manifests/1"),
            None
        );
    }

    #[test]
    fn retarget_keeps_the_query() {
        let uri: Uri = "/v2/virt/app/blobs/uploads/?digest=sha256:aa"
            .parse()
            .unwrap();
        let out = retarget(&uri, "loc", "app/blobs/uploads/").unwrap();
        assert_eq!(
            out.to_string(),
            "/v2/loc/app/blobs/uploads/?digest=sha256:aa"
        );
        let uri: Uri = "/v2/virt/app/manifests/1".parse().unwrap();
        let out = retarget(&uri, "loc", "app/manifests/1").unwrap();
        assert_eq!(out.to_string(), "/v2/loc/app/manifests/1");
    }
}
