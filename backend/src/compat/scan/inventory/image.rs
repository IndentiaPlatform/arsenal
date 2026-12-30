//! Container images (plan task 8.3; REQ-XRAY-DATA-094, 109).
//!
//! The registry stores an image manifest as the artifact
//! `v2/<image>/manifests/<tag>`; Xray names it `<image>/<tag>/manifest.json`
//! ([`stored_path`], [`wire_path`]). The native image scan reports the
//! vulnerabilities but neither the layer of a package nor the packages
//! without one, so [`inventory`] reads the layers itself: the Alpine package
//! database (`lib/apk/db/installed`, release from `etc/alpine-release`) and
//! model files (by the REQ-XRAY-DATA-093 extensions). Each becomes a
//! [`Nested`] component whose path starts with the layer
//! (`sha256__<hex>.tar.gz/3.10:busybox:1.30.1-r5`,
//! `sha256__<hex>.tar.gz/opt/model.pkl`).
//!
//! Every read is bounded: [`MAX_LAYER`] per compressed layer, [`MAX_FILE`]
//! per file read out of a layer.

use std::collections::BTreeMap;
use std::io::Read;

use serde_json::Value;
use sha2::Digest as _;

use crate::compat::oci_storage::{LIST_MANIFEST_FILE, MANIFEST_FILE};
use crate::compat::scan::findings::{normalize_license, ComponentId};
use crate::compat::scan::inventory::archive::Nested;
use crate::compat::scan::inventory::model;

/// The repository package type of an Alpine package.
pub const ALPINE: &str = "alpine";
/// The Alpine package database inside a layer.
pub const APK_DB: &str = "lib/apk/db/installed";
/// The Alpine release file inside a layer.
const ALPINE_RELEASE: &str = "etc/alpine-release";
/// The largest compressed layer opened.
pub const MAX_LAYER: u64 = 256 * 1024 * 1024;
/// The largest file read out of a layer (the package database, a model).
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

/// `(image, reference)` of a stored manifest path `v2/<image>/manifests/<ref>`.
pub fn manifest_ref(stored: &str) -> Option<(&str, &str)> {
    let rest = stored.trim_matches('/').strip_prefix("v2/")?;
    let (image, reference) = rest.rsplit_once("/manifests/")?;
    (!image.is_empty() && !reference.is_empty() && !reference.contains('/'))
        .then_some((image, reference))
}

/// The stored path of an Xray manifest path: `<image>/<tag>/manifest.json`
/// (or `list.manifest.json`) → `v2/<image>/manifests/<tag>`.
pub fn stored_path(wire: &str) -> Option<String> {
    let wire = wire.trim_matches('/');
    let dir = wire
        .strip_suffix(&format!("/{LIST_MANIFEST_FILE}"))
        .or_else(|| wire.strip_suffix(&format!("/{MANIFEST_FILE}")))?;
    let (image, tag) = dir.rsplit_once('/')?;
    (!image.is_empty() && !tag.is_empty()).then(|| format!("v2/{image}/manifests/{tag}"))
}

/// The Xray path of a stored artifact path: a manifest's
/// `<image>/<tag>/manifest.json`, anything else unchanged. `content_type`
/// picks `list.manifest.json` for an index.
pub fn wire_path(stored: &str, content_type: Option<&str>) -> String {
    match manifest_ref(stored) {
        Some((image, tag)) => {
            let file =
                content_type.map_or(MANIFEST_FILE, crate::compat::oci_storage::manifest_file);
            format!("{image}/{tag}/{file}")
        }
        None => stored.to_string(),
    }
}

/// The paths an Xray path may be stored under, the given one first.
pub fn candidates(path: &str) -> Vec<String> {
    let path = path.trim_matches('/').to_string();
    match stored_path(&path) {
        Some(s) => vec![path, s],
        None => vec![path],
    }
}

/// The root component of an image: `docker://<image>:<tag>`.
pub fn root(image: &str, tag: &str) -> ComponentId {
    ComponentId {
        scheme: format!("docker://{image}:{tag}"),
        short: format!("{image}:{tag}"),
        purl: format!("pkg:docker/{image}@{tag}"),
    }
}

/// The layer digests of an image manifest, base layer first (none for an
/// index or a body that does not parse).
pub fn layers(manifest: &[u8]) -> Vec<String> {
    let Ok(v) = serde_json::from_slice::<Value>(manifest) else {
        return Vec::new();
    };
    v.get("layers")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|l| l.get("digest").and_then(Value::as_str))
                .filter(|d| d.starts_with("sha256:"))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The Artifactory file of a layer in its tag folder, as Xray names it in an
/// impact path: `sha256__<hex>.tar.gz`.
pub fn layer_file(digest: &str) -> String {
    format!("{}.tar.gz", digest.replacen(':', "__", 1))
}

/// One Alpine package of the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Apk {
    pub name: String,
    pub version: String,
    /// The `L:` field split into licence keys.
    pub licenses: Vec<String>,
}

/// The packages of an Alpine package database (`P:`/`V:`/`L:` records
/// separated by blank lines).
pub fn parse_apk_db(text: &str) -> Vec<Apk> {
    let mut out = Vec::new();
    let mut cur: (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut flush = |cur: &mut (Option<String>, Option<String>, Option<String>)| {
        if let (Some(n), Some(v)) = (cur.0.take(), cur.1.take()) {
            out.push(Apk {
                name: n,
                version: v,
                licenses: apk_licenses(cur.2.as_deref().unwrap_or("")),
            });
        }
        *cur = (None, None, None);
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            flush(&mut cur);
            continue;
        }
        match line.split_once(':') {
            Some(("P", v)) => cur.0 = Some(v.trim().to_string()),
            Some(("V", v)) => cur.1 = Some(v.trim().to_string()),
            Some(("L", v)) => cur.2 = Some(v.trim().to_string()),
            _ => {}
        }
    }
    flush(&mut cur);
    out
}

/// The licence keys of an apk `L:` field (`GPL-2.0-only`, `MIT BSD`,
/// `MIT AND Zlib`).
pub fn apk_licenses(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in raw.split_whitespace() {
        if matches!(t.to_ascii_uppercase().as_str(), "AND" | "OR" | "WITH") {
            continue;
        }
        let t = t.trim_matches(['(', ')']);
        let key = normalize_license(t).unwrap_or_else(|| t.to_string());
        if !key.is_empty() && !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

/// `3.10` of an `etc/alpine-release` body (`3.10.9`).
pub fn alpine_release(text: &str) -> Option<String> {
    let v = text.lines().next()?.trim();
    let mut parts = v.split('.');
    let major = parts.next().filter(|p| !p.is_empty())?;
    Some(match parts.next() {
        Some(minor) => format!("{major}.{minor}"),
        None => major.to_string(),
    })
}

/// The component of an Alpine package of `release`.
pub fn apk_component(release: &str, name: &str, version: &str) -> ComponentId {
    let short = format!("{release}:{name}:{version}");
    ComponentId {
        scheme: format!("alpine://{short}"),
        short,
        purl: format!("pkg:alpine/alpine/{name}@{version}"),
    }
}

/// The component of a model file found inside an image:
/// `model://<format>:<file>:<sha256>`.
pub fn model_component(file: &str, sha256: &str) -> Option<ComponentId> {
    let m = model::identify(file, sha256)?;
    Some(ComponentId {
        scheme: format!("model://{}", m.short),
        short: m.short,
        purl: m.purl,
    })
}

/// The `component_physical_paths` of a component found in a layer: the
/// package database for an Alpine package, the file itself for a model.
pub fn physical_path(pkg_type: &str, path: &str) -> Option<String> {
    let (layer, _) = path.split_once('/')?;
    if !layer.starts_with("sha256__") {
        return None;
    }
    Some(if pkg_type == ALPINE {
        format!("{layer}/{APK_DB}")
    } else {
        path.to_string()
    })
}

/// What one layer holds of interest.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LayerContent {
    pub apk_db: Option<String>,
    pub release: Option<String>,
    /// `(path in the layer, sha256)` of each model file.
    pub models: Vec<(String, String)>,
}

/// A layer decompressed (gzip, zstd or plain tar, by magic bytes).
fn layer_reader(bytes: &[u8]) -> Option<Box<dyn Read + '_>> {
    Some(match bytes {
        [0x1f, 0x8b, ..] => Box::new(flate2::read::GzDecoder::new(bytes)),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => Box::new(zstd::stream::read::Decoder::new(bytes).ok()?),
        _ => Box::new(bytes),
    })
}

/// Read the file of `entry` when it is no larger than [`MAX_FILE`].
fn read_entry<R: Read>(entry: &mut tar::Entry<'_, R>) -> Option<Vec<u8>> {
    if entry.header().size().ok()? > MAX_FILE {
        return None;
    }
    let mut buf = Vec::new();
    entry.take(MAX_FILE).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// The package database, release file and model files of one layer.
pub fn read_layer(bytes: &[u8]) -> LayerContent {
    let mut out = LayerContent::default();
    let Some(reader) = layer_reader(bytes) else {
        return out;
    };
    let mut archive = tar::Archive::new(reader);
    let Ok(entries) = archive.entries() else {
        return out;
    };
    for entry in entries {
        let Ok(mut entry) = entry else { break };
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let Ok(path) = entry.path() else { continue };
        let path = path.to_string_lossy().trim_start_matches("./").to_string();
        let file = path.rsplit('/').next().unwrap_or(&path).to_string();
        if path == APK_DB {
            out.apk_db = read_entry(&mut entry).map(|b| String::from_utf8_lossy(&b).into_owned());
        } else if path == ALPINE_RELEASE {
            out.release =
                read_entry(&mut entry).and_then(|b| alpine_release(&String::from_utf8_lossy(&b)));
        } else if model::format_of(&file).is_some() {
            if let Some(b) = read_entry(&mut entry) {
                out.models
                    .push((path, hex::encode(sha2::Sha256::digest(&b))));
            }
        }
    }
    out
}

/// The components of an image from its layers' contents, base layer first:
/// each Alpine package of the top-most database, placed in the first layer
/// whose database lists it, and each model file in its layer.
pub fn components(layers: &[(String, LayerContent)]) -> Vec<Nested> {
    let release = layers
        .iter()
        .rev()
        .find_map(|(_, c)| c.release.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let dbs: Vec<(&str, Vec<Apk>)> = layers
        .iter()
        .filter_map(|(d, c)| c.apk_db.as_deref().map(|db| (d.as_str(), parse_apk_db(db))))
        .collect();
    let mut out: Vec<Nested> = Vec::new();
    if let Some((_, top)) = dbs.last() {
        let mut seen: BTreeMap<(String, String), ()> = BTreeMap::new();
        for p in top {
            if seen
                .insert((p.name.clone(), p.version.clone()), ())
                .is_some()
            {
                continue;
            }
            let layer = dbs
                .iter()
                .find(|(_, db)| {
                    db.iter()
                        .any(|q| q.name == p.name && q.version == p.version)
                })
                .map_or(dbs[dbs.len() - 1].0, |(d, _)| *d);
            let id = apk_component(&release, &p.name, &p.version);
            out.push(Nested {
                path: format!("{}/{}", layer_file(layer), id.short),
                pkg_type: ALPINE,
                name: p.name.clone(),
                version: p.version.clone(),
                id,
                licenses: p.licenses.clone(),
            });
        }
    }
    for (digest, c) in layers {
        for (path, sha) in &c.models {
            let file = path.rsplit('/').next().unwrap_or(path);
            let Some(id) = model_component(file, sha) else {
                continue;
            };
            if out.iter().any(|n| n.id.scheme == id.scheme) {
                continue;
            }
            out.push(Nested {
                path: format!("{}/{path}", layer_file(digest)),
                pkg_type: model::PKG_TYPE,
                name: file.to_string(),
                version: sha.clone(),
                id,
                licenses: vec![model::NO_LICENSE.to_string()],
            });
        }
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
