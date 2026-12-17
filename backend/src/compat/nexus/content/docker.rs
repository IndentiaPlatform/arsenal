//! Docker under `/repository/<name>/v2/...` (and so behind the connectors of
//! [`crate::compat::nexus::docker::connectors`]): the native OCI registry
//! answers at `/v2/<repo>/...`; this module adds what Nexus does on top
//! (REQ-NEXUS-CONTENT-070, 071):
//!
//! - `_catalog` lists the images of the repository (a group: of its members),
//!   not every repository of the instance;
//! - `tags/list` names the image without the native `<repo>/` prefix;
//! - `Location` headers point at `/repository/<name>/v2/...`;
//! - a write to a group is refused with the Community licence answer.

use arsenal_store::StorePool;
use axum::{
    body::Body,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::docker_v2;
use crate::compat::nexus::repos::formats::NexusType;

/// The text of a push to a docker group.
pub const GROUP_DEPLOY: &str = "Deploying to groups is a PRO-licensed feature. See https://links.sonatype.com/product-nexus-repository";

/// Whether `format` is served by the native OCI registry.
pub fn is_docker(format: &str) -> bool {
    matches!(format, "docker" | "oci")
}

/// Whether a request of `method` to a docker repository of `kind` is a
/// write to a group.
pub fn group_write(kind: NexusType, method: &Method) -> bool {
    kind == NexusType::Group && !matches!(*method, Method::GET | Method::HEAD)
}

/// `403` `{"errors":[{"code":"DENIED","message":..,"detail":null}]}`.
pub fn group_denied() -> Response {
    let body = json!({"errors":[{"code":"DENIED","message":GROUP_DEPLOY,"detail":null}]});
    let mut resp = (StatusCode::FORBIDDEN, body.to_string()).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    resp.headers_mut().insert(
        "Docker-Distribution-Api-Version",
        HeaderValue::from_static("registry/2.0"),
    );
    resp
}

/// Whether `path` (below the repository, decoded) is the catalog.
pub fn is_catalog(method: &Method, path: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD)
        && matches!(path, "/v2/_catalog" | "/v2/_catalog/")
}

/// Whether `path` is an image's tag list.
pub fn is_tags_list(method: &Method, path: &str) -> bool {
    *method == Method::GET && path.starts_with("/v2/") && path.ends_with("/tags/list")
}

/// The images of `repository` (a group: itself and its members, in order),
/// sorted and without duplicates.
pub async fn catalog_names(
    db: &StorePool,
    repository: Uuid,
) -> Result<Vec<String>, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, String>(
        "SELECT DISTINCT t.name FROM oci_tags t \
         WHERE t.name <> '' AND t.repository_id IN ( \
             SELECT $1::uuid UNION \
             SELECT member_repo_id FROM virtual_repo_members WHERE virtual_repo_id = $1) \
         ORDER BY t.name",
    )
    .bind(repository)
    .fetch_all(db)
    .await
}

/// `GET .../v2/_catalog`: `{"repositories":[...]}`, paged with `n` and
/// `last` (docker) or `n` and a signed `cursor` (oci, a forged one is
/// `403 UNAUTHORIZED`), with a `Link` to the next page.
pub async fn catalog(
    db: &StorePool,
    repository: Uuid,
    method: &Method,
    oci: bool,
    registry: &str,
    query: Option<&str>,
) -> Response {
    let names = match catalog_names(db, repository).await {
        Ok(n) => n,
        Err(e) => {
            return crate::compat::nexus::error::NexusError::from(crate::error::AppError::Database(
                e.to_string(),
            ))
            .into_response()
        }
    };
    let page = docker_v2::page(query);
    let after = match (oci, &page.cursor) {
        (true, Some(c)) => match docker_v2::cursor_name(c) {
            Some(name) => Some(name),
            None => {
                return docker_v2::registry_error(
                    StatusCode::FORBIDDEN,
                    "UNAUTHORIZED",
                    docker_v2::UNAUTHORIZED_MESSAGE,
                    Value::Null,
                )
            }
        },
        _ => page.last.clone(),
    };
    let (names, next) = docker_v2::paginate(names, after.as_deref(), page.n);
    let body = json!({ "repositories": names }).to_string();
    let mut resp = (StatusCode::OK, body).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    h.insert(
        "Docker-Distribution-Api-Version",
        HeaderValue::from_static("registry/2.0"),
    );
    if let (Some(n), Some(last)) = (page.n, next) {
        if let Ok(v) = HeaderValue::from_str(&docker_v2::next_link(oci, registry, n, &last)) {
            h.insert(header::LINK, v);
        }
    }
    if *method == Method::HEAD {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

/// The tag-list document with the image named as on Nexus (no `<key>/`).
pub fn tags_document(key: &str, mut doc: Value) -> Value {
    if let Some(name) = doc.get("name").and_then(Value::as_str) {
        if let Some(image) = name.strip_prefix(&format!("{key}/")) {
            doc["name"] = Value::String(image.to_string());
        }
    }
    doc
}

/// The native response rewritten for Nexus clients: `Location`s
/// ([`docker_v2::location`]), registry errors in Nexus' words, the tag list
/// naming the image without the native key (no tags at all:
/// `NAME_UNKNOWN`) and the empty base answer.
pub async fn rewrite(
    key: &str,
    registry: &str,
    method: &Method,
    path: &str,
    response: Response,
) -> Response {
    let op = docker_v2::parse(path);
    let (mut parts, body) = response.into_parts();
    if let Some(loc) = parts
        .headers
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
    {
        let loc = docker_v2::location(&op, method, key, registry, loc);
        if let Ok(v) = HeaderValue::from_str(&loc) {
            parts.headers.insert(header::LOCATION, v);
        }
    }
    let response = Response::from_parts(parts, body);
    if op == docker_v2::Op::Base {
        return docker_v2::base_answer(response);
    }
    let response = docker_v2::translate_error(&op, method, response).await;
    let docker_v2::Op::Tags { image } = &op else {
        return response;
    };
    if !(*method == Method::GET && response.status() == StatusCode::OK) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    // A tag list the native handler built in memory; read back under a cap.
    #[allow(clippy::disallowed_methods)]
    let bytes = match axum::body::to_bytes(body, 16 << 20).await {
        Ok(b) => b,
        Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
    };
    let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    let doc = tags_document(key, doc);
    if doc
        .get("tags")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
    {
        return docker_v2::registry_error(
            StatusCode::NOT_FOUND,
            "NAME_UNKNOWN",
            "repository name not known to registry",
            json!([{ "Name": image }]),
        );
    }
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(doc.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_refuse_writes_only() {
        assert!(group_write(NexusType::Group, &Method::POST));
        assert!(group_write(NexusType::Group, &Method::PUT));
        assert!(!group_write(NexusType::Group, &Method::GET));
        assert!(!group_write(NexusType::Hosted, &Method::POST));
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn the_group_refusal_is_the_community_text() {
        let resp = group_denied();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let b = axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(
            v,
            json!({"errors":[{"code":"DENIED","message":"Deploying to groups is a PRO-licensed feature. See https://links.sonatype.com/product-nexus-repository","detail":null}]})
        );
    }

    #[test]
    fn catalog_and_tag_paths() {
        assert!(is_catalog(&Method::GET, "/v2/_catalog"));
        assert!(!is_catalog(&Method::POST, "/v2/_catalog"));
        assert!(!is_catalog(&Method::GET, "/v2/x/_catalog"));
        assert!(is_tags_list(&Method::GET, "/v2/ep/x/tags/list"));
        assert!(!is_tags_list(&Method::GET, "/v2/ep/x/manifests/v1"));
    }

    #[test]
    fn names_lose_the_native_key() {
        assert_eq!(
            tags_document("dh", json!({"name":"dh/ep/x","tags":["v1"]})),
            json!({"name":"ep/x","tags":["v1"]})
        );
        assert_eq!(
            tags_document("dh", json!({"name":"ep/x","tags":[]})),
            json!({"name":"ep/x","tags":[]})
        );
    }
}
