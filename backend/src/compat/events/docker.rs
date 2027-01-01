//! `docker` events (REQ-INTEGRATIONS-039):
//! - `pushed` after a manifest `PUT` by tag through the registry API
//!   (`/v2/<key>/<image>/manifests/<tag>` or
//!   `/artifactory/api/docker/<key>/v2/<image>/manifests/<tag>`), raised by
//!   [`push_layer`] on the `201`;
//! - `promoted` after `POST api/docker/<key>/v2/promote` ([`promoted`]),
//!   about the source image and tag plus `target_repo`/`target_tag`;
//! - `deleted` per tag a folder delete removed ([`deleted`]).
//!
//! `data` is `{image_name, image_type, name, path, platforms, repo_key,
//! sha256, size, tag}` plus `user_context`, `path` being the Artifactory view
//! of the tag folder (`<image>/<tag>/manifest.json`, see
//! [`crate::compat::oci_storage`]). `platforms` lists the `{architecture,
//! os}` of an index's children and is `[]` for a single manifest.
//!
//! A push by digest raises nothing: it is a child of an index (or an
//! untagged push), the tag push that follows reports the image.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{request::Parts, Method, StatusCode},
    middleware::Next,
    response::Response,
};
use serde_json::{json, Value};
use sha2::Digest as _;
use uuid::Uuid;

use super::artifact::user_context;
use super::build::origin;
use super::{emit, CompatEvent, UserContext};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::oci_storage::{self, TagRow};

/// Largest manifest body the push layer reads to derive size and platforms.
const MANIFEST_CAP: usize = 4 * 1024 * 1024;

/// The image an event is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef<'a> {
    pub repo: &'a str,
    pub image: &'a str,
    pub tag: &'a str,
}

/// The `{architecture, os}` of every child of an image index, `[]` for an
/// image manifest (or a body that is not JSON).
pub fn platforms(body: &[u8]) -> Value {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let list: Vec<Value> = v
        .get("manifests")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("platform"))
        .map(|p| {
            json!({
                "architecture": p.get("architecture").and_then(Value::as_str).unwrap_or(""),
                "os": p.get("os").and_then(Value::as_str).unwrap_or(""),
            })
        })
        .collect();
    Value::Array(list)
}

/// `data` of a docker event about `image`, whose manifest (of media type
/// `content_type`) has digest `digest` and `size` bytes.
pub fn docker_data(
    image: &ImageRef<'_>,
    content_type: &str,
    digest: &str,
    size: i64,
    platforms: Value,
) -> Value {
    let name = oci_storage::manifest_file(content_type);
    json!({
        "image_name": image.image,
        "image_type": "docker",
        "name": name,
        "path": format!("{}/{}/{name}", image.image, image.tag),
        "platforms": platforms,
        "repo_key": image.repo,
        "sha256": digest.strip_prefix("sha256:").unwrap_or(digest),
        "size": size,
        "tag": image.tag,
    })
}

/// `(repo key, image, reference)` of a registry manifest path.
pub fn manifest_target(path: &str) -> Option<(&str, &str, &str)> {
    let rest = match path.strip_prefix("/artifactory/api/docker/") {
        Some(r) => {
            let (key, rest) = r.split_once('/')?;
            let rest = rest.strip_prefix("v2/")?;
            return split_image(rest).map(|(i, r)| (key, i, r));
        }
        None => path.strip_prefix("/v2/")?,
    };
    let (key, rest) = rest.split_once('/')?;
    split_image(rest).map(|(i, r)| (key, i, r))
}

fn split_image(rest: &str) -> Option<(&str, &str)> {
    let (image, reference) = rest.rsplit_once("/manifests/")?;
    if image.is_empty() || reference.is_empty() || reference.contains('/') {
        return None;
    }
    Some((image, reference))
}

/// Whether a manifest reference is a tag (not `sha256:<hex>`).
pub fn is_tag(reference: &str) -> bool {
    !reference.contains(':')
}

async fn raise(
    state: &SharedState,
    origin: &str,
    event_type: &str,
    repo: &str,
    data: Value,
    actor: Option<UserContext>,
) {
    let mut ev = CompatEvent::new("docker", event_type, data)
        .repo(repo)
        .origin(origin);
    if let Some(actor) = actor {
        ev = ev.actor(actor);
    }
    emit(state, ev).await;
}

/// Who pushed the tag: the uploader of the registry's artifact row (the
/// layer runs outside the handler that authenticated the push).
async fn pusher(state: &SharedState, key: &str, image: &str, tag: &str) -> Option<UserContext> {
    let name: Option<String> = arsenal_store::query_scalar(
        "SELECT u.username FROM artifacts a \
           JOIN repositories r ON r.id = a.repository_id \
           JOIN users u ON u.id = a.uploaded_by \
          WHERE r.key = $1 AND a.path = $2 AND NOT a.is_deleted \
          ORDER BY a.updated_at DESC LIMIT 1",
    )
    .bind(key)
    .bind(format!("v2/{image}/manifests/{tag}"))
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    user_context(None, name.as_deref())
}

/// Response layer of the registry routes: `docker.pushed` after a manifest
/// `PUT` by tag answered `201`. Costs one indexed query per manifest push
/// while nobody subscribes, nothing on any other request.
pub async fn push_layer(
    State(state): State<SharedState>,
    request: Request,
    next: Next,
) -> Response {
    if request.method() != Method::PUT {
        return next.run(request).await;
    }
    let path = request.uri().path().to_string();
    let Some((key, image, tag)) = manifest_target(&path).filter(|(_, _, r)| is_tag(r)) else {
        return next.run(request).await;
    };
    if !super::emit::wanted(&state.db, "docker", "pushed").await {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Some(bytes) = crate::compat::oci::capped_body(body, MANIFEST_CAP).await else {
        // Too large for a manifest: let the registry refuse it.
        return next
            .run(Request::from_parts(parts, Body::from(Vec::<u8>::new())))
            .await;
    };
    let origin = origin(&parts.headers, &parts.uri);
    let content_type = parts
        .headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let response = next
        .run(Request::from_parts(parts, Body::from(bytes.clone())))
        .await;
    if response.status() != StatusCode::CREATED {
        return response;
    }
    let digest = response
        .headers()
        .get("Docker-Content-Digest")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| format!("sha256:{}", hex::encode(sha2::Sha256::digest(&bytes))));
    let image_ref = ImageRef {
        repo: key,
        image,
        tag,
    };
    let data = docker_data(
        &image_ref,
        &content_type,
        &digest,
        bytes.len() as i64,
        platforms(&bytes),
    );
    let actor = pusher(&state, key, image, tag).await;
    raise(&state, &origin, "pushed", key, data, actor).await;
    response
}

/// `docker.promoted` of `src` promoted to `target_repo`/`target_tag`;
/// `manifest` is the promoted root manifest and its media type.
pub async fn promoted(
    state: &SharedState,
    parts: &Parts,
    src: &ImageRef<'_>,
    target_repo: &str,
    target_tag: &str,
    manifest: (&[u8], &str),
) {
    if !super::emit::wanted(&state.db, "docker", "promoted").await {
        return;
    }
    let (body, content_type) = manifest;
    let digest = format!("sha256:{}", hex::encode(sha2::Sha256::digest(body)));
    let mut data = docker_data(
        src,
        content_type,
        &digest,
        body.len() as i64,
        platforms(body),
    );
    data["target_repo"] = json!(target_repo);
    data["target_tag"] = json!(target_tag);
    let actor = user_context(parts.extensions.get::<AuthExtension>(), None);
    let origin = origin(&parts.headers, &parts.uri);
    raise(state, &origin, "promoted", src.repo, data, actor).await;
}

/// `docker.deleted` per tag of `rows` (deleted from repository `repo` =
/// `key`).
pub async fn deleted(
    state: &SharedState,
    parts: &Parts,
    caller: Option<&AuthExtension>,
    key: &str,
    repo: Uuid,
    rows: &[TagRow],
) {
    if rows.is_empty() || !super::emit::wanted(&state.db, "docker", "deleted").await {
        return;
    }
    let origin = origin(&parts.headers, &parts.uri);
    for row in rows {
        let size: i64 = arsenal_store::query_scalar(
            "SELECT size_bytes FROM oci_manifests WHERE repository_id = $1 AND digest = $2",
        )
        .bind(repo)
        .bind(&row.digest)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()
        .unwrap_or(0);
        let image = ImageRef {
            repo: key,
            image: &row.name,
            tag: &row.tag,
        };
        let data = docker_data(&image, &row.content_type, &row.digest, size, json!([]));
        raise(
            state,
            &origin,
            "deleted",
            key,
            data,
            user_context(caller, None),
        )
        .await;
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const DOCKER_V2: &str = "application/vnd.docker.distribution.manifest.v2+json";

    #[test]
    fn manifest_targets_of_both_roots() {
        assert_eq!(
            manifest_target("/v2/r/team/app/manifests/v1"),
            Some(("r", "team/app", "v1"))
        );
        assert_eq!(
            manifest_target("/artifactory/api/docker/r/v2/app/manifests/sha256:ab"),
            Some(("r", "app", "sha256:ab"))
        );
        assert_eq!(manifest_target("/v2/r/app/blobs/uploads/"), None);
        assert_eq!(manifest_target("/v2/r/manifests/v1"), None);
        assert_eq!(manifest_target("/artifactory/r/app/manifests/v1"), None);
        assert!(is_tag("v1"));
        assert!(!is_tag("sha256:ab"));
    }

    #[test]
    fn pushed_data_has_exactly_the_documented_keys() {
        let d = docker_data(
            &ImageRef {
                repo: "r",
                image: "img",
                tag: "v1",
            },
            DOCKER_V2,
            "sha256:00ff",
            42,
            json!([]),
        );
        let keys: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "image_name",
                "image_type",
                "name",
                "path",
                "platforms",
                "repo_key",
                "sha256",
                "size",
                "tag"
            ]
        );
        assert_eq!(d["path"], "img/v1/manifest.json");
        assert_eq!(d["name"], "manifest.json");
        assert_eq!(d["sha256"], "00ff");
        assert_eq!(d["size"], 42);
    }

    #[test]
    fn an_index_is_list_manifest_json_with_platforms() {
        let body = br#"{"mediaType":"application/vnd.oci.image.index.v1+json","manifests":[
            {"digest":"sha256:a","platform":{"architecture":"amd64","os":"linux"}},
            {"digest":"sha256:b","platform":{"architecture":"arm64","os":"linux","variant":"v8"}},
            {"digest":"sha256:c"}]}"#;
        assert_eq!(
            platforms(body),
            json!([{"architecture":"amd64","os":"linux"},{"architecture":"arm64","os":"linux"}])
        );
        let d = docker_data(
            &ImageRef {
                repo: "r",
                image: "i",
                tag: "t",
            },
            "application/vnd.oci.image.index.v1+json",
            "sha256:1",
            1,
            platforms(body),
        );
        assert_eq!(d["path"], "i/t/list.manifest.json");
    }

    #[test]
    fn a_single_manifest_has_no_platforms() {
        assert_eq!(platforms(br#"{"schemaVersion":2,"layers":[]}"#), json!([]));
        assert_eq!(platforms(b"not json"), json!([]));
    }
}
