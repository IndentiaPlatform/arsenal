//! The docker/oci asset model of `/v1/assets` and `/v1/components`
//! (REQ-NEXUS-FMT-A-034).
//!
//! The native registry keeps one `artifacts` row per tagged manifest
//! (`v2/<image>/manifests/<tag>`) and its blobs in `oci_blobs`. Nexus lists
//! more assets than that:
//! - the manifest by tag, carrying the format attributes (docker:
//!   `content_digest`, `os`, `architecture`, `totalSize`; oci:
//!   `artifactType`, `content_digest`), the only asset of its component;
//! - the same manifest again at `/v2/<image>/manifests/<digest>`;
//! - every blob at `/v2/-/blobs/<digest>` (oci: `oci.content_digest`).
//!
//! The extra assets have no native row: a by-digest manifest gets a UUID v5
//! of the repository and its path, a blob the `oci_blobs` id. Their missing
//! digests are cached by sha256 ([`super::assets::complete`]).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use super::assets::AssetRow;
use super::components::docker_manifest;
use crate::api::SharedState;
use crate::compat::nexus::repos::handlers::Resolved;

/// A config blob larger than this is not read for `os`/`architecture`.
const CONFIG_MAX: i64 = 1 << 20;

/// What a parsed manifest contributes to the asset model.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ManifestFacts {
    /// The config blob digest and media type (none for an index).
    pub config: Option<(String, String)>,
    /// `artifactType`, when the manifest names one.
    pub artifact_type: Option<String>,
    /// The sum of the layer sizes.
    pub layer_bytes: i64,
    /// The media type of every blob the manifest names.
    pub media_types: Vec<(String, String)>,
}

/// The facts of the manifest document `doc`.
pub fn manifest_facts(doc: &Value) -> ManifestFacts {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let mut f = ManifestFacts {
        artifact_type: s(doc, "artifactType"),
        ..Default::default()
    };
    if let Some(c) = doc.get("config") {
        if let (Some(d), Some(mt)) = (s(c, "digest"), s(c, "mediaType")) {
            f.media_types.push((d.clone(), mt.clone()));
            f.config = Some((d, mt));
        }
    }
    for layer in doc
        .get("layers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        f.layer_bytes += layer.get("size").and_then(Value::as_i64).unwrap_or(0);
        if let (Some(d), Some(mt)) = (s(layer, "digest"), s(layer, "mediaType")) {
            f.media_types.push((d, mt));
        }
    }
    f
}

/// The format object of a manifest asset. `platform` is the config blob's
/// `(os, architecture)`, when it was read.
pub fn manifest_attributes(
    format: &str,
    digest: &str,
    facts: &ManifestFacts,
    platform: Option<(String, String)>,
) -> Value {
    if format == "oci" {
        let artifact_type = facts
            .artifact_type
            .clone()
            .or_else(|| facts.config.as_ref().map(|(_, mt)| mt.clone()));
        let mut o = serde_json::Map::new();
        if let Some(t) = artifact_type {
            o.insert("artifactType".into(), json!(t));
        }
        o.insert("content_digest".into(), json!(digest));
        return Value::Object(o);
    }
    let mut o = serde_json::Map::new();
    o.insert("content_digest".into(), json!(digest));
    if let Some((os, arch)) = platform {
        o.insert("os".into(), json!(os));
        o.insert("architecture".into(), json!(arch));
    }
    if facts.config.is_some() {
        o.insert(
            "totalSize".into(),
            json!(format!("{} B", facts.layer_bytes)),
        );
    }
    Value::Object(o)
}

/// The format object of a blob asset.
pub fn blob_attributes(format: &str, digest: &str) -> Value {
    if format == "oci" {
        json!({ "content_digest": digest })
    } else {
        json!({})
    }
}

/// `sha256:<hex>` of a native row's checksum.
fn prefixed(hex: &str) -> String {
    let hex = hex.trim();
    if hex.starts_with("sha256:") {
        hex.to_string()
    } else {
        format!("sha256:{hex}")
    }
}

/// `(os, architecture)` of a config blob document.
pub fn platform_of(config: &Value) -> Option<(String, String)> {
    let os = config.get("os")?.as_str()?;
    let arch = config.get("architecture")?.as_str()?;
    Some((os.to_string(), arch.to_string()))
}

#[derive(arsenal_store::FromRow)]
struct BlobRow {
    id: Uuid,
    digest: String,
    size_bytes: i64,
    storage_key: String,
    created_at: DateTime<Utc>,
}

/// The asset row of the blob `b` (by the pattern of a manifest row `like`).
fn blob_row(
    format: &str,
    b: &BlobRow,
    media: Option<&String>,
    like: Option<&AssetRow>,
) -> AssetRow {
    AssetRow {
        id: b.id,
        path: format!("v2/-/blobs/{}", b.digest),
        name: b.digest.clone(),
        version: None,
        size_bytes: b.size_bytes,
        checksum_sha256: b.digest.trim_start_matches("sha256:").to_string(),
        checksum_md5: None,
        checksum_sha1: None,
        checksum_sha512: None,
        content_type: media
            .cloned()
            .unwrap_or_else(|| "application/octet-stream".to_string()),
        storage_key: b.storage_key.clone(),
        created_at: b.created_at,
        updated_at: b.created_at,
        uploader: like.and_then(|l| l.uploader.clone()),
        uploader_ip: like.and_then(|l| l.uploader_ip.clone()),
        last_downloaded: None,
        attributes: Some(blob_attributes(format, &b.digest)),
        search_attributes: None,
        content_addressed: true,
    }
}

/// The by-digest twin of the tagged manifest `row`.
pub fn digest_row(repository: Uuid, row: &AssetRow, image: &str) -> AssetRow {
    let path = format!("v2/{image}/manifests/{}", prefixed(&row.checksum_sha256));
    AssetRow {
        id: Uuid::new_v5(&repository, path.as_bytes()),
        name: format!("{image}:{}", prefixed(&row.checksum_sha256)),
        version: Some(prefixed(&row.checksum_sha256)),
        path,
        search_attributes: None,
        content_addressed: true,
        ..row.clone()
    }
}

/// `rows` (the native manifest rows of `r`) as Nexus lists them: with the
/// format attributes, the by-digest manifests and the blobs, by path.
pub(crate) async fn asset_rows(
    state: &SharedState,
    r: &Resolved,
    rows: Vec<AssetRow>,
) -> arsenal_store::Result<Vec<AssetRow>> {
    let blobs: Vec<BlobRow> = arsenal_store::query_as(
        "SELECT id, digest, size_bytes, storage_key, created_at FROM oci_blobs \
         WHERE repository_id = $1 AND pending_delete_at IS NULL ORDER BY digest",
    )
    .bind(r.repo.id)
    .fetch_all(&state.db)
    .await?;
    let storage = state.storage_for_repo(&r.repo.storage_location()).ok();
    let by_digest: HashMap<&str, &BlobRow> = blobs.iter().map(|b| (b.digest.as_str(), b)).collect();
    let mut media: HashMap<String, String> = HashMap::new();
    let mut platforms: HashMap<String, Option<(String, String)>> = HashMap::new();
    let mut out: Vec<AssetRow> = Vec::with_capacity(rows.len() * 2 + blobs.len());
    let mut paths: HashSet<String> = rows
        .iter()
        .map(|a| a.path.trim_start_matches('/').to_string())
        .collect();
    let mut twins = Vec::new();
    for mut row in rows {
        let digest = prefixed(&row.checksum_sha256);
        let doc = match &storage {
            Some(s) => s.get(&row.storage_key).await.ok().and_then(|b| {
                row.size_bytes = b.len() as i64;
                serde_json::from_slice::<Value>(&b).ok()
            }),
            None => None,
        };
        let facts = doc.as_ref().map(manifest_facts).unwrap_or_default();
        media.extend(facts.media_types.iter().cloned());
        let mut platform = None;
        if r.format == "docker" {
            if let Some((cd, _)) = &facts.config {
                if !platforms.contains_key(cd) {
                    let read = match (&storage, by_digest.get(cd.as_str())) {
                        (Some(s), Some(b)) if b.size_bytes <= CONFIG_MAX => s
                            .get(&b.storage_key)
                            .await
                            .ok()
                            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                            .as_ref()
                            .and_then(platform_of),
                        _ => None,
                    };
                    platforms.insert(cd.clone(), read);
                }
                platform = platforms.get(cd).cloned().flatten();
            }
        }
        row.attributes = Some(manifest_attributes(&r.format, &digest, &facts, platform));
        let path = row.nexus_path();
        if let Some((image, tag)) = docker_manifest(&path) {
            if tag != digest {
                let twin = digest_row(r.repo.id, &row, image);
                if paths.insert(twin.path.clone()) {
                    twins.push(twin);
                }
            }
        } else {
            // A native by-digest row is itself content-addressed.
            row.content_addressed = path.contains("/manifests/sha256:");
        }
        out.push(row);
    }
    out.extend(twins);
    let like = out.first().cloned();
    for b in &blobs {
        out.push(blob_row(&r.format, b, media.get(&b.digest), like.as_ref()));
    }
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.id.cmp(&b.id)));
    Ok(out)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::nexus::content::assets::tests::row;

    fn doc(oci: bool) -> Value {
        let (cmt, lmt) = if oci {
            (
                "application/vnd.oci.image.config.v1+json",
                "application/vnd.oci.image.layer.v1.tar+gzip",
            )
        } else {
            (
                "application/vnd.docker.container.image.v1+json",
                "application/vnd.docker.image.rootfs.diff.tar.gzip",
            )
        };
        json!({"schemaVersion":2,
               "config":{"mediaType":cmt,"size":151,"digest":"sha256:cc"},
               "layers":[{"mediaType":lmt,"size":31,"digest":"sha256:ll"},
                         {"mediaType":lmt,"size":9,"digest":"sha256:l2"}]})
    }

    #[test]
    fn docker_manifests_carry_digest_platform_and_layer_bytes() {
        let f = manifest_facts(&doc(false));
        assert_eq!(f.layer_bytes, 40);
        assert_eq!(f.media_types.len(), 3);
        let a = manifest_attributes(
            "docker",
            "sha256:mm",
            &f,
            Some(("linux".into(), "amd64".into())),
        );
        assert_eq!(
            a,
            json!({"content_digest":"sha256:mm","os":"linux","architecture":"amd64","totalSize":"40 B"})
        );
    }

    #[test]
    fn oci_manifests_carry_the_config_media_type_as_artifact_type() {
        let f = manifest_facts(&doc(true));
        let a = manifest_attributes("oci", "sha256:mm", &f, None);
        assert_eq!(
            a,
            json!({"artifactType":"application/vnd.oci.image.config.v1+json","content_digest":"sha256:mm"})
        );
        let mut d = doc(true);
        d["artifactType"] = json!("application/x-sig");
        let a = manifest_attributes("oci", "sha256:mm", &manifest_facts(&d), None);
        assert_eq!(a["artifactType"], "application/x-sig");
    }

    #[test]
    fn an_index_has_only_its_digest() {
        let f = manifest_facts(&json!({"manifests":[]}));
        assert_eq!(
            manifest_attributes("docker", "sha256:i", &f, None),
            json!({"content_digest":"sha256:i"})
        );
    }

    #[test]
    fn blobs_are_oci_content_digests_and_empty_for_docker() {
        assert_eq!(
            blob_attributes("oci", "sha256:a"),
            json!({"content_digest":"sha256:a"})
        );
        assert_eq!(blob_attributes("docker", "sha256:a"), json!({}));
    }

    #[test]
    fn platform_needs_os_and_architecture() {
        assert_eq!(
            platform_of(&json!({"os":"linux","architecture":"arm64"})),
            Some(("linux".into(), "arm64".into()))
        );
        assert_eq!(platform_of(&json!({"os":"linux"})), None);
    }

    #[test]
    fn the_digest_twin_is_stable_and_componentless() {
        let repo = Uuid::nil();
        let tagged = row("v2/img/manifests/1.0");
        let t = digest_row(repo, &tagged, "img");
        assert_eq!(
            t.path,
            format!("v2/img/manifests/sha256:{}", "a".repeat(64))
        );
        assert_eq!(t.id, digest_row(repo, &tagged, "img").id);
        assert_ne!(t.id, tagged.id);
        assert!(t.content_addressed);
        assert_eq!(docker_manifest(&t.nexus_path()), None);
        assert_eq!(prefixed("sha256:x"), "sha256:x");
    }

    #[test]
    fn a_blob_row_is_addressed_by_digest() {
        let b = BlobRow {
            id: Uuid::nil(),
            digest: "sha256:abc".into(),
            size_bytes: 3,
            storage_key: "oci-blobs/sha256:abc".into(),
            created_at: Utc::now(),
        };
        let like = row("v2/img/manifests/1.0");
        let a = blob_row("oci", &b, None, Some(&like));
        assert_eq!(a.nexus_path(), "/v2/-/blobs/sha256:abc");
        assert_eq!(a.checksum_sha256, "abc");
        assert_eq!(a.content_type, "application/octet-stream");
        assert!(a.content_addressed);
        assert_eq!(a.attributes, Some(json!({"content_digest":"sha256:abc"})));
    }
}
