//! Ansible Galaxy v3 (plan C5) under `$AF/api/ansible/<key>/...`.
//!
//! The native `handlers::ansible` serves discovery, the collection and
//! version documents, the paginated version list, downloads, import tasks
//! and virtual/remote resolution from the `artifacts` rows. This module
//! adds what the original does differently:
//!
//! - **Layout:** a collection lives at `collections/<ns>/<name>/<v>/
//!   <ns>-<name>-<v>.tar.gz`. A publish (`POST api/v3/artifacts/collections/`)
//!   of a hosted repository is stored there through the content layer with
//!   the caller's credentials, so it is an ordinary repository item.
//! - **Path deploys:** any collection tarball stored by a path `PUT` (or a
//!   copy/move) is indexed from its own `MANIFEST.json` ([`AnsibleHooks`]):
//!   the row gets the native coordinates (`<ns>-<name>`, version) and the
//!   native `ansible` metadata, so the native routes list and serve it.
//! - **Transfer encoding:** `ansible-galaxy` sends the multipart `file` part
//!   base64-encoded (`Content-Transfer-Encoding: base64`), which the native
//!   upload does not decode.

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;

use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::formats::lang::{deploy_bytes, readable, upload_form};

/// Largest collection accepted by a publish.
const MAX_COLLECTION: usize = 512 << 20;

/// Largest `MANIFEST.json` read from a collection.
const MAX_MANIFEST: u64 = 4 << 20;

/// The coordinates of a collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coordinates {
    pub namespace: String,
    pub name: String,
    pub version: String,
}

impl Coordinates {
    /// `<ns>-<name>-<v>.tar.gz`.
    pub fn file_name(&self) -> String {
        format!("{}-{}-{}.tar.gz", self.namespace, self.name, self.version)
    }

    /// Where the original stores the collection.
    pub fn storage_path(&self) -> String {
        format!(
            "collections/{}/{}/{}/{}",
            self.namespace,
            self.name,
            self.version,
            self.file_name()
        )
    }

    /// The native artifact name (`<ns>-<name>`).
    pub fn native_name(&self) -> String {
        format!("{}-{}", self.namespace, self.name)
    }

    fn valid(self) -> Option<Self> {
        // Galaxy names are `[a-z0-9_]+`; a version is SemVer.
        let ident_ok =
            |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let version_ok = |v: &str| {
            v.starts_with(|c: char| c.is_ascii_digit())
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        };
        (ident_ok(&self.namespace) && ident_ok(&self.name) && version_ok(&self.version))
            .then_some(self)
    }
}

/// Whether a hosted class (the only ones holding collections).
fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

/// Whether `rest` is the publish endpoint.
pub fn is_publish(method: &Method, rest: &str) -> bool {
    *method == Method::POST && rest.trim_matches('/') == "api/v3/artifacts/collections"
}

/// Coordinates from a canonical file name `<ns>-<name>-<v>.tar.gz`.
pub fn from_file_name(file: &str) -> Option<Coordinates> {
    let stem = file.strip_suffix(".tar.gz")?;
    let mut it = stem.splitn(3, '-');
    Coordinates {
        namespace: it.next()?.to_string(),
        name: it.next()?.to_string(),
        version: it.next()?.to_string(),
    }
    .valid()
}

/// Coordinates from a stored path `collections/<ns>/<name>/<v>/<file>`.
pub fn from_path(path: &str) -> Option<Coordinates> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        ["collections", ns, name, version, file] if file.ends_with(".tar.gz") => Coordinates {
            namespace: ns.to_string(),
            name: name.to_string(),
            version: version.to_string(),
        }
        .valid(),
        _ => None,
    }
}

/// `MANIFEST.json` of a collection tarball, `None` when it is not one.
pub fn manifest(bytes: &[u8]) -> Option<Value> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    for entry in archive.entries().ok()? {
        let entry = entry.ok()?;
        let path = entry.path().ok()?.to_string_lossy().into_owned();
        if path.trim_start_matches("./") == "MANIFEST.json" {
            let mut text = String::new();
            entry.take(MAX_MANIFEST).read_to_string(&mut text).ok()?;
            return serde_json::from_str(&text).ok();
        }
    }
    None
}

/// The coordinates a manifest declares.
pub fn manifest_coordinates(manifest: &Value) -> Option<Coordinates> {
    let info = manifest.get("collection_info")?;
    let field = |k: &str| info.get(k).and_then(Value::as_str).map(str::to_string);
    Coordinates {
        namespace: field("namespace")?,
        name: field("name")?,
        version: field("version")?,
    }
    .valid()
}

/// The native `ansible` metadata document of a stored collection.
pub fn native_metadata(c: &Coordinates, file: &str, manifest: Option<&Value>) -> Value {
    json!({
        "namespace": c.namespace,
        "collection_name": c.name,
        "version": c.version,
        "filename": file,
        "collection_json": manifest.and_then(|m| m.get("collection_info")).cloned(),
    })
}

/// The import task href of a publish: the task id is
/// `<ns>-<name>-<version>` ([`import_task`] answers it).
pub fn task_href(key: &str, c: &Coordinates) -> String {
    format!(
        "/artifactory/api/ansible/{key}/api/v3/imports/collections/{}-{}-{}/",
        c.namespace, c.name, c.version
    )
}

/// The prefix of the published-content routes.
const PUBLISHED: &str = "api/v3/plugin/ansible/content/published/collections/";

/// The native path (below the key) of a published-content read:
/// `index/<ns>/<name>/...` is `api/v3/collections/<ns>/<name>/...` (with its
/// trailing `/`), `artifacts/<file>` the native download. `None` for
/// anything else (the bare `index/` is answered by [`serve`]).
pub fn published_rest(method: &Method, rest: &str) -> Option<String> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let tail = rest.strip_prefix(PUBLISHED)?;
    if let Some(file) = tail.strip_prefix("artifacts/") {
        let file = file.trim_end_matches('/');
        return (!file.is_empty() && !file.contains('/')).then(|| format!("download/{file}"));
    }
    let index = tail.strip_prefix("index/")?.trim_end_matches('/');
    (index.split('/').count() >= 2).then(|| format!("api/v3/collections/{index}/"))
}

/// Whether `rest` is the bare published index (`.../index/`).
pub fn is_bare_index(method: &Method, rest: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD)
        && rest
            .strip_prefix(PUBLISHED)
            .is_some_and(|t| t.trim_end_matches('/') == "index")
}

/// The coordinates of an import task id `<ns>-<name>-<version>` (a uuid
/// is the native task's).
pub fn task_coordinates(method: &Method, rest: &str) -> Option<Coordinates> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let id = rest
        .strip_prefix("api/v3/imports/collections/")?
        .trim_end_matches('/');
    if id.contains('/') || uuid::Uuid::parse_str(id).is_ok() {
        return None;
    }
    let mut it = id.splitn(3, '-');
    Coordinates {
        namespace: it.next()?.to_string(),
        name: it.next()?.to_string(),
        version: it.next()?.to_string(),
    }
    .valid()
}

/// The import task document of a stored collection.
pub fn task_doc(c: &Coordinates, finished_ms: i64) -> Value {
    json!({
        "id": format!("{}-{}-{}", c.namespace, c.name, c.version),
        "state": "PRESENT",
        "namespace": c.namespace,
        "name": c.name,
        "version": c.version,
        "finished_at": finished_ms,
        "messages": [],
    })
}

/// `GET api/v3/imports/collections/<ns>-<name>-<version>/`.
async fn import_task(
    state: &SharedState,
    repo: &FmtRepo,
    c: &Coordinates,
    headers: &HeaderMap,
) -> Response {
    if let Err(refused) = readable(headers, &repo.key).await {
        return refused;
    }
    let created: Option<chrono::DateTime<chrono::Utc>> = arsenal_store::query_scalar(
        "SELECT created_at FROM artifacts \
         WHERE repository_id = $1 AND name = $2 AND version = $3 AND is_deleted = false \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(repo.id)
    .bind(c.native_name())
    .bind(&c.version)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    match created {
        Some(at) => axum::Json(task_doc(c, at.timestamp_millis())).into_response(),
        None => ArtifactoryError::not_found(format!(
            "Import task {}-{}-{} not found",
            c.namespace, c.name, c.version
        ))
        .into_response(),
    }
}

// ------------------------------------------------------------------ serve ----

/// A publish to a hosted ansible repository; `Err` hands anything else to
/// the native handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let request = match crate::compat::later::ansible_galaxy::serve(state, key, rest, request).await
    {
        Ok(resp) => return Ok(resp),
        Err(request) => *request,
    }; // H17
    if is_bare_index(request.method(), rest) {
        if hooks::repo(state, key)
            .await
            .is_none_or(|r| r.package_type != "ansible")
        {
            return Err(Box::new(request));
        }
        if let Err(refused) = readable(request.headers(), key).await {
            return Ok(refused);
        }
        return Ok(StatusCode::OK.into_response());
    }
    if let Some(c) = task_coordinates(request.method(), rest) {
        let Some(repo) = hooks::repo(state, key)
            .await
            .filter(|r| r.package_type == "ansible")
        else {
            return Err(Box::new(request));
        };
        return Ok(import_task(state, &repo, &c, request.headers()).await);
    }
    if !is_publish(request.method(), rest) {
        return Err(Box::new(request));
    }
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "ansible" && hosted(&r.rclass))
    else {
        return Err(Box::new(request));
    };
    Ok(publish(&repo, request).await.unwrap_or_else(|resp| resp))
}

/// The caller's credentials, with Galaxy's `Token <t>` scheme spelled as
/// the bearer token the content layer reads.
pub fn caller_headers(headers: &HeaderMap) -> HeaderMap {
    let mut out = headers.clone();
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Token "))
        .and_then(|t| HeaderValue::from_str(&format!("Bearer {}", t.trim())).ok());
    if let Some(bearer) = token {
        out.insert(header::AUTHORIZATION, bearer);
    }
    out
}

async fn publish(repo: &FmtRepo, request: Request) -> Result<Response, Response> {
    let bad = |m: &str| ArtifactoryError::bad_request(m).into_response();
    let headers = caller_headers(request.headers());
    let parts = upload_form(request, MAX_COLLECTION).await?;
    let declared = parts
        .iter()
        .find(|(n, _, _)| n == "sha256")
        .map(|(_, _, b)| String::from_utf8_lossy(b).trim().to_ascii_lowercase());
    let (file, bytes) = parts
        .into_iter()
        .find(|(n, _, _)| n == "file")
        .map(|(_, f, b)| (f.unwrap_or_default(), b))
        .ok_or_else(|| bad("Missing file field"))?;
    if bytes.is_empty() {
        return Err(bad("Empty collection archive"));
    }
    let computed = hex::encode(Sha256::digest(&bytes));
    if let Some(d) = declared.filter(|d| !d.is_empty() && *d != computed) {
        return Err(bad(&format!(
            "Collection sha256 mismatch: declared {d} but computed {computed}"
        )));
    }
    let coordinates = coordinates_of(bytes.clone(), store::file_name(&file))
        .await
        .ok_or_else(|| bad("Not an Ansible collection archive"))?;
    let path = coordinates.storage_path();
    deploy_bytes(&headers, &repo.key, &path, bytes).await?;
    Ok((
        StatusCode::ACCEPTED,
        axum::Json(json!({ "task": task_href(&repo.key, &coordinates) })),
    )
        .into_response())
}

/// Coordinates of an uploaded archive: its manifest, else its file name.
async fn coordinates_of(bytes: Bytes, file: &str) -> Option<Coordinates> {
    let manifest = tokio::task::spawn_blocking(move || manifest(&bytes))
        .await
        .ok()
        .flatten();
    manifest
        .as_ref()
        .and_then(manifest_coordinates)
        .or_else(|| from_file_name(file))
}

// ------------------------------------------------------------------ index ----

/// Register the collection stored at `path` for the native routes.
/// `Ok(false)` for anything that is not a collection tarball.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    if !hosted(&repo.rclass) || !path.ends_with(".tar.gz") {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let manifest = tokio::task::spawn_blocking(move || manifest(&bytes))
        .await
        .map_err(|e| e.to_string())?;
    let file = store::file_name(path);
    let Some(c) = manifest
        .as_ref()
        .and_then(manifest_coordinates)
        .or_else(|| from_path(path))
        .or_else(|| from_file_name(file))
    else {
        return Ok(false);
    };
    let metadata = native_metadata(&c, file, manifest.as_ref());
    store::register(
        state,
        repo.id,
        path,
        &c.native_name(),
        &c.version,
        "ansible",
        &metadata,
    )
    .await?;
    Ok(true)
}

/// Hooks of `ansible` repositories.
pub struct AnsibleHooks;

#[async_trait]
impl FormatHooks for AnsibleHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Ansible collection not indexed");
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn c(ns: &str, n: &str, v: &str) -> Coordinates {
        Coordinates {
            namespace: ns.into(),
            name: n.into(),
            version: v.into(),
        }
    }

    #[test]
    fn layout() {
        let x = c("fcns", "fccol", "1.0.0");
        assert_eq!(x.file_name(), "fcns-fccol-1.0.0.tar.gz");
        assert_eq!(
            x.storage_path(),
            "collections/fcns/fccol/1.0.0/fcns-fccol-1.0.0.tar.gz"
        );
        assert_eq!(x.native_name(), "fcns-fccol");
    }

    #[test]
    fn coordinates_from_names_and_paths() {
        assert_eq!(
            from_file_name("fcns-fccol-1.0.0-beta.1.tar.gz"),
            Some(c("fcns", "fccol", "1.0.0-beta.1"))
        );
        assert_eq!(from_file_name("fcns-fccol.tar.gz"), None);
        assert_eq!(from_file_name("a-b-1.0.zip"), None);
        assert_eq!(from_file_name("a.x-b-1.0.tar.gz"), None);
        assert_eq!(
            from_path("/collections/fcns/fccol/1.1.0/x.tar.gz"),
            Some(c("fcns", "fccol", "1.1.0"))
        );
        assert_eq!(from_path("collections/fcns/fccol/1.1.0/x.tgz"), None);
        assert_eq!(from_path("collections/fcns/../1.1.0/x.tar.gz"), None);
        assert_eq!(from_path("collections/fcns/fccol/../x.tar.gz"), None);
        assert_eq!(from_path("other/fcns/fccol/1.0/x.tar.gz"), None);
    }

    #[test]
    fn publish_endpoint() {
        assert!(is_publish(&Method::POST, "api/v3/artifacts/collections/"));
        assert!(is_publish(&Method::POST, "api/v3/artifacts/collections"));
        assert!(!is_publish(&Method::GET, "api/v3/artifacts/collections/"));
        assert!(!is_publish(&Method::POST, "api/v3/collections/"));
        let co = c("ns", "col", "1.0.0");
        assert_eq!(
            task_href("k", &co),
            "/artifactory/api/ansible/k/api/v3/imports/collections/ns-col-1.0.0/"
        );
    }

    #[test]
    fn import_tasks_by_coordinates() {
        let g = Method::GET;
        assert_eq!(
            task_coordinates(&g, "api/v3/imports/collections/ns-col-1.0.0/"),
            Some(c("ns", "col", "1.0.0"))
        );
        assert_eq!(
            task_coordinates(&g, "api/v3/imports/collections/ns-col-1.0.0-beta.1"),
            Some(c("ns", "col", "1.0.0-beta.1"))
        );
        let id = uuid::Uuid::nil();
        assert_eq!(
            task_coordinates(&g, &format!("api/v3/imports/collections/{id}/")),
            None
        );
        assert_eq!(
            task_coordinates(&Method::POST, "api/v3/imports/collections/ns-col-1.0.0/"),
            None
        );
        let doc = task_doc(&c("ns", "col", "1.0.0"), 5);
        assert_eq!(
            (doc["state"].as_str(), doc["finished_at"].as_i64()),
            (Some("PRESENT"), Some(5))
        );
    }

    #[test]
    fn published_index_maps_onto_the_collection_api() {
        let g = Method::GET;
        let p = |r: &str| published_rest(&g, &format!("{PUBLISHED}{r}"));
        assert_eq!(
            p("index/ns/col").as_deref(),
            Some("api/v3/collections/ns/col/")
        );
        assert_eq!(
            p("index/ns/col/").as_deref(),
            Some("api/v3/collections/ns/col/")
        );
        assert_eq!(
            p("index/ns/col/versions/").as_deref(),
            Some("api/v3/collections/ns/col/versions/")
        );
        assert_eq!(
            p("index/ns/col/versions/1.0.0/").as_deref(),
            Some("api/v3/collections/ns/col/versions/1.0.0/")
        );
        assert_eq!(
            p("artifacts/a-b-1.tar.gz").as_deref(),
            Some("download/a-b-1.tar.gz")
        );
        assert_eq!(p("index/"), None);
        assert_eq!(p("index/ns"), None);
        assert!(is_bare_index(&g, &format!("{PUBLISHED}index/")));
        assert!(!is_bare_index(&g, &format!("{PUBLISHED}index/ns/")));
        assert_eq!(
            published_rest(&Method::POST, &format!("{PUBLISHED}artifacts/x")),
            None
        );
    }

    #[test]
    fn galaxy_tokens_become_bearer() {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Token abc"));
        assert_eq!(caller_headers(&h)[header::AUTHORIZATION], "Bearer abc");
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic eA=="),
        );
        assert_eq!(caller_headers(&h)[header::AUTHORIZATION], "Basic eA==");
        assert!(caller_headers(&HeaderMap::new()).is_empty());
    }

    fn collection(manifest: &str) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (name, data) in [("MANIFEST.json", manifest.as_bytes()), ("README.md", b"r")] {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    #[tokio::test]
    async fn manifests_name_the_collection() {
        let m = r#"{"collection_info":{"namespace":"fcns","name":"fccol","version":"2.0.0","dependencies":{"a.b":"*"}}}"#;
        let bytes = collection(m);
        let parsed = manifest(&bytes).unwrap();
        assert_eq!(
            manifest_coordinates(&parsed),
            Some(c("fcns", "fccol", "2.0.0"))
        );
        let doc = native_metadata(&c("fcns", "fccol", "2.0.0"), "f.tar.gz", Some(&parsed));
        assert_eq!(doc["collection_json"]["dependencies"]["a.b"], "*");
        assert_eq!(doc["filename"], "f.tar.gz");
        assert_eq!(
            native_metadata(&c("a", "b", "1"), "f", None)["collection_json"],
            Value::Null
        );
        assert!(manifest(b"not gzip").is_none());
        assert!(manifest_coordinates(&json!({"collection_info": {"name": "x"}})).is_none());
        // The manifest wins over the file name.
        assert_eq!(
            coordinates_of(Bytes::from(bytes), "x-y-9.tar.gz").await,
            Some(c("fcns", "fccol", "2.0.0"))
        );
        assert_eq!(
            coordinates_of(Bytes::from_static(b"junk"), "x-y-9.tar.gz").await,
            Some(c("x", "y", "9"))
        );
        assert_eq!(coordinates_of(Bytes::new(), "junk").await, None);
    }
}
