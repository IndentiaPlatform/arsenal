//! The Artifactory storage view of a container repository (REQ-OCI-033,
//! REQ-OCI-038, REQ-OCI-039).
//!
//! The registry keeps images in `oci_tags`, `oci_manifests` and `oci_blobs`
//! and stores one `artifacts` row per manifest at `v2/<image>/manifests/<ref>`.
//! Artifactory shows the same image as a folder tree instead:
//!
//! ```text
//! <image>/<tag>/manifest.json          (list.manifest.json for an index)
//! <image>/<tag>/sha256__<hex>          one per config and layer blob
//! <image>/sha256:<hex>/manifest.json   a manifest pushed by digest
//! ```
//!
//! This module builds that tree on the fly from the registry tables. Nothing
//! is migrated or duplicated. `manifest.json` also carries the derived
//! `docker.*` properties Artifactory sets on a push.

use std::collections::BTreeMap;

use serde_json::Value;
use uuid::Uuid;

use super::content::deploy::Item;
use crate::api::handlers::oci_v2::{
    extract_blob_refs, extract_child_digests, manifest_storage_key,
};
use crate::api::SharedState;
use crate::services::repository_service::{format_handler_key, parse_format_str};
use crate::storage::{StorageBackend, StorageLocation};

/// File name of an image manifest in its tag folder.
pub const MANIFEST_FILE: &str = "manifest.json";
/// File name of an image index (manifest list) in its tag folder.
pub const LIST_MANIFEST_FILE: &str = "list.manifest.json";

/// Upper bound of the tags one listing walks.
const TAG_CAP: i64 = 10_000;
/// Upper bound of the image names, or of one image's tags, a folder listing
/// reads. Names and tags are short strings, so this is far above any real
/// registry while still bounding a pathological one.
const LISTING_CAP: i64 = 100_000;
/// Largest manifest or config body read to derive the tree and properties.
const BODY_CAP: u64 = 4 * 1024 * 1024;

/// Whether a `repository_format` (as text) is served by the OCI registry.
pub fn is_container_format(format: &str) -> bool {
    parse_format_str(format).is_some_and(|f| format_handler_key(&f) == "oci")
}

/// Whether a manifest media type (or body) is an image index.
pub fn is_index_type(content_type: &str) -> bool {
    content_type.contains("image.index") || content_type.contains("manifest.list")
}

/// The manifest file name in a tag folder.
pub fn manifest_file(content_type: &str) -> &'static str {
    if is_index_type(content_type) {
        LIST_MANIFEST_FILE
    } else {
        MANIFEST_FILE
    }
}

/// The Artifactory file name of a blob: `sha256:<hex>` → `sha256__<hex>`.
pub fn blob_file(digest: &str) -> String {
    digest.replacen(':', "__", 1)
}

/// One tag (or by-digest reference) of the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRow {
    pub name: String,
    pub tag: String,
    pub digest: String,
    pub content_type: String,
    pub updated: chrono::DateTime<chrono::Utc>,
}

impl TagRow {
    /// `<image>/<tag>`, the tag folder.
    pub fn folder(&self) -> String {
        format!("{}/{}", self.name, self.tag)
    }

    /// `<image>/<tag>/manifest.json` (or `list.manifest.json`).
    pub fn manifest_path(&self) -> String {
        format!("{}/{}", self.folder(), manifest_file(&self.content_type))
    }

    /// Whether this tag lies under `folder` (`""` is the root), or `folder`
    /// lies inside this tag's folder.
    pub fn touches(&self, folder: &str) -> bool {
        if folder.is_empty() {
            return true;
        }
        let own = format!("{}/", self.folder());
        let want = format!("{folder}/");
        own.starts_with(&want) || want.starts_with(&own)
    }

    /// Whether a generic delete of `folder` removes this tag: the tag folder
    /// itself, its manifest file, or a folder above it.
    pub fn deleted_by(&self, folder: &str) -> bool {
        let own = self.folder();
        folder == own || folder == self.manifest_path() || own.starts_with(&format!("{folder}/"))
    }
}

/// The derived `docker.*` properties of an image manifest (REQ-OCI-039), and
/// `oci.artifact.type` (REQ-OCI-036). `config` is the parsed config blob,
/// when it could be read.
pub fn docker_properties(
    row: &TagRow,
    manifest: Option<&Value>,
    config: Option<&Value>,
) -> BTreeMap<String, Vec<String>> {
    let mut props: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut put = |k: String, v: &str| {
        props.entry(k).or_default().push(v.to_string());
    };
    put("docker.repoName".into(), &row.name);
    put("docker.manifest".into(), &row.tag);
    put("docker.manifest.digest".into(), &row.digest);
    put("docker.manifest.type".into(), &row.content_type);
    put(
        "sha256".into(),
        row.digest.strip_prefix("sha256:").unwrap_or(&row.digest),
    );
    if let Some(m) = manifest {
        let artifact_type = m
            .get("artifactType")
            .and_then(Value::as_str)
            .or_else(|| m.pointer("/config/mediaType").and_then(Value::as_str));
        if let Some(t) = artifact_type {
            put("oci.artifact.type".into(), t);
        }
    }
    if let Some(c) = config {
        if let Some(os) = c.get("os").and_then(Value::as_str) {
            put("docker.os".into(), os);
        }
        if let Some(arch) = c.get("architecture").and_then(Value::as_str) {
            put("docker.architecture".into(), arch);
        }
        if let Some(labels) = c.pointer("/config/Labels").and_then(Value::as_object) {
            for (k, v) in labels {
                if let Some(v) = v.as_str() {
                    put(format!("docker.label.{k}"), v);
                }
            }
        }
    }
    props
}

/// The repository's storage backend.
pub(crate) async fn backend(
    state: &SharedState,
    repo_id: Uuid,
) -> Option<std::sync::Arc<dyn StorageBackend>> {
    let (backend, path): (String, String) = arsenal_store::query_as(
        "SELECT storage_backend, storage_path FROM repositories WHERE id = $1",
    )
    .bind(repo_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()?;
    state
        .storage_for_repo(&StorageLocation { backend, path })
        .ok()
}

/// Whether a recorded size (from `oci_blobs` / `oci_manifests`) may be read.
/// An unknown size is not refused here; the read itself is bounded.
fn within_cap(known_size: Option<i64>) -> bool {
    known_size.is_none_or(|n| u64::try_from(n).is_ok_and(|n| n <= BODY_CAP))
}

/// Collect `stream` into memory, giving up (`None`) as soon as more than
/// `cap` bytes arrived or a chunk failed, so an oversized object is never
/// buffered past the cap.
async fn read_capped<S>(mut stream: S, cap: u64) -> Option<bytes::Bytes>
where
    S: futures::Stream<Item = crate::error::Result<bytes::Bytes>> + Unpin,
{
    use futures::StreamExt;
    let mut buf = bytes::BytesMut::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if (buf.len() + chunk.len()) as u64 > cap {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    Some(buf.freeze())
}

/// A small stored object, `None` when missing or larger than [`BODY_CAP`].
///
/// The size is checked before any byte is loaded: first the size the
/// registry recorded (`known_size`), then the backend's object metadata.
/// The read itself streams and stops at the cap, so an object whose size is
/// unknown (or misrecorded) is not buffered whole either.
async fn small_object(
    storage: &dyn StorageBackend,
    key: &str,
    known_size: Option<i64>,
) -> Option<bytes::Bytes> {
    if !within_cap(known_size) {
        return None;
    }
    if let Ok(Some(n)) = storage.stored_size(key).await {
        if n > BODY_CAP {
            return None;
        }
    }
    let stream = storage.get_stream(key).await.ok()?;
    read_capped(stream, BODY_CAP).await
}

/// The recorded body sizes of the given manifests (`oci_manifests`); a
/// manifest committed before that table is absent and read bounded.
async fn manifest_sizes(
    state: &SharedState,
    repo_id: Uuid,
    digests: &[String],
) -> BTreeMap<String, i64> {
    arsenal_store::query_as::<_, (String, i64)>(
        "SELECT digest, size_bytes FROM oci_manifests WHERE repository_id = $1 AND digest = ANY($2)",
    )
    .bind(repo_id)
    .bind(digests)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect()
}

/// The tags whose folders touch `folder`.
pub async fn tags(state: &SharedState, repo_id: Uuid, folder: &str) -> Vec<TagRow> {
    let want = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let rows: Vec<(
        String,
        String,
        String,
        String,
        chrono::DateTime<chrono::Utc>,
    )> = arsenal_store::query_as(
        "SELECT name, tag, manifest_digest, manifest_content_type, updated_at FROM oci_tags \
             WHERE repository_id = $1 AND (starts_with(name || '/' || tag || '/', $2) \
                OR starts_with($2, name || '/' || tag || '/')) \
             ORDER BY name, tag LIMIT $3",
    )
    .bind(repo_id)
    .bind(&want)
    .bind(TAG_CAP)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    rows.into_iter()
        .map(|(name, tag, digest, content_type, updated)| TagRow {
            name,
            tag,
            digest,
            content_type,
            updated,
        })
        .filter(|r| r.touches(folder))
        .collect()
}

/// Whether `path` can name a file of the tree: a manifest or a blob in a tag
/// folder. Anything else is a folder (or nothing), so callers skip the
/// per-tag file synthesis for it.
pub fn may_be_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.contains('/')
        && (name == MANIFEST_FILE || name == LIST_MANIFEST_FILE || name.starts_with("sha256__"))
}

/// The immediate children of `folder` from image `names` below or at it and
/// the `tags` of the image named `folder`. Every child above a tag folder is
/// itself a folder: files only live inside tag folders.
fn folder_children_of(folder: &str, names: &[String], tags: &[String]) -> Vec<(String, bool)> {
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut out: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for name in names {
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        if let Some(segment) = rest.split('/').next().filter(|s| !s.is_empty()) {
            out.insert(segment.to_string());
        }
    }
    out.extend(tags.iter().filter(|t| !t.is_empty()).cloned());
    out.into_iter().map(|name| (name, true)).collect()
}

/// The immediate children of `folder` when it lies above the tag folders
/// (the root, a namespace, or an image), read from image names and tags
/// only. No manifest is fetched, so the root of a registry with tens of
/// thousands of tags lists in one query instead of one storage read per tag.
///
/// `None` when `folder` holds no image below or at it: a tag folder (whose
/// manifest and blob files [`files`] builds) or a path that does not exist.
pub async fn folder_children(
    state: &SharedState,
    repo_id: Uuid,
    folder: &str,
) -> Option<Vec<(String, bool)>> {
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let names: Vec<String> = arsenal_store::query_scalar(
        "SELECT DISTINCT name FROM oci_tags \
         WHERE repository_id = $1 AND starts_with(name, $2) ORDER BY name LIMIT $3",
    )
    .bind(repo_id)
    .bind(&prefix)
    .bind(LISTING_CAP)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let tags: Vec<String> = if folder.is_empty() {
        Vec::new()
    } else {
        arsenal_store::query_scalar(
            "SELECT tag FROM oci_tags WHERE repository_id = $1 AND name = $2 \
             ORDER BY tag LIMIT $3",
        )
        .bind(repo_id)
        .bind(folder)
        .bind(LISTING_CAP)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default()
    };
    let children = folder_children_of(folder, &names, &tags);
    (!children.is_empty()).then_some(children)
}

/// The number of images (distinct names) and tags of a container
/// repository, for the repository's summary. `None` when the registry tables
/// cannot be read.
pub async fn counts(state: &SharedState, repo_id: Uuid) -> Option<(usize, i64)> {
    let names: Vec<String> = arsenal_store::query_scalar(
        "SELECT DISTINCT name FROM oci_tags WHERE repository_id = $1 ORDER BY name LIMIT $2",
    )
    .bind(repo_id)
    .bind(LISTING_CAP)
    .fetch_all(&state.db)
    .await
    .ok()?;
    let tags: i64 =
        arsenal_store::query_scalar("SELECT count(*) FROM oci_tags WHERE repository_id = $1")
            .bind(repo_id)
            .fetch_one(&state.db)
            .await
            .ok()?;
    Some((names.len(), tags))
}

fn sha1_md5(bytes: &[u8]) -> (String, String) {
    use md5::Digest as _;
    (
        hex::encode(sha1::Sha1::digest(bytes)),
        hex::encode(md5::Md5::digest(bytes)),
    )
}

/// Every file of the synthetic tree below `folder` (or the file `folder`
/// itself), by repository path.
pub async fn files(state: &SharedState, repo_id: Uuid, folder: &str) -> BTreeMap<String, Item> {
    let mut out = BTreeMap::new();
    let rows = tags(state, repo_id, folder).await;
    if rows.is_empty() {
        return out;
    }
    let storage = backend(state, repo_id).await;
    let manifest_digests: Vec<String> = rows.iter().map(|r| r.digest.clone()).collect();
    let known = manifest_sizes(state, repo_id, &manifest_digests).await;
    let mut blob_files: Vec<(String, String, chrono::DateTime<chrono::Utc>)> = Vec::new();
    for row in &rows {
        let body = match &storage {
            Some(s) => {
                small_object(
                    s.as_ref(),
                    &manifest_storage_key(&row.digest),
                    known.get(&row.digest).copied(),
                )
                .await
            }
            None => None,
        };
        let (sha1, md5) = match &body {
            Some(b) => {
                let (s, m) = sha1_md5(b);
                (Some(s), Some(m))
            }
            None => (None, None),
        };
        let size = body.as_ref().map(|b| b.len() as i64).unwrap_or(0);
        let path = row.manifest_path();
        out.insert(
            path.clone(),
            Item {
                path,
                size,
                sha1,
                md5,
                sha256: row
                    .digest
                    .strip_prefix("sha256:")
                    .unwrap_or(&row.digest)
                    .to_string(),
                mime_type: row.content_type.clone(),
                created: row.updated,
                created_by: None,
            },
        );
        if let Some(b) = body.filter(|_| !is_index_type(&row.content_type)) {
            for blob in extract_blob_refs(&b) {
                blob_files.push((
                    format!("{}/{}", row.folder(), blob_file(&blob.digest)),
                    blob.digest,
                    row.updated,
                ));
            }
        }
    }
    let digests: Vec<String> = blob_files.iter().map(|(_, d, _)| d.clone()).collect();
    let sizes: BTreeMap<String, i64> = arsenal_store::query_as::<_, (String, i64)>(
        "SELECT digest, size_bytes FROM oci_blobs WHERE repository_id = $1 AND digest = ANY($2)",
    )
    .bind(repo_id)
    .bind(&digests)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();
    for (path, digest, created) in blob_files {
        let Some(size) = sizes.get(&digest) else {
            continue; // a foreign layer: not stored here
        };
        out.insert(
            path.clone(),
            Item {
                path,
                size: *size,
                sha1: None,
                md5: None,
                sha256: digest
                    .strip_prefix("sha256:")
                    .unwrap_or(&digest)
                    .to_string(),
                mime_type: "application/octet-stream".into(),
                created,
                created_by: None,
            },
        );
    }
    let prefix = format!("{folder}/");
    out.retain(|p, _| folder.is_empty() || p == folder || p.starts_with(&prefix));
    out
}

/// The derived properties of `path` when it is a tag's manifest file.
pub async fn properties(
    state: &SharedState,
    repo_id: Uuid,
    path: &str,
) -> Option<BTreeMap<String, Vec<String>>> {
    let row = tags(state, repo_id, path)
        .await
        .into_iter()
        .find(|r| r.manifest_path() == path)?;
    let storage = backend(state, repo_id).await;
    let parse = |b: Option<bytes::Bytes>| b.and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let manifest = match &storage {
        Some(s) => {
            let known = manifest_sizes(state, repo_id, std::slice::from_ref(&row.digest))
                .await
                .get(&row.digest)
                .copied();
            parse(small_object(s.as_ref(), &manifest_storage_key(&row.digest), known).await)
        }
        None => None,
    };
    let config_digest = manifest
        .as_ref()
        .and_then(|m| m.pointer("/config/digest"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut config = None;
    if let (Some(s), Some(d)) = (&storage, config_digest) {
        // The recorded size is checked before the blob is touched: a
        // `config.digest` naming a multi-GB layer is never loaded.
        let blob: Option<(String, i64)> = arsenal_store::query_as(
            "SELECT storage_key, size_bytes FROM oci_blobs WHERE repository_id = $1 AND digest = $2",
        )
        .bind(repo_id)
        .bind(&d)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
        if let Some((key, size)) = blob {
            config = parse(small_object(s.as_ref(), &key, Some(size)).await);
        }
    }
    Some(docker_properties(&row, manifest.as_ref(), config.as_ref()))
}

/// The child manifest digests of a stored index.
pub async fn index_children(state: &SharedState, repo_id: Uuid, digest: &str) -> Vec<String> {
    let Some(storage) = backend(state, repo_id).await else {
        return Vec::new();
    };
    let known = manifest_sizes(state, repo_id, &[digest.to_string()])
        .await
        .get(digest)
        .copied();
    match small_object(storage.as_ref(), &manifest_storage_key(digest), known).await {
        Some(b) => extract_child_digests(&b),
        None => Vec::new(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(name: &str, tag: &str, ct: &str) -> TagRow {
        TagRow {
            name: name.into(),
            tag: tag.into(),
            digest: "sha256:abc".into(),
            content_type: ct.into(),
            updated: chrono::Utc::now(),
        }
    }

    const MAN: &str = "application/vnd.oci.image.manifest.v1+json";
    const IDX: &str = "application/vnd.oci.image.index.v1+json";
    const LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";

    #[test]
    fn container_formats_are_the_oci_family() {
        assert!(is_container_format("docker"));
        assert!(is_container_format("helm_oci"));
        assert!(!is_container_format("generic"));
        assert!(!is_container_format("helm"));
        assert!(!is_container_format("nope"));
    }

    #[test]
    fn layout_names() {
        assert_eq!(manifest_file(MAN), "manifest.json");
        assert_eq!(manifest_file(IDX), "list.manifest.json");
        assert_eq!(manifest_file(LIST), "list.manifest.json");
        assert_eq!(blob_file("sha256:ff"), "sha256__ff");
        let r = row("team/app", "7", MAN);
        assert_eq!(r.folder(), "team/app/7");
        assert_eq!(r.manifest_path(), "team/app/7/manifest.json");
        assert_eq!(
            row("m", "sha256:aa", MAN).manifest_path(),
            "m/sha256:aa/manifest.json"
        );
    }

    #[test]
    fn touches_folders_above_and_inside_the_tag() {
        let r = row("team/app", "7", MAN);
        for f in [
            "",
            "team",
            "team/app",
            "team/app/7",
            "team/app/7/manifest.json",
        ] {
            assert!(r.touches(f), "{f}");
        }
        for f in ["tea", "team/ap", "team/app/70", "other"] {
            assert!(!r.touches(f), "{f}");
        }
    }

    #[test]
    fn deleted_by_the_tag_folder_its_manifest_or_a_parent() {
        let r = row("team/app", "7", MAN);
        assert!(r.deleted_by("team/app/7"));
        assert!(r.deleted_by("team/app/7/manifest.json"));
        assert!(r.deleted_by("team/app"));
        assert!(r.deleted_by("team"));
        assert!(!r.deleted_by("team/app/70"));
        assert!(!r.deleted_by("team/app/7/sha256__x"));
        assert!(!r.deleted_by("team/ap"));
    }

    #[test]
    fn docker_properties_from_manifest_and_config() {
        let r = TagRow {
            digest: "sha256:0123".into(),
            ..row("team/app", "7", MAN)
        };
        let manifest = json!({"config": {"mediaType": "application/vnd.cncf.helm.config.v1+json"}});
        let config = json!({"os": "linux", "architecture": "arm64",
            "config": {"Labels": {"org.example.x": "v", "n": 1}}});
        let p = docker_properties(&r, Some(&manifest), Some(&config));
        let one = |k: &str| p.get(k).map(|v| v[0].as_str());
        assert_eq!(one("docker.repoName"), Some("team/app"));
        assert_eq!(one("docker.manifest"), Some("7"));
        assert_eq!(one("docker.manifest.digest"), Some("sha256:0123"));
        assert_eq!(one("docker.manifest.type"), Some(MAN));
        assert_eq!(one("sha256"), Some("0123"));
        assert_eq!(one("docker.os"), Some("linux"));
        assert_eq!(one("docker.architecture"), Some("arm64"));
        assert_eq!(one("docker.label.org.example.x"), Some("v"));
        assert_eq!(one("docker.label.n"), None);
        assert_eq!(
            one("oci.artifact.type"),
            Some("application/vnd.cncf.helm.config.v1+json")
        );
        let with_type = json!({"artifactType": "a/b", "config": {"mediaType": "c/d"}});
        let p = docker_properties(&r, Some(&with_type), None);
        assert_eq!(p["oci.artifact.type"], vec!["a/b".to_string()]);
        assert!(!p.contains_key("docker.os"));
    }

    /// A backend whose `get` must never run, reporting `size` from metadata
    /// and streaming `chunks` of 1 MiB.
    struct Sized {
        size: Option<u64>,
        chunks: usize,
    }

    #[async_trait::async_trait]
    impl StorageBackend for Sized {
        async fn put(&self, _: &str, _: bytes::Bytes) -> crate::error::Result<()> {
            Ok(())
        }
        async fn get(&self, _: &str) -> crate::error::Result<bytes::Bytes> {
            panic!("a capped read must not load the whole object");
        }
        async fn exists(&self, _: &str) -> crate::error::Result<bool> {
            Ok(true)
        }
        async fn delete(&self, _: &str) -> crate::error::Result<()> {
            Ok(())
        }
        async fn put_stream(
            &self,
            key: &str,
            stream: futures::stream::BoxStream<'static, crate::error::Result<bytes::Bytes>>,
        ) -> crate::error::Result<crate::storage::PutStreamResult> {
            crate::storage::buffered_put_stream_fallback(self, key, stream).await
        }
        async fn stored_size(&self, _: &str) -> crate::error::Result<Option<u64>> {
            Ok(self.size)
        }
        async fn get_stream(
            &self,
            _: &str,
        ) -> crate::error::Result<
            futures::stream::BoxStream<'static, crate::error::Result<bytes::Bytes>>,
        > {
            let chunks = (0..self.chunks).map(|_| Ok(bytes::Bytes::from(vec![b'x'; 1 << 20])));
            Ok(Box::pin(futures::stream::iter(chunks)))
        }
    }

    #[test]
    fn a_recorded_size_over_the_cap_is_refused() {
        assert!(within_cap(None));
        assert!(within_cap(Some(0)));
        assert!(within_cap(Some(BODY_CAP as i64)));
        assert!(!within_cap(Some(BODY_CAP as i64 + 1)));
        assert!(!within_cap(Some(5 * 1024 * 1024 * 1024)));
        assert!(!within_cap(Some(-1)));
    }

    #[tokio::test]
    async fn a_large_blob_is_never_loaded() {
        // Recorded size over the cap: refused before the backend is asked.
        let huge = Sized {
            size: None,
            chunks: 10_000,
        };
        assert!(small_object(&huge, "k", Some(5 << 30)).await.is_none());
        // Object metadata over the cap.
        let meta = Sized {
            size: Some(5 << 30),
            chunks: 10_000,
        };
        assert!(small_object(&meta, "k", None).await.is_none());
        // Unknown and misrecorded sizes: the stream stops at the cap.
        let unknown = Sized {
            size: None,
            chunks: 10_000,
        };
        assert!(small_object(&unknown, "k", Some(10)).await.is_none());
        assert!(small_object(&unknown, "k", None).await.is_none());
        // Within the cap: read whole.
        let small = Sized {
            size: Some(2 << 20),
            chunks: 2,
        };
        let body = small_object(&small, "k", Some(2 << 20)).await.unwrap();
        assert_eq!(body.len(), 2 << 20);
    }

    #[test]
    fn only_manifests_and_blobs_in_a_folder_may_be_files() {
        assert!(may_be_file("team/app/7/manifest.json"));
        assert!(may_be_file("team/app/7/list.manifest.json"));
        assert!(may_be_file("team/app/7/sha256__ab"));
        for folder in ["", "team", "team/app", "team/app/7", "manifest.json"] {
            assert!(!may_be_file(folder), "{folder}");
        }
    }

    #[test]
    fn folder_children_are_the_next_name_segment_and_the_image_tags() {
        let names: Vec<String> = ["eagle/x", "lvmit/app", "lvmit/app/sub", "lvmit/web", "solo"]
            .map(String::from)
            .to_vec();
        let at_root = folder_children_of("", &names, &[]);
        assert_eq!(
            at_root,
            vec![
                ("eagle".to_string(), true),
                ("lvmit".to_string(), true),
                ("solo".to_string(), true)
            ]
        );
        let lvmit: Vec<String> = names[1..4].to_vec();
        assert_eq!(
            folder_children_of("lvmit", &lvmit, &[]),
            vec![("app".to_string(), true), ("web".to_string(), true)]
        );
        // An image with tags and a nested image: both are folders.
        let tags = ["1.0".to_string(), "latest".to_string()];
        assert_eq!(
            folder_children_of("lvmit/app", &["lvmit/app/sub".to_string()], &tags),
            vec![
                ("1.0".to_string(), true),
                ("latest".to_string(), true),
                ("sub".to_string(), true)
            ]
        );
        // A name equal to the folder adds no empty child.
        assert!(folder_children_of("solo", &["solo".to_string()], &[]).is_empty());
    }

    /// The root and namespace listings come from names and tags alone, and a
    /// tag folder (whose files need its manifest) is left to [`files`].
    #[tokio::test]
    async fn folder_children_reads_names_and_tags_from_the_registry() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
            return;
        };
        for (name, tag) in [
            ("ns/app", "1.0"),
            ("ns/app", "2.0"),
            ("ns/web", "latest"),
            ("top", "x"),
        ] {
            arsenal_store::query(
                "INSERT INTO oci_tags (repository_id, name, tag, manifest_digest, manifest_content_type) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(fx.repo_id)
            .bind(name)
            .bind(tag)
            .bind(format!("sha256:{}", "c".repeat(64)))
            .bind(MAN)
            .execute(&fx.pool)
            .await
            .expect("seed oci tag");
        }
        let names = |v: Option<Vec<(String, bool)>>| {
            v.map(|c| c.into_iter().map(|(n, _)| n).collect::<Vec<_>>())
        };
        assert_eq!(
            names(folder_children(&fx.state, fx.repo_id, "").await),
            Some(vec!["ns".to_string(), "top".to_string()])
        );
        assert_eq!(
            names(folder_children(&fx.state, fx.repo_id, "ns").await),
            Some(vec!["app".to_string(), "web".to_string()])
        );
        assert_eq!(
            names(folder_children(&fx.state, fx.repo_id, "ns/app").await),
            Some(vec!["1.0".to_string(), "2.0".to_string()])
        );
        assert_eq!(
            folder_children(&fx.state, fx.repo_id, "ns/app/1.0").await,
            None
        );
        assert_eq!(folder_children(&fx.state, fx.repo_id, "nope").await, None);
        assert_eq!(counts(&fx.state, fx.repo_id).await, Some((3, 4)));
        let _ = arsenal_store::query("DELETE FROM oci_tags WHERE repository_id = $1")
            .bind(fx.repo_id)
            .execute(&fx.pool)
            .await;
        fx.teardown().await;
    }

    #[tokio::test]
    async fn read_capped_stops_at_the_cap_and_on_errors() {
        let ok = |n: usize| Ok::<_, crate::error::AppError>(bytes::Bytes::from(vec![0u8; n]));
        let exact = futures::stream::iter(vec![ok(3), ok(3)]);
        assert_eq!(read_capped(exact, 6).await.unwrap().len(), 6);
        let over = futures::stream::iter(vec![ok(3), ok(4)]);
        assert!(read_capped(over, 6).await.is_none());
        let failed = futures::stream::iter(vec![
            ok(1),
            Err(crate::error::AppError::Internal("boom".into())),
        ]);
        assert!(read_capped(failed, 6).await.is_none());
    }
}
