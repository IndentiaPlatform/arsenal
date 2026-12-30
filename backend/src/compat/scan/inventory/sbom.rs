//! SBOM documents in generic repositories (plan task 8.4; REQ-XRAY-DATA-096).
//!
//! A CycloneDX (`.cdx.json`, `.cdx.xml`) or SPDX 2 (`.spdx.json`) document
//! stored in a generic repository, or found inside an archive there, is
//! imported: every component with a known package URL becomes a [`Nested`]
//! component of the artifact, matched like a package found in an archive.
//! The file name decides: the same content under another name is not an SBOM
//! ([`misnamed`] reports it as not supported).
//!
//! Each component keeps its place in the document's dependency tree in its
//! path, `<prefix>/<root>/<scheme>:/<d1>/.../<dn>/<dn>` (the chain from the
//! root's direct dependency down to the component, then the component), so
//! the impact path reads `<file>//epapp:1.0/npm:/minimist:1.2.0/minimist:1.2.0`
//! and [`parent_path`] rebuilds the tree for the dependency graph.

use std::collections::HashSet;

use serde_json::Value;

use crate::compat::scan::bom_import::{self, Bom};
use crate::compat::scan::findings::name_version;
use crate::compat::scan::graph;
use crate::compat::scan::inventory::archive::Nested;

/// The most components one document contributes.
pub const MAX_COMPONENTS: usize = 5_000;

/// The SBOM document forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    CycloneDxJson,
    CycloneDxXml,
    SpdxJson,
}

/// The SBOM kind a file name names.
pub fn kind_of(name: &str) -> Option<Kind> {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".cdx.json") {
        Some(Kind::CycloneDxJson)
    } else if n.ends_with(".cdx.xml") {
        Some(Kind::CycloneDxXml)
    } else if n.ends_with(".spdx.json") {
        Some(Kind::SpdxJson)
    } else {
        None
    }
}

/// Whether a generic artifact is a JSON or XML file not named as an SBOM:
/// Xray does not scan it (`NOT_SUPPORTED`), whatever it holds.
pub fn misnamed(format: &str, path: &str) -> bool {
    let n = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    format == "generic" && (n.ends_with(".json") || n.ends_with(".xml")) && kind_of(&n).is_none()
}

/// The parsed document, if it is one of its kind.
pub fn parse(kind: Kind, bytes: &[u8]) -> Option<Bom> {
    match kind {
        Kind::CycloneDxJson => bom_import::parse_json(bytes),
        Kind::CycloneDxXml => bom_import::parse_xml(bytes),
        Kind::SpdxJson => bom_import::parse_spdx(bytes),
    }
}

/// The repository package type of an Xray scheme this module imports;
/// `None` for anything without a feed (an unknown purl type is `generic`).
fn pkg_type(scheme: &str) -> Option<&'static str> {
    Some(match scheme {
        "npm" => "npm",
        "gav" => "maven",
        "pypi" => "pypi",
        "go" => "go",
        "nuget" => "nuget",
        "gem" => "rubygems",
        "cargo" => "cargo",
        "composer" => "composer",
        "conan" => "conan",
        "conda" => "conda",
        "deb" => "debian",
        "rpm" => "rpm",
        "alpine" => "alpine",
        "cocoapods" => "cocoapods",
        "hex" => "hex",
        "pub" => "pub",
        "cran" => "cran",
        _ => return None,
    })
}

/// The components of the SBOM `file_name` (with `bytes`), their paths
/// starting with `prefix` (empty for the stored file itself, `<entry>/`
/// inside an archive). Not an SBOM, or unreadable → empty.
pub fn inventory(prefix: &str, file_name: &str, bytes: &[u8]) -> Vec<Nested> {
    let Some(bom) = kind_of(file_name).and_then(|k| parse(k, bytes)) else {
        return Vec::new();
    };
    components(prefix, &bom, file_name)
}

/// The components of `bom` in tree order, each once (its first place).
pub fn components(prefix: &str, bom: &Bom, file_name: &str) -> Vec<Nested> {
    let tree = bom_import::tree(bom, file_name);
    let label = bom.label.clone().unwrap_or_default();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut chain = Vec::new();
    walk(
        &tree["nodes"],
        &format!("{prefix}/{label}"),
        None,
        &mut chain,
        &mut seen,
        &mut out,
    );
    out
}

fn walk(
    nodes: &Value,
    head: &str,
    scheme: Option<&str>,
    chain: &mut Vec<String>,
    seen: &mut HashSet<String>,
    out: &mut Vec<Nested>,
) {
    for node in nodes.as_array().into_iter().flatten() {
        if out.len() >= MAX_COMPONENTS {
            return;
        }
        let id = node["component_id"].as_str().unwrap_or_default();
        let kept = graph::parse_id(id)
            .and_then(|(s, _, _)| pkg_type(s).map(|t| (s, t)))
            .and_then(|(s, t)| graph::component(id).map(|c| (s, t, c)));
        let Some((s, t, c)) = kept else {
            // Unknown type: not a component, its dependencies still are.
            walk(&node["nodes"], head, scheme, chain, seen, out);
            continue;
        };
        let top = scheme.unwrap_or(s);
        chain.push(c.short.clone());
        if seen.insert(c.scheme.clone()) {
            if let Some((name, version)) = name_version(&c) {
                out.push(Nested {
                    path: format!("{head}/{top}:/{}/{}", chain.join("/"), c.short),
                    pkg_type: t,
                    name,
                    version,
                    id: c,
                    licenses: Vec::new(),
                });
            }
        }
        walk(&node["nodes"], head, Some(top), chain, seen, out);
        chain.pop();
    }
}

/// The chain key of an SBOM component path: the path without its last
/// segment (`.../minimist:1.2.0/minimist:1.2.0` → `.../minimist:1.2.0`).
pub fn chain_key<'a>(path: &'a str, short: &str) -> Option<&'a str> {
    // An SBOM path starts with `/` (the stored file) or holds `//` (an
    // SBOM inside an archive); an archive entry path does neither.
    if !(path.starts_with('/') || path.contains("//")) {
        return None;
    }
    path.strip_suffix(short)?.strip_suffix('/')
}

/// The chain key the parent of an SBOM component has, if it has one: the
/// component's chain key without the component (`None` for a direct
/// dependency of the root).
pub fn parent_path<'a>(path: &'a str, short: &str) -> Option<&'a str> {
    let own = chain_key(path, short)?;
    let up = own.strip_suffix(short)?.strip_suffix('/')?;
    (!up.ends_with(":")).then_some(up)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
#[path = "sbom/tests.rs"]
mod tests;
