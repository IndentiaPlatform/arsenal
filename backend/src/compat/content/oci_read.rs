//! Downloads from the Artifactory layout of a container repository
//! (REQ-JF-CLI-018).
//!
//! `GET /artifactory/<repo>/<image>/<tag>/manifest.json` (and the
//! `sha256__<hex>` config/layer files) is how `jf rt podman-push`,
//! `jf rt build-docker-create` and `jf rt podman-pull --build-name` read an
//! image after finding it by AQL. The files exist only in the synthetic tree
//! of [`crate::compat::oci_storage`]; this module streams the registry object
//! behind each one. Any other path falls through to the native route.
//!
//! Hook: one call to [`serve`] in `content::content`, after the read grant.
//! The read itself goes through the native `/v2` route, so its gates apply.

use axum::{
    body::Body,
    http::{header, request::Parts, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use uuid::Uuid;

use super::deploy::Item;
use super::rewrite::RepoKind;
use crate::api::handlers::oci_v2::manifest_storage_key;
use crate::api::SharedState;
use crate::compat::oci_storage;

/// The storage key of the registry object behind a synthetic file: the
/// manifest itself for `manifest.json`/`list.manifest.json`, the blob
/// otherwise (`None`: the blob key has to be looked up).
pub fn manifest_key(item: &Item) -> Option<String> {
    let name = item.path.rsplit('/').next().unwrap_or_default();
    (name == oci_storage::MANIFEST_FILE || name == oci_storage::LIST_MANIFEST_FILE)
        .then(|| manifest_storage_key(&format!("sha256:{}", item.sha256)))
}

/// The response headers of a synthetic file.
pub fn headers(item: &Item) -> Vec<(header::HeaderName, String)> {
    let mut out = vec![
        (header::CONTENT_TYPE, item.mime_type.clone()),
        (header::CONTENT_LENGTH, item.size.max(0).to_string()),
        (
            header::ETAG,
            item.sha1.clone().unwrap_or_else(|| item.sha256.clone()),
        ),
        (
            header::HeaderName::from_static("x-checksum-sha256"),
            item.sha256.clone(),
        ),
    ];
    if let Some(s) = &item.sha1 {
        out.push((
            header::HeaderName::from_static("x-checksum-sha1"),
            s.clone(),
        ));
    }
    if let Some(m) = &item.md5 {
        out.push((header::HeaderName::from_static("x-checksum-md5"), m.clone()));
    }
    out
}

/// The image of a synthetic file path `<image>/<tag>/<file>` (`None` when
/// the path has fewer than three segments).
pub fn image_of(path: &str) -> Option<&str> {
    let (folder, _) = path.rsplit_once('/')?;
    let (image, _) = folder.rsplit_once('/')?;
    (!image.is_empty()).then_some(image)
}

/// `Bearer <token>` for a caller whose only credential is the web-UI session
/// cookie (see [`crate::api::middleware::auth::session_cookie_bearer`]).
fn session_bearer(parts: &Parts) -> Option<String> {
    crate::api::middleware::auth::session_cookie_bearer(&parts.headers)
        .map(|t| format!("Bearer {t}"))
}

/// A `GET`/`HEAD` of a synthetic file of container repository `key`, or
/// `None` when `repo` is not a container repository or `path` is not such a
/// file (the native route answers).
///
/// The bytes are read through the native `/v2` manifest or blob route with
/// the caller's credential, so the native visibility, permission, token
/// scope, scan-verdict and quarantine gates decide the read exactly as for
/// a registry pull (review 2026-12-06, finding 1: streaming the object from
/// storage here skipped all of them). Only the synthetic file's headers are
/// added to a successful answer.
pub async fn serve(
    state: &SharedState,
    native: &Router,
    parts: &Parts,
    repo: Option<&RepoKind>,
    key: &str,
    path: &str,
) -> Option<Response> {
    let method = &parts.method;
    if method != Method::GET && method != Method::HEAD {
        return None;
    }
    if !repo.is_some_and(|r| oci_storage::is_container_format(&r.format)) {
        return None;
    }
    let path = path.trim_matches('/');
    let image = image_of(path)?;
    let repo_id: Uuid = arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
        .bind(key)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()?;
    let item = oci_storage::files(state, repo_id, path)
        .await
        .remove(path)?;
    let digest = format!("sha256:{}", item.sha256);
    let (kind, mut extra) = if manifest_key(&item).is_some() {
        ("manifests", vec![(header::ACCEPT, item.mime_type.as_str())])
    } else {
        ("blobs", Vec::new())
    };
    // The /v2 route reads header credentials only; a web-UI session reads
    // as itself (the cookie's access token as Bearer), never anonymously.
    let bearer = session_bearer(parts);
    if let Some(b) = &bearer {
        extra.push((header::AUTHORIZATION, b.as_str()));
    }
    let url = super::oci_admin::v2_url(key, image, kind, &digest);
    let native_resp =
        super::oci_admin::call(native, parts, method.clone(), &url, &extra, Body::empty()).await;
    if native_resp.status() != StatusCode::OK {
        return Some(super::translate(method, native_resp).await);
    }
    let mut response = if method == Method::HEAD {
        StatusCode::OK.into_response()
    } else {
        Body::new(native_resp.into_body()).into_response()
    };
    for (name, value) in headers(&item) {
        if let Ok(v) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(name, v);
        }
    }
    Some(response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, sha1: Option<&str>) -> Item {
        Item {
            path: path.into(),
            size: 12,
            sha1: sha1.map(str::to_string),
            md5: None,
            sha256: "abc".into(),
            mime_type: "application/vnd.oci.image.manifest.v1+json".into(),
            created: chrono::Utc::now(),
            created_by: None,
        }
    }

    #[test]
    fn a_web_session_reads_the_registry_as_itself() {
        let req = |cookie: &str, auth: Option<&str>| {
            let mut b = axum::http::Request::builder().header(header::COOKIE, cookie);
            if let Some(a) = auth {
                b = b.header(header::AUTHORIZATION, a);
            }
            b.body(()).unwrap().into_parts().0
        };
        assert_eq!(
            session_bearer(&req("ak_access_token=jwt1", None)).as_deref(),
            Some("Bearer jwt1")
        );
        assert_eq!(
            session_bearer(&req("ak_access_token=jwt1", Some("Basic dTpw"))),
            None
        );
        assert_eq!(session_bearer(&req("theme=dark", None)), None);
    }

    #[test]
    fn the_image_is_the_path_above_the_tag_folder() {
        assert_eq!(image_of("img/1/manifest.json"), Some("img"));
        assert_eq!(image_of("a/b/img/1/sha256__abc"), Some("a/b/img"));
        assert_eq!(image_of("1/manifest.json"), None);
        assert_eq!(image_of("manifest.json"), None);
        assert_eq!(image_of("/1/manifest.json"), None);
    }

    #[test]
    fn manifest_files_map_to_the_manifest_object() {
        let m = item("img/1/manifest.json", None);
        assert_eq!(manifest_key(&m), Some(manifest_storage_key("sha256:abc")));
        let l = item("img/1/list.manifest.json", None);
        assert!(manifest_key(&l).is_some());
        assert_eq!(manifest_key(&item("img/1/sha256__abc", None)), None);
    }

    #[test]
    fn headers_carry_type_length_and_checksums() {
        let h = headers(&item("img/1/manifest.json", Some("s1")));
        let get = |n: &str| {
            h.iter()
                .find(|(k, _)| k.as_str() == n)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("content-length"), Some("12"));
        assert_eq!(get("etag"), Some("s1"));
        assert_eq!(get("x-checksum-sha256"), Some("abc"));
        assert_eq!(get("x-checksum-sha1"), Some("s1"));
        assert_eq!(get("x-checksum-md5"), None);
        let blob = headers(&item("img/1/sha256__abc", None));
        assert!(blob.iter().any(|(k, v)| k.as_str() == "etag" && v == "abc"));
    }
}
