//! Archives in generic repositories (plan task 8.1; REQ-XRAY-DATA-092).
//!
//! The native scanners do not look inside a `.zip` or a compressed tarball
//! stored in a generic repository, so [`inventory`] walks it: archives inside
//! the archive are opened in turn (up to [`MAX_DEPTH`] levels), and every
//! package file found on the way (an npm tarball, a Python wheel, a Maven jar)
//! becomes a [`Nested`] component with its path inside the archive. The walk
//! is bounded by [`MAX_ENTRY`] per file and [`MAX_TOTAL`] bytes overall, so a
//! decompression bomb stops early instead of exhausting memory.
//!
//! Supported forms: `.zip` (and `.aar`), `.tar`, `.tar.gz`/`.tgz`,
//! `.tar.bz2`/`.tbz2`, `.tar.xz`/`.txz`, `.tar.lzma` and `.tar.zst`. The other
//! forms supportedTechnologies lists (`.7z`, `.rar`, `.iso`, ...) are not
//! opened.

use std::io::{Cursor, Read};

use serde_json::Value;

use crate::compat::scan::findings::{component_id, license_keys, pom_licenses, ComponentId};
use crate::compat::scan::license_text;

/// Archives are opened this many levels deep (the stored file is level 1).
pub const MAX_DEPTH: usize = 4;
/// The largest single entry read into memory.
pub const MAX_ENTRY: u64 = 64 * 1024 * 1024;
/// The most bytes one walk reads out of archives, all levels together.
pub const MAX_TOTAL: u64 = 256 * 1024 * 1024;
/// The most entries one walk visits, all levels together.
pub const MAX_ENTRIES: usize = 100_000;
/// The largest metadata file (`package.json`, `METADATA`, a pom) read.
const META_LIMIT: u64 = 1024 * 1024;

/// The container format of an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarLzma,
    TarZst,
}

/// The archive kind a file name names, if it is one this module opens.
pub fn kind_of(name: &str) -> Option<Kind> {
    let n = name.to_ascii_lowercase();
    let ends = |s: &[&str]| s.iter().any(|e| n.ends_with(e));
    Some(if ends(&[".zip", ".aar"]) {
        Kind::Zip
    } else if ends(&[".tar.gz", ".tgz"]) {
        Kind::TarGz
    } else if ends(&[".tar.bz2", ".tbz2", ".tbz"]) {
        Kind::TarBz2
    } else if ends(&[".tar.xz", ".txz"]) {
        Kind::TarXz
    } else if ends(&[".tar.lzma", ".tlz"]) {
        Kind::TarLzma
    } else if ends(&[".tar.zst", ".tzst"]) {
        Kind::TarZst
    } else if ends(&[".tar"]) {
        Kind::Tar
    } else {
        return None;
    })
}

/// A package found inside an archive.
#[derive(Debug, Clone, PartialEq)]
pub struct Nested {
    /// The path below the archive, `/` between levels
    /// (`lodash-4.17.15.tgz`, `inner.zip/lib/a.jar`).
    pub path: String,
    /// The repository package type of the component (`npm`, `pypi`, `maven`).
    pub pkg_type: &'static str,
    /// The package name as its feed knows it (`lodash`, `@s/a`, `g:a`).
    pub name: String,
    pub version: String,
    pub id: ComponentId,
    /// Licence keys; empty when unknown.
    pub licenses: Vec<String>,
}

/// What is left to read in one walk.
struct Budget {
    bytes: u64,
    entries: usize,
}

impl Budget {
    /// Takes one entry of `size` bytes out of the budget, if it fits.
    fn take(&mut self, size: u64) -> bool {
        if self.entries == 0 || size > MAX_ENTRY || size > self.bytes {
            return false;
        }
        self.entries -= 1;
        self.bytes -= size;
        true
    }
}

/// The packages inside the archive `file_name` with the content `bytes`, in
/// the order they were found. Not an archive, or unreadable → empty.
pub fn inventory(file_name: &str, bytes: &[u8]) -> Vec<Nested> {
    let Some(kind) = kind_of(file_name) else {
        return Vec::new();
    };
    let mut budget = Budget {
        bytes: MAX_TOTAL,
        entries: MAX_ENTRIES,
    };
    let mut out = Vec::new();
    walk("", kind, bytes, 1, &mut budget, &mut out);
    out
}

/// Whether an entry is worth reading: a package file or a nested archive.
fn wanted(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    kind_of(&n).is_some()
        || crate::compat::scan::inventory::sbom::kind_of(&n).is_some()
        || [".whl", ".jar", ".war", ".ear"]
            .iter()
            .any(|e| n.ends_with(e))
}

/// Cleans an entry path (`./a/b` → `a/b`); directories and empty names → `None`.
fn entry_name(raw: &str) -> Option<String> {
    let n = raw.trim_start_matches("./").trim_start_matches('/');
    (!n.is_empty() && !n.ends_with('/')).then(|| n.to_string())
}

fn walk(
    prefix: &str,
    kind: Kind,
    bytes: &[u8],
    depth: usize,
    budget: &mut Budget,
    out: &mut Vec<Nested>,
) {
    let entries = match kind {
        Kind::Zip => zip_entries(bytes, budget),
        _ => match decoder(kind, bytes) {
            Some(r) => tar_entries(r, budget),
            None => Vec::new(),
        },
    };
    for (name, data) in entries {
        let path = format!("{prefix}{name}");
        if let Some(n) = package(&path, &data) {
            out.push(n);
        } else if crate::compat::scan::inventory::sbom::kind_of(&name).is_some() {
            // An SBOM inside the archive (plan task 8.4).
            out.extend(crate::compat::scan::inventory::sbom::inventory(
                &format!("{path}/"),
                &name,
                &data,
            ));
        } else if depth < MAX_DEPTH {
            if let Some(k) = kind_of(&name) {
                walk(&format!("{path}/"), k, &data, depth + 1, budget, out);
            }
        }
    }
}

/// The decompressing reader of a tarball kind.
fn decoder<'a>(kind: Kind, bytes: &'a [u8]) -> Option<Box<dyn Read + 'a>> {
    Some(match kind {
        Kind::Tar => Box::new(bytes),
        Kind::TarGz => Box::new(flate2::read::GzDecoder::new(bytes)),
        Kind::TarBz2 => Box::new(bzip2::read::BzDecoder::new(bytes)),
        Kind::TarXz => Box::new(xz2::read::XzDecoder::new(bytes)),
        Kind::TarLzma => {
            let stream = xz2::stream::Stream::new_lzma_decoder(u64::MAX).ok()?;
            Box::new(xz2::read::XzDecoder::new_stream(bytes, stream))
        }
        Kind::TarZst => Box::new(zstd::stream::read::Decoder::new(bytes).ok()?),
        Kind::Zip => return None,
    })
}

/// The wanted entries of a tarball with their content.
fn tar_entries(reader: Box<dyn Read + '_>, budget: &mut Budget) -> Vec<(String, Vec<u8>)> {
    let mut archive = tar::Archive::new(reader);
    let Ok(entries) = archive.entries() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries {
        let Ok(mut entry) = entry else { break };
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let Some(name) = entry
            .path()
            .ok()
            .and_then(|p| entry_name(&p.to_string_lossy()))
        else {
            continue;
        };
        if !wanted(&name) || !budget.take(entry.size()) {
            continue;
        }
        let mut data = Vec::new();
        if (&mut entry).take(MAX_ENTRY).read_to_end(&mut data).is_ok() {
            out.push((name, data));
        }
    }
    out
}

/// The wanted entries of a zip with their content.
fn zip_entries(bytes: &[u8], budget: &mut Budget) -> Vec<(String, Vec<u8>)> {
    let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(bytes)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let Ok(file) = zip.by_index(i) else { continue };
        if file.is_dir() {
            continue;
        }
        let Some(name) = file.name().ok().and_then(|n| entry_name(&n)) else {
            continue;
        };
        let size = file.size();
        if !wanted(&name) || !budget.take(size) {
            continue;
        }
        // Never past the declared (budgeted) size: a zip may lie about it.
        let mut data = Vec::new();
        if file
            .take(size.min(MAX_ENTRY))
            .read_to_end(&mut data)
            .is_ok()
        {
            out.push((name, data));
        }
    }
    out
}

/// The package a file is, if it is one this module recognises.
fn package(path: &str, data: &[u8]) -> Option<Nested> {
    let n = path.to_ascii_lowercase();
    if n.ends_with(".tgz") || n.ends_with(".tar.gz") {
        npm_package(path, data)
    } else if n.ends_with(".whl") {
        wheel_package(path, data)
    } else if n.ends_with(".jar") || n.ends_with(".war") || n.ends_with(".ear") {
        maven_package(path, data)
    } else {
        None
    }
}

/// Reads the first file of a gzipped tarball whose path satisfies `pick`.
fn tgz_file(data: &[u8], pick: impl Fn(&str) -> bool) -> Option<Vec<u8>> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data));
    for entry in archive.entries().ok()? {
        let Ok(mut entry) = entry else { break };
        let Some(name) = entry
            .path()
            .ok()
            .and_then(|p| entry_name(&p.to_string_lossy()))
        else {
            continue;
        };
        if pick(&name) {
            let mut buf = Vec::new();
            (&mut entry).take(META_LIMIT).read_to_end(&mut buf).ok()?;
            return Some(buf);
        }
    }
    None
}

/// The first file of a zip whose path satisfies `pick`, with its path.
fn zip_file(data: &[u8], pick: impl Fn(&str) -> bool) -> Option<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).ok()?;
    let name = zip
        .file_names()
        .filter_map(Result::ok)
        .find(|n| pick(n))?
        .into_owned();
    let file = zip.by_name(&name).ok()?;
    let mut buf = Vec::new();
    file.take(META_LIMIT).read_to_end(&mut buf).ok()?;
    Some((name, buf))
}

/// An npm tarball: `<dir>/package.json` one level down (`package/` by
/// convention) with a name and a version.
fn npm_package(path: &str, data: &[u8]) -> Option<Nested> {
    let raw = tgz_file(data, |n| {
        let mut parts = n.split('/');
        matches!(
            (parts.next(), parts.next(), parts.next()),
            (Some(_), Some("package.json"), None)
        )
    })?;
    let doc: Value = serde_json::from_slice(&raw).ok()?;
    let name = doc.get("name")?.as_str()?.trim();
    let version = doc.get("version")?.as_str()?.trim();
    if name.is_empty() || version.is_empty() {
        return None;
    }
    let id = match name.strip_prefix('@').and_then(|s| s.split_once('/')) {
        Some((scope, n)) => component_id("npm", Some(scope), n, version),
        None => component_id("npm", None, name, version),
    };
    let mut declared = Vec::new();
    for key in ["license", "licenses"] {
        if let Some(v) = doc.get(key) {
            declared = license_keys(v);
            if !declared.is_empty() {
                break;
            }
        }
    }
    let licenses = license_text::merge(declared, &license_text::npm_license_texts(data));
    Some(Nested {
        path: path.to_string(),
        pkg_type: "npm",
        name: name.to_string(),
        version: version.to_string(),
        id,
        licenses,
    })
}

/// The `Key: value` headers of a core-metadata file, up to the body.
fn metadata_headers(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect()
}

/// A Python wheel: `<name>.dist-info/METADATA`.
fn wheel_package(path: &str, data: &[u8]) -> Option<Nested> {
    let (_, raw) = zip_file(data, |n| {
        n.ends_with(".dist-info/METADATA") && n.matches('/').count() == 1
    })?;
    let text = String::from_utf8_lossy(&raw);
    let headers = metadata_headers(&text);
    let get = |k: &str| {
        headers
            .iter()
            .find(|(h, _)| h.eq_ignore_ascii_case(k))
            .map(|(_, v)| *v)
            .filter(|v| !v.is_empty())
    };
    let name = get("Name")?;
    let version = get("Version")?;
    let mut licenses = get("License-Expression")
        .or_else(|| get("License").filter(|l| !l.contains('\n') && l.len() < 100))
        .map(|l| license_keys(&Value::String(l.to_string())))
        .unwrap_or_default();
    if licenses.is_empty() {
        let classifiers: Vec<Value> = headers
            .iter()
            .filter(|(h, v)| h.eq_ignore_ascii_case("Classifier") && v.starts_with("License ::"))
            .map(|(_, v)| Value::String(v.to_string()))
            .collect();
        licenses = license_keys(&Value::Array(classifiers));
    }
    let id = component_id("pypi", None, name, version);
    let feed_name = id
        .short
        .rsplit_once(':')
        .map_or(name.to_string(), |(n, _)| n.to_string());
    Some(Nested {
        path: path.to_string(),
        pkg_type: "pypi",
        name: feed_name,
        version: version.to_string(),
        id,
        licenses,
    })
}

/// The `key=value` lines of a Java properties file.
fn properties(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#') && !l.starts_with('!'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect()
}

/// A Maven jar: `META-INF/maven/<g>/<a>/pom.properties`, with the licences
/// of the `pom.xml` beside it.
fn maven_package(path: &str, data: &[u8]) -> Option<Nested> {
    let (props_path, raw) = zip_file(data, |n| {
        n.starts_with("META-INF/maven/") && n.ends_with("/pom.properties")
    })?;
    let text = String::from_utf8_lossy(&raw);
    let props = properties(&text);
    let get = |k: &str| {
        props
            .iter()
            .find(|(p, _)| *p == k)
            .map(|(_, v)| *v)
            .filter(|v| !v.is_empty())
    };
    let (g, a, v) = (get("groupId")?, get("artifactId")?, get("version")?);
    let pom = props_path.replace("/pom.properties", "/pom.xml");
    let licenses = zip_file(data, |n| n == pom)
        .map(|(_, p)| pom_licenses(&String::from_utf8_lossy(&p)))
        .unwrap_or_default();
    Some(Nested {
        path: path.to_string(),
        pkg_type: "maven",
        name: format!("{g}:{a}"),
        version: v.to_string(),
        id: component_id("maven", Some(g), a, v),
        licenses,
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
