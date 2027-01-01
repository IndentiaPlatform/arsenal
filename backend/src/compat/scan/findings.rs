//! Native findings and packages as Xray issues, components and licences
//! (plan task 3.1).
//!
//! The native scanners write one `scan_results` row per scanner and their
//! findings into `scan_findings`/`scan_packages`. Xray shows one issue per
//! advisory and component, under a stable `XRAY-<n>` id that we mint
//! ourselves (never JFrog's numbers), with the
//! advisory's CVSS vectors and scores, CWE, publication date and references.
//!
//! - [`ingest`] turns the latest completed native scan of one artifact into
//!   `compat_xr_findings` (issue × component) and `compat_xr_components`
//!   (component ids in their three forms, licences). Duplicates across the
//!   `dependency` (OSV) and `filesystem` (Trivy) rows, and Trivy's own
//!   duplicate rows, collapse into one finding. An artifact the native
//!   scanners do not catalogue (PyPI wheels) is matched against OSV here.
//! - [`enrich_pending`] fills each issue once from the OSV record
//!   (`/v1/vulns/<id>`) and, for CVEs, from NVD (the CVSS v2 vector OSV does
//!   not carry). It runs after every worker round, NVD calls paced to the
//!   public rate limit.
//!
//! Everything that shapes data is a pure function with unit tests; the DB
//! and HTTP functions only move rows.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use arsenal_store::StorePool;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::escape_like_literal;
use crate::compat::scan::inventory::archive::{self, Nested};
use crate::compat::scan::inventory::{image, model, sbom};
use crate::compat::scan::{cvss, license_text};
use crate::services::scanner_service::{AdvisoryClient, AdvisoryMatch, Dependency};
use crate::storage::{StorageLocation, StorageRegistry};

/// The licence of a component nothing names.
pub const UNKNOWN_LICENSE: &str = "Unknown";
/// The provider of issues found through the advisory feeds.
pub const PROVIDER: &str = "OSV";
/// Native scan types whose findings are vulnerabilities.
const VULN_SCANS: &[&str] = &["dependency", "filesystem", "grype", "image"];
/// A pom larger than this is not read for its licences.
const POM_LIMIT: usize = 1 << 20;

// ---------------------------------------------------------------------------
// Component identity
// ---------------------------------------------------------------------------

/// A component's id in the three forms Xray uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentId {
    /// `npm://lodash:4.17.15`, `gav://g:a:v`, `pypi://urllib3:1.24.1`.
    pub scheme: String,
    /// `lodash:4.17.15`, `g:a:v`.
    pub short: String,
    /// `pkg:npm/lodash@4.17.15`.
    pub purl: String,
}

/// Xray's scheme and the purl type of a repository package type.
pub(crate) fn scheme_of(pkg_type: &str) -> (&'static str, &'static str) {
    match pkg_type {
        "npm" | "yarn" | "pnpm" | "bower" => ("npm", "npm"),
        "maven" | "gradle" | "sbt" => ("gav", "maven"),
        "pypi" | "poetry" => ("pypi", "pypi"),
        "go" => ("go", "golang"),
        "nuget" => ("nuget", "nuget"),
        "rubygems" => ("gem", "gem"),
        "cargo" => ("cargo", "cargo"),
        "composer" => ("composer", "composer"),
        "conan" => ("conan", "conan"),
        "conda" | "conda_native" => ("conda", "conda"),
        "debian" => ("deb", "deb"),
        "rpm" => ("rpm", "rpm"),
        "alpine" => ("alpine", "apk"),
        "docker" | "podman" | "buildx" | "oras" => ("docker", "docker"),
        "cocoapods" => ("cocoapods", "cocoapods"),
        "hex" => ("hex", "hex"),
        "pub" => ("pub", "pub"),
        "cran" => ("cran", "cran"),
        "huggingface" | "mlmodel" => ("huggingfaceml", "huggingface"),
        _ => ("generic", "generic"),
    }
}

/// The component id of a package: `group` is the Maven group (or an npm
/// scope without its `@`).
pub fn component_id(pkg_type: &str, group: Option<&str>, name: &str, version: &str) -> ComponentId {
    let (scheme, purl_type) = scheme_of(pkg_type);
    let group = group.filter(|g| !g.is_empty());
    match (scheme, group) {
        ("gav", Some(g)) => ComponentId {
            scheme: format!("gav://{g}:{name}:{version}"),
            short: format!("{g}:{name}:{version}"),
            purl: format!("pkg:maven/{g}/{name}@{version}"),
        },
        ("npm", Some(scope)) => {
            let scope = scope.trim_start_matches('@');
            ComponentId {
                scheme: format!("npm://@{scope}/{name}:{version}"),
                short: format!("@{scope}/{name}:{version}"),
                purl: format!("pkg:npm/%40{scope}/{name}@{version}"),
            }
        }
        ("pypi", _) => {
            let name = pypi_name(name);
            ComponentId {
                scheme: format!("pypi://{name}:{version}"),
                short: format!("{name}:{version}"),
                purl: format!("pkg:pypi/{name}@{version}"),
            }
        }
        _ => ComponentId {
            scheme: format!("{scheme}://{name}:{version}"),
            short: format!("{name}:{version}"),
            purl: format!("pkg:{purl_type}/{name}@{version}"),
        },
    }
}

/// PEP 503 normalisation: lower case, runs of `-_.` become `-`.
pub(crate) fn pypi_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

/// The component id of a package URL (`pkg:npm/%40s/x@1`,
/// `pkg:maven/g/a@v`); `None` without a name or version.
pub fn component_from_purl(purl: &str) -> Option<ComponentId> {
    let rest = purl.strip_prefix("pkg:")?;
    let rest = rest.split(['?', '#']).next()?;
    let (ty, path) = rest.split_once('/')?;
    let (path, version) = path.rsplit_once('@')?;
    let version = decode(version);
    let (ns, name) = match path.rsplit_once('/') {
        Some((ns, name)) => (Some(decode(ns)), decode(name)),
        None => (None, decode(path)),
    };
    if name.is_empty() || version.is_empty() {
        return None;
    }
    let pkg_type = match ty {
        "maven" => "maven",
        "npm" => "npm",
        "pypi" => "pypi",
        "golang" => {
            // Go modules keep their full path as the name.
            let full = ns.map_or(name.clone(), |ns| format!("{ns}/{name}"));
            return Some(component_id("go", None, &full, &version));
        }
        "gem" => "rubygems",
        "deb" => "debian",
        "apk" => "alpine",
        other => other,
    };
    Some(component_id(pkg_type, ns.as_deref(), &name, &version))
}

/// Percent-decoding of a purl segment (only `%XX`).
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(b) = u8::from_str_radix(hex, 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The root component of a generic file: `generic://sha256:<sha>/<name>`.
pub fn generic_component(sha256: &str, file_name: &str) -> ComponentId {
    ComponentId {
        scheme: format!("generic://sha256:{sha256}/{file_name}"),
        short: format!("sha256:{sha256}/{file_name}"),
        purl: format!("pkg:generic/{file_name}?checksum=sha256:{sha256}"),
    }
}

// ---------------------------------------------------------------------------
// Severities, ids, versions
// ---------------------------------------------------------------------------

/// The wire severity of a native severity (`high` → `High`).
pub fn severity_wire(native: &str) -> &'static str {
    match native.trim().to_ascii_lowercase().as_str() {
        "critical" => "Critical",
        "high" => "High",
        "medium" | "moderate" => "Medium",
        "low" => "Low",
        "info" | "information" | "negligible" => "Information",
        _ => "Unknown",
    }
}

/// Rank of a wire severity, for keeping the worst of duplicates.
pub fn severity_rank(wire: &str) -> u8 {
    match wire {
        "Critical" => 5,
        "High" => 4,
        "Medium" => 3,
        "Low" => 2,
        "Information" => 1,
        _ => 0,
    }
}

/// The OSV id named by a finding's `source_url`
/// (`https://osv.dev/vulnerability/GHSA-...`).
pub fn osv_id_of(source_url: Option<&str>) -> Option<String> {
    let url = source_url?.trim();
    let rest = url
        .strip_prefix("https://osv.dev/vulnerability/")
        .or_else(|| url.strip_prefix("http://osv.dev/vulnerability/"))?;
    let id = rest.trim_end_matches('/');
    (!id.is_empty() && !id.contains('/')).then(|| id.to_string())
}

/// The registry key of a finding's advisory: its CVE when it has one, else
/// the advisory id (`cve_id` carries a GHSA/NSWG id for advisories without a
/// CVE), else the OSV id of its source, else its title.
pub fn issue_key(cve_id: Option<&str>, source_url: Option<&str>, title: &str) -> String {
    let cve = cve_id.map(str::trim).filter(|c| !c.is_empty());
    match cve {
        Some(c) if c.to_ascii_uppercase().starts_with("CVE-") => c.to_ascii_uppercase(),
        Some(c) => c.to_string(),
        None => osv_id_of(source_url).unwrap_or_else(|| title.trim().to_string()),
    }
}

/// Xray's fixed-version form of a scanner's fix (`4.17.19`, `>=4.17.19`,
/// `4.17.21, 4.17.20`): each version in brackets, `[4.17.19]`.
pub fn fixed_versions(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else { return Vec::new() };
    // Do not turn an exclusive bound or the endpoint of a range into a
    // concrete fixed release. SPDX VEX consumes these same stored versions.
    raw.split([',', '|'])
        .map(str::trim)
        .map(|v| {
            let version = v
                .strip_prefix('[')
                .and_then(|v| v.strip_suffix(']'))
                .or_else(|| v.strip_prefix(">="))
                .or_else(|| v.strip_prefix('='))
                .unwrap_or(v)
                .trim();
            version.strip_prefix('v').unwrap_or(version)
        })
        .filter(|v| !v.is_empty() && !v.contains(['[', ']', '(', ')', '<', '>', '~', '^', '=']))
        .map(|v| format!("[{v}]"))
        .collect()
}

/// `XRAY-<n>`.
pub fn mint(n: i64) -> String {
    format!("XRAY-{n}")
}

// ---------------------------------------------------------------------------
// Dedupe
// ---------------------------------------------------------------------------

/// One native finding row.
#[derive(Debug, Clone, Default, arsenal_store::FromRow)]
pub struct Raw {
    pub severity: String,
    pub title: String,
    pub description: Option<String>,
    pub cve_id: Option<String>,
    pub component: Option<String>,
    pub version: Option<String>,
    pub fixed_version: Option<String>,
    pub source_url: Option<String>,
}

/// One finding after dedupe: an advisory on a component of the artifact.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub key: String,
    pub osv_id: Option<String>,
    pub aliases: BTreeSet<String>,
    /// Scheme form of the component.
    pub component: String,
    /// Wire severity, the worst of the duplicates.
    pub severity: &'static str,
    pub summary: String,
    pub description: String,
    pub fixed_versions: Vec<String>,
}

/// The package that a finding names: the matching catalogued package by name
/// (and version), else the root component.
fn locate<'a>(raw: &Raw, packages: &'a [Package], root: &'a ComponentId) -> &'a ComponentId {
    let Some(name) = raw.component.as_deref().map(str::trim) else {
        return root;
    };
    let matches = |p: &&Package| {
        p.name.eq_ignore_ascii_case(name)
            || p.name.rsplit(['/', ':']).next() == Some(name)
            || pypi_name(&p.name) == pypi_name(name)
    };
    let version = raw.version.as_deref().map(str::trim);
    packages
        .iter()
        .filter(matches)
        .find(|p| version.is_none() || p.version.as_deref() == version)
        .or_else(|| packages.iter().find(matches))
        .map_or(root, |p| &p.id)
}

/// Whether an advisory id belongs to the sources Xray publishes. The Node
/// Security WG ecosystem reports (`NSWG-ECO-<n>`) predate the GitHub advisory
/// database and duplicate its entries; Xray lists none of them (lodash
/// 4.17.15 has five issues on the original, REQ-XRAY-DATA-086/092).
pub fn in_feed(key: &str) -> bool {
    !key.to_ascii_uppercase().starts_with("NSWG-")
}

/// Collapse native findings into one hit per (advisory, component), in a
/// stable order (key, component).
pub fn dedupe(rows: &[Raw], packages: &[Package], root: &ComponentId) -> Vec<Hit> {
    let mut out: BTreeMap<(String, String), Hit> = BTreeMap::new();
    for raw in rows {
        let key = issue_key(raw.cve_id.as_deref(), raw.source_url.as_deref(), &raw.title);
        if key.is_empty() || !in_feed(&key) {
            continue;
        }
        let component = locate(raw, packages, root).scheme.clone();
        let severity = severity_wire(&raw.severity);
        let osv_id = osv_id_of(raw.source_url.as_deref());
        let fixed = fixed_versions(raw.fixed_version.as_deref());
        let hit = out
            .entry((key.clone(), component.clone()))
            .or_insert_with(|| Hit {
                key: key.clone(),
                osv_id: None,
                aliases: BTreeSet::new(),
                component,
                severity,
                summary: String::new(),
                description: String::new(),
                fixed_versions: Vec::new(),
            });
        if severity_rank(severity) > severity_rank(hit.severity) {
            hit.severity = severity;
        }
        if let Some(id) = osv_id {
            if id != key {
                hit.aliases.insert(id.clone());
            }
            // A GHSA record carries the package ranges; prefer it.
            if hit.osv_id.is_none() || id.starts_with("GHSA-") {
                hit.osv_id = Some(id);
            }
        }
        if hit.summary.is_empty() && !raw.title.trim().is_empty() {
            hit.summary = raw.title.trim().to_string();
        }
        if hit.description.is_empty() {
            if let Some(d) = raw.description.as_deref().filter(|d| !d.trim().is_empty()) {
                hit.description = d.trim().to_string();
            }
        }
        for f in fixed {
            if !hit.fixed_versions.contains(&f) {
                hit.fixed_versions.push(f);
            }
        }
    }
    out.into_values().collect()
}

/// The CVE a distro advisory restates (`ALPINE-CVE-2021-42374`,
/// `DEBIAN-CVE-2019-1543` → `CVE-…`).
pub fn distro_cve(id: &str) -> Option<String> {
    let (distro, rest) = id.split_once('-')?;
    (!distro.is_empty()
        && distro.chars().all(|c| c.is_ascii_uppercase())
        && rest.starts_with("CVE-"))
    .then(|| rest.to_string())
}

/// An advisory match from the OSV fallback as a native-shaped row.
pub fn raw_of_match(m: &AdvisoryMatch, name: &str, version: &str) -> Raw {
    let cve = m
        .aliases
        .iter()
        .find(|a| a.starts_with("CVE-"))
        .cloned()
        .or_else(|| m.id.starts_with("CVE-").then(|| m.id.clone()))
        .or_else(|| distro_cve(&m.id))
        .unwrap_or_else(|| m.id.clone());
    Raw {
        severity: m.severity.clone(),
        title: m
            .summary
            .clone()
            .unwrap_or_else(|| format!("Vulnerability {}", m.id)),
        description: m.details.clone(),
        cve_id: Some(cve),
        component: Some(name.to_string()),
        version: Some(version.to_string()),
        fixed_version: m.fixed_version.clone(),
        source_url: Some(format!("https://osv.dev/vulnerability/{}", m.id)),
    }
}

// ---------------------------------------------------------------------------
// Licences
// ---------------------------------------------------------------------------

/// The SPDX-style key of a licence name or id; `None` when it cannot be
/// recognised.
pub fn normalize_license(raw: &str) -> Option<String> {
    let s = raw.trim().trim_matches(['(', ')', '"']).trim();
    if s.is_empty() {
        return None;
    }
    // A trove classifier names the licence last.
    let s = s.rsplit(" :: ").next().unwrap_or(s).trim();
    let l = s.to_ascii_lowercase();
    let l = l.trim_start_matches("the ").trim();
    let has = |w: &str| l.contains(w);
    let known = if l == "mit" || l == "mit license" || l == "expat" || l == "mit/x11" {
        "MIT"
    } else if has("apache") && (has("2.0") || has("2") || has("version 2")) {
        "Apache-2.0"
    } else if has("apache") && has("1.1") {
        "Apache-1.1"
    } else if l == "isc" || l == "isc license" {
        "ISC"
    } else if has("bsd") && (has("3") || has("new") || has("revised")) {
        "BSD-3-Clause"
    } else if has("bsd") && (has("2") || has("simplified") || has("freebsd")) {
        "BSD-2-Clause"
    } else if has("mozilla") || l.starts_with("mpl") {
        if has("1.1") {
            "MPL-1.1"
        } else {
            "MPL-2.0"
        }
    } else if has("eclipse") || l.starts_with("epl") {
        if has("2") {
            "EPL-2.0"
        } else {
            "EPL-1.0"
        }
    } else if has("lesser") || l.starts_with("lgpl") {
        if has("3") {
            "LGPL-3.0"
        } else {
            "LGPL-2.1"
        }
    } else if has("affero") || l.starts_with("agpl") {
        "AGPL-3.0"
    } else if has("general public") || l.starts_with("gpl") {
        if has("3") {
            "GPL-3.0"
        } else if has("2") {
            "GPL-2.0"
        } else {
            return None;
        }
    } else if l == "cc0-1.0" || has("cc0") {
        "CC0-1.0"
    } else if l == "unlicense" || l == "the unlicense" {
        "Unlicense"
    } else if has("python software foundation") || l == "psf" || l == "psf-2.0" {
        "PSF-2.0"
    } else if l == "0bsd" {
        "0BSD"
    } else {
        ""
    };
    if !known.is_empty() {
        return Some(known.to_string());
    }
    // An SPDX id we do not alias: kept, minus the `-only` suffix.
    let spdx = s.trim_end_matches("-only");
    let spdx_like = !spdx.is_empty()
        && spdx
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
    spdx_like.then(|| spdx.to_string())
}

/// The licence keys of a declared licence: a string (SPDX expression or
/// name), `{type}`/`{name}`, or an array of those.
pub fn license_keys(declared: &Value) -> Vec<String> {
    let mut out = Vec::new();
    collect_licenses(declared, &mut out);
    out
}

fn collect_licenses(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => {
            for part in split_expression(s) {
                if let Some(k) = normalize_license(&part) {
                    if !out.contains(&k) {
                        out.push(k);
                    }
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|i| collect_licenses(i, out)),
        Value::Object(o) => {
            for k in ["type", "name", "spdx", "license"] {
                if let Some(x) = o.get(k) {
                    collect_licenses(x, out);
                    return;
                }
            }
        }
        _ => {}
    }
}

/// The parts of an SPDX expression (`(MIT OR Apache-2.0)`,
/// `GPL-2.0 WITH Classpath-exception-2.0`); a plain name is one part.
fn split_expression(s: &str) -> Vec<String> {
    let s = s.trim();
    let upper = s.to_ascii_uppercase();
    if !(upper.contains(" OR ") || upper.contains(" AND ") || upper.contains(" WITH ")) {
        return vec![s.to_string()];
    }
    let mut parts = Vec::new();
    let mut take = true;
    for token in s.split_whitespace() {
        let t = token.trim_matches(['(', ')']);
        match t.to_ascii_uppercase().as_str() {
            "OR" | "AND" => take = true,
            "WITH" => take = false,
            _ if take && !t.is_empty() => {
                parts.push(t.to_string());
                take = false;
            }
            _ => {}
        }
    }
    parts
}

/// The licences an artifact's native metadata declares (npm
/// `version_data.license[s]`, PyPI `pkg_info.license` or its classifiers,
/// a top-level `license`).
pub fn metadata_licenses(metadata: &Value) -> Vec<String> {
    let candidates = [
        metadata.pointer("/version_data/license"),
        metadata.pointer("/version_data/licenses"),
        metadata.pointer("/pkg_info/license_expression"),
        metadata.pointer("/pkg_info/license"),
        metadata.get("license"),
        metadata.get("licenses"),
    ];
    for c in candidates.into_iter().flatten() {
        let keys = license_keys(c);
        if !keys.is_empty() {
            return keys;
        }
    }
    let classifiers = metadata
        .pointer("/pkg_info/classifiers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|c| c.starts_with("License ::"))
        .map(|c| Value::String(c.to_string()))
        .collect::<Vec<_>>();
    license_keys(&Value::Array(classifiers))
}

/// The licence names a pom declares (`<licenses><license><name>`).
pub fn pom_licenses(pom: &str) -> Vec<String> {
    let Some(start) = pom.find("<licenses>") else {
        return Vec::new();
    };
    let end = pom[start..]
        .find("</licenses>")
        .map_or(pom.len(), |e| start + e);
    let block = &pom[start..end];
    let mut out = Vec::new();
    let mut rest = block;
    while let Some(i) = rest.find("<name>") {
        let after = &rest[i + "<name>".len()..];
        let Some(j) = after.find("</name>") else {
            break;
        };
        if let Some(k) = normalize_license(&after[..j]) {
            if !out.contains(&k) {
                out.push(k);
            }
        }
        rest = &after[j..];
    }
    out
}

/// `["Unknown"]` for a component with no licence.
pub fn or_unknown(keys: Vec<String>) -> Vec<String> {
    if keys.is_empty() {
        vec![UNKNOWN_LICENSE.to_string()]
    } else {
        keys
    }
}

// ---------------------------------------------------------------------------
// Advisory records
// ---------------------------------------------------------------------------

/// What an advisory record adds to an issue.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Advisory {
    pub summary: Option<String>,
    pub description: Option<String>,
    pub aliases: Vec<String>,
    pub published: Option<String>,
    pub cwe: Vec<String>,
    pub references: Vec<String>,
    pub cvss_v2: Option<String>,
    pub cvss_v3: Option<String>,
    pub cvss_v4: Option<String>,
    pub affected: Option<Value>,
}

/// The fields of an OSV record (`/v1/vulns/<id>`).
pub fn parse_osv(rec: &Value) -> Advisory {
    let s = |p: &str| {
        rec.pointer(p)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(String::from)
    };
    let strings = |p: &str| -> Vec<String> {
        rec.pointer(p)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()
    };
    let vector = |ty: &str| {
        rec.get("severity")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|e| e.get("type").and_then(Value::as_str) == Some(ty))
            .filter_map(|e| e.get("score").and_then(Value::as_str))
            .map(String::from)
            .next()
    };
    let mut aliases = strings("/aliases");
    if let Some(id) = s("/id") {
        aliases.insert(0, id);
    }
    Advisory {
        summary: s("/summary"),
        description: s("/details"),
        aliases,
        published: s("/published"),
        cwe: strings("/database_specific/cwe_ids"),
        references: rec
            .get("references")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| r.get("url").and_then(Value::as_str))
            .map(String::from)
            .collect(),
        cvss_v2: vector("CVSS_V2").map(|v| cvss::v2_vector(&v)),
        cvss_v3: vector("CVSS_V3"),
        cvss_v4: vector("CVSS_V4"),
        affected: rec.get("affected").cloned(),
    }
}

/// The fields of an NVD CVE API 2.0 answer (`vulnerabilities[0].cve`).
pub fn parse_nvd(body: &Value) -> Option<Advisory> {
    let cve = body.pointer("/vulnerabilities/0/cve")?;
    let vector = |key: &str| {
        let metrics = cve.pointer(&format!("/metrics/{key}"))?.as_array()?;
        let pick = metrics
            .iter()
            .find(|m| m.get("type").and_then(Value::as_str) == Some("Primary"))
            .or_else(|| metrics.first())?;
        pick.pointer("/cvssData/vectorString")
            .and_then(Value::as_str)
            .map(String::from)
    };
    let mut cwe: Vec<String> = Vec::new();
    for w in cve
        .get("weaknesses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for d in w
            .get("description")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(v) = d.get("value").and_then(Value::as_str) {
                if v.starts_with("CWE-") && !cwe.iter().any(|c| c == v) {
                    cwe.push(v.to_string());
                }
            }
        }
    }
    let description = cve
        .get("descriptions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|d| d.get("lang").and_then(Value::as_str) == Some("en"))
        .and_then(|d| d.get("value").and_then(Value::as_str))
        .map(String::from);
    Some(Advisory {
        summary: None,
        description,
        aliases: Vec::new(),
        published: cve
            .get("published")
            .and_then(Value::as_str)
            .map(String::from),
        cwe,
        references: cve
            .get("references")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| r.get("url").and_then(Value::as_str))
            .map(String::from)
            .collect(),
        cvss_v2: vector("cvssMetricV2").map(|v| cvss::v2_vector(&v)),
        cvss_v3: vector("cvssMetricV31").or_else(|| vector("cvssMetricV30")),
        cvss_v4: vector("cvssMetricV40"),
        affected: None,
    })
}

/// Xray's vulnerable ranges of a package in an OSV `affected` list:
/// `[3.7.0, 4.17.19)`, `(,1.2.3)` for "since the beginning", and
/// `[1.0, 1.4]` for a `last_affected` bound.
pub fn vulnerable_ranges(affected: &Value, ecosystem: &str, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for a in affected.as_array().into_iter().flatten() {
        let eco = a.pointer("/package/ecosystem").and_then(Value::as_str);
        let pkg = a.pointer("/package/name").and_then(Value::as_str);
        let same = eco.is_some_and(|e| e.eq_ignore_ascii_case(ecosystem))
            && pkg.is_some_and(|p| p == name || pypi_name(p) == pypi_name(name));
        if !same {
            continue;
        }
        for r in a
            .get("ranges")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let mut lower: Option<String> = None;
            for e in r
                .get("events")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let get = |k: &str| e.get(k).and_then(Value::as_str).map(String::from);
                if let Some(i) = get("introduced") {
                    lower = Some(i);
                } else if let Some(f) = get("fixed") {
                    out.push(range(lower.take(), &f, false));
                } else if let Some(l) = get("last_affected") {
                    out.push(range(lower.take(), &l, true));
                }
            }
            if let Some(l) = lower {
                out.push(if l == "0" {
                    "(,)".to_string()
                } else {
                    format!("[{l},)")
                });
            }
        }
    }
    out
}

fn range(lower: Option<String>, upper: &str, inclusive: bool) -> String {
    let close = if inclusive { ']' } else { ')' };
    match lower.filter(|l| l != "0") {
        Some(l) => format!("[{l}, {upper}{close}"),
        None => format!("(,{upper}{close}"),
    }
}

/// The OSV ecosystem name of a repository package type.
pub fn osv_ecosystem(pkg_type: &str) -> Option<&'static str> {
    Some(match scheme_of(pkg_type).0 {
        "npm" => "npm",
        "gav" => "Maven",
        "pypi" => "PyPI",
        "go" => "Go",
        "nuget" => "NuGet",
        "gem" => "RubyGems",
        "cargo" => "crates.io",
        "composer" => "Packagist",
        "pub" => "Pub",
        "hex" => "Hex",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Ingest
// ---------------------------------------------------------------------------

/// A catalogued package of the artifact.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub name: String,
    pub version: Option<String>,
    pub id: ComponentId,
    pub licenses: Vec<String>,
}

/// A `scan_packages` row: name, version, purl, licence.
type PackageRow = (String, Option<String>, Option<String>, Option<String>);

/// The artifact row ingest reads.
#[derive(Debug, Clone, arsenal_store::FromRow)]
struct ArtifactRow {
    repository_id: Uuid,
    path: String,
    name: String,
    version: Option<String>,
    sha256: Option<String>,
    format: String,
    backend: String,
    storage_path: String,
    storage_key: String,
    size_bytes: i64,
    metadata: Option<Value>,
}

/// The identity of an artifact's own package: Maven group/artifact from its
/// metadata, else the metadata name, else the artifact name.
pub fn root_component(
    format: &str,
    name: &str,
    version: Option<&str>,
    sha256: &str,
    path: &str,
    metadata: &Value,
) -> ComponentId {
    let md = |p: &str| {
        metadata
            .pointer(p)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let file = path.rsplit('/').next().unwrap_or(path);
    let version = md("/version")
        .or_else(|| md("/pkg_info/version"))
        .or_else(|| md("/version_data/version"))
        .or(version.filter(|v| !v.is_empty()));
    let (scheme, _) = scheme_of(format);
    let Some(version) = version else {
        return generic_component(sha256, file);
    };
    match scheme {
        "gav" => match (md("/groupId"), md("/artifactId")) {
            (Some(g), Some(a)) => component_id(format, Some(g), a, version),
            _ => component_id(format, None, name, version),
        },
        "npm" => {
            let full = md("/name")
                .or_else(|| md("/version_data/name"))
                .unwrap_or(name);
            match full.strip_prefix('@').and_then(|s| s.split_once('/')) {
                Some((scope, n)) => component_id(format, Some(scope), n, version),
                None => component_id(format, None, full, version),
            }
        }
        "generic" => generic_component(sha256, file),
        _ => {
            let n = md("/pkg_info/name").or_else(|| md("/name")).unwrap_or(name);
            component_id(format, None, n, version)
        }
    }
}

/// The ids of the latest completed native vulnerability scans of an
/// artifact, one per scanner, with their completeness.
async fn latest_scans(
    db: &StorePool,
    artifact_id: Uuid,
) -> arsenal_store::Result<Vec<(Uuid, Option<String>)>> {
    arsenal_store::query_as(
        "SELECT DISTINCT ON (scan_type) id, scan_completeness::text FROM scan_results \
         WHERE artifact_id = $1 AND status = 'completed' AND scan_type = ANY($2) \
         ORDER BY scan_type, completed_at DESC NULLS LAST, created_at DESC",
    )
    .bind(artifact_id)
    .bind(VULN_SCANS)
    .fetch_all(db)
    .await
}

/// The licences of a Maven artifact's pom (the artifact itself or the pom
/// beside it).
async fn maven_pom_licenses(
    db: &StorePool,
    storage: &StorageRegistry,
    a: &ArtifactRow,
) -> Vec<String> {
    let dir = a.path.rsplit_once('/').map_or("", |(d, _)| d);
    let row: Option<(String,)> = arsenal_store::query_as(
        "SELECT storage_key FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
         AND path LIKE $2 ESCAPE '\\' AND path LIKE '%.pom' AND size_bytes <= $3 \
         ORDER BY (path = $4) DESC, path LIMIT 1",
    )
    .bind(a.repository_id)
    .bind(format!("{}/%", escape_like_literal(dir)))
    .bind(POM_LIMIT as i64)
    .bind(&a.path)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let Some((key,)) = row else { return Vec::new() };
    let Ok(backend) = storage.backend_for(&StorageLocation {
        backend: a.backend.clone(),
        path: a.storage_path.clone(),
    }) else {
        return Vec::new();
    };
    match backend.get(&key).await {
        Ok(bytes) => pom_licenses(&String::from_utf8_lossy(&bytes)),
        Err(_) => Vec::new(),
    }
}

/// The licence files of an npm artifact's tarball.
async fn npm_license_texts(storage: &StorageRegistry, a: &ArtifactRow) -> Vec<String> {
    if a.size_bytes > license_text::ARCHIVE_LIMIT {
        return Vec::new();
    }
    let Ok(backend) = storage.backend_for(&StorageLocation {
        backend: a.backend.clone(),
        path: a.storage_path.clone(),
    }) else {
        return Vec::new();
    };
    match backend.get(&a.storage_key).await {
        Ok(bytes) => license_text::npm_license_texts(&bytes),
        Err(_) => Vec::new(),
    }
}

/// The process-wide advisory client of the uncatalogued fallback.
pub(crate) fn advisory_client() -> &'static AdvisoryClient {
    static CLIENT: OnceLock<AdvisoryClient> = OnceLock::new();
    CLIENT.get_or_init(|| AdvisoryClient::new(None))
}

/// Turn the latest native scan of `artifact_id` into its Xray findings and
/// components, replacing what was stored before. `storage` is used to read a
/// Maven pom for its licences; `osv_fallback` allows the OSV query for
/// artifacts the native scanners do not catalogue.
pub async fn ingest(
    db: &StorePool,
    storage: Option<&StorageRegistry>,
    artifact_id: Uuid,
    osv_fallback: bool,
) -> arsenal_store::Result<()> {
    let Some(a) = arsenal_store::query_as::<_, ArtifactRow>(
        "SELECT a.repository_id, a.path, a.name, a.version, a.checksum_sha256::text AS sha256, \
         r.format::text AS format, r.storage_backend AS backend, r.storage_path, \
         a.storage_key, a.size_bytes, m.metadata \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         LEFT JOIN artifact_metadata m ON m.artifact_id = a.id WHERE a.id = $1",
    )
    .bind(artifact_id)
    .fetch_optional(db)
    .await?
    else {
        return Ok(());
    };
    let metadata = a.metadata.clone().unwrap_or(Value::Null);
    let sha = a.sha256.clone().unwrap_or_default();
    let mut root = root_component(
        &a.format,
        &a.name,
        a.version.as_deref(),
        sha.trim(),
        &a.path,
        &metadata,
    );
    // A model file in a generic repository (plan task 8.2).
    let file = a.path.rsplit('/').next().unwrap_or(&a.path);
    let model_root = root
        .scheme
        .starts_with("generic://")
        .then(|| model::identify(file, &sha))
        .flatten();
    let root_pkg_type = if model_root.is_some() {
        model::PKG_TYPE
    } else {
        a.format.as_str()
    };
    if let Some(m) = &model_root {
        root = m.clone();
    }
    // A container image manifest (plan task 8.3).
    let image_ref = crate::compat::oci_storage::is_container_format(&a.format)
        .then(|| image::manifest_ref(&a.path))
        .flatten();
    if let Some((img, tag)) = image_ref {
        root = image::root(img, tag);
    }

    let scans = latest_scans(db, artifact_id).await?;
    let scan_ids: Vec<Uuid> = scans.iter().map(|(id, _)| *id).collect();
    let mut raws: Vec<Raw> = arsenal_store::query_as(
        "SELECT severity, title, description, cve_id, affected_component AS component, \
         affected_version AS version, fixed_version, source_url FROM scan_findings \
         WHERE scan_result_id = ANY($1) ORDER BY created_at, id",
    )
    .bind(&scan_ids)
    .fetch_all(db)
    .await?;
    let mut pkg_rows: Vec<PackageRow> = arsenal_store::query_as(
        "SELECT DISTINCT name, version, purl, license FROM scan_packages \
         WHERE scan_result_id = ANY($1) ORDER BY name, version",
    )
    .bind(&scan_ids)
    .fetch_all(db)
    .await?;

    if image_ref.is_some() {
        // The image scan lists the image itself, never its OS packages:
        // those come from the layers below.
        pkg_rows.clear();
    }

    let mut root_licenses = metadata_licenses(&metadata);
    if model_root.is_some() && root_licenses.is_empty() {
        root_licenses = vec![model::NO_LICENSE.to_string()];
    }
    if root_licenses.is_empty() && scheme_of(&a.format).0 == "gav" {
        if let Some(storage) = storage {
            root_licenses = maven_pom_licenses(db, storage, &a).await;
        }
    }
    if scheme_of(&a.format).0 == "npm" && a.path.ends_with(".tgz") {
        if let Some(storage) = storage {
            let texts = npm_license_texts(storage, &a).await;
            root_licenses = license_text::merge(root_licenses, &texts);
        }
    }
    let packages: Vec<Package> = pkg_rows
        .into_iter()
        .filter_map(|(name, version, purl, license)| {
            let id = purl.as_deref().and_then(component_from_purl).or_else(|| {
                version
                    .as_deref()
                    .map(|v| component_id(&a.format, None, &name, v))
            })?;
            let mut licenses = license
                .map(|l| license_keys(&Value::String(l)))
                .unwrap_or_default();
            if id.scheme == root.scheme && licenses.is_empty() {
                licenses = root_licenses.clone();
            }
            Some(Package {
                name,
                version,
                id,
                licenses,
            })
        })
        .collect();

    // Uncatalogued: nothing listed the artifact's own package, so ask OSV.
    let uncatalogued = !scans.is_empty()
        && raws.is_empty()
        && packages.is_empty()
        && scans
            .iter()
            .any(|(_, c)| c.as_deref() == Some("not_cataloged"));
    if osv_fallback && uncatalogued {
        if let (Some(eco), Some((name, version))) = (osv_ecosystem(&a.format), name_version(&root))
        {
            let deps = [Dependency {
                name: name.clone(),
                version: Some(version.clone()),
                ecosystem: eco.to_string(),
            }];
            for m in advisory_client().query_osv(&deps).await {
                raws.push(raw_of_match(&m, &name, &version));
            }
        }
    }

    // Archives in generic repositories: the packages inside (plan task 8.1).
    let mut nested = archive_packages(db, storage, &a, &root).await;
    if osv_fallback {
        raws.extend(nested_advisories(&nested).await);
    }
    if image_ref.is_some() {
        nested.extend(image_packages(db, storage, &a).await);
    }

    if root_licenses.is_empty() {
        if let Some(p) = packages.iter().find(|p| p.id.scheme == root.scheme) {
            root_licenses = p.licenses.clone();
        }
    }
    let located: Vec<Package> = packages
        .iter()
        .cloned()
        .chain(nested.iter().map(|n| Package {
            name: n.name.clone(),
            version: Some(n.version.clone()),
            id: n.id.clone(),
            licenses: n.licenses.clone(),
        }))
        .collect();
    let mut hits = dedupe(&raws, &located, &root);
    let ids: Vec<&ComponentId> = std::iter::once(&root)
        .chain(located.iter().map(|p| &p.id))
        .collect();
    hits.extend(crate::compat::scan::custom::hits(db, &ids).await?);
    store(
        db,
        artifact_id,
        a.repository_id,
        &a.format,
        root_pkg_type,
        &root,
        &root_licenses,
        &packages,
        &nested,
        &hits,
    )
    .await
}

/// The packages inside a generic artifact that is an archive or an SBOM
/// document (empty for anything else, or when the content cannot be read).
async fn archive_packages(
    db: &StorePool,
    storage: Option<&StorageRegistry>,
    a: &ArtifactRow,
    root: &ComponentId,
) -> Vec<Nested> {
    let file = a.path.rsplit('/').next().unwrap_or(&a.path).to_string();
    let is_sbom = sbom::kind_of(&file).is_some();
    if !root.scheme.starts_with("generic://")
        || (archive::kind_of(&file).is_none() && !is_sbom)
        || a.size_bytes > license_text::ARCHIVE_LIMIT
    {
        return Vec::new();
    }
    let Some(storage) = storage else {
        return Vec::new();
    };
    let Ok(backend) = storage.backend_for(&StorageLocation {
        backend: a.backend.clone(),
        path: a.storage_path.clone(),
    }) else {
        return Vec::new();
    };
    let Ok(bytes) = backend.get(&a.storage_key).await else {
        return Vec::new();
    };
    let mut found = tokio::task::spawn_blocking(move || {
        if is_sbom {
            sbom::inventory("", &file, &bytes)
        } else {
            archive::inventory(&file, &bytes)
        }
    })
    .await
    .unwrap_or_default();
    // An SBOM names packages, not their licences: those come from the
    // components indexed elsewhere, the cache or deps.dev.
    let ids: Vec<String> = found
        .iter()
        .filter(|n| n.licenses.is_empty())
        .map(|n| n.id.scheme.clone())
        .collect();
    if !ids.is_empty() {
        if let Ok(known) = crate::compat::scan::graph::component_licenses(db, &ids).await {
            for n in found.iter_mut().filter(|n| n.licenses.is_empty()) {
                if let Some(l) = known.get(&n.id.scheme) {
                    n.licenses = l.clone();
                }
            }
        }
    }
    found
}

/// The OS packages and model files in the layers of a container image
/// manifest (empty when the manifest or a layer cannot be read).
async fn image_packages(
    db: &StorePool,
    storage: Option<&StorageRegistry>,
    a: &ArtifactRow,
) -> Vec<Nested> {
    let Some(backend) = storage.and_then(|s| {
        s.backend_for(&StorageLocation {
            backend: a.backend.clone(),
            path: a.storage_path.clone(),
        })
        .ok()
    }) else {
        return Vec::new();
    };
    let Ok(manifest) = backend.get(&a.storage_key).await else {
        return Vec::new();
    };
    let digests = image::layers(&manifest);
    let blobs: Vec<(String, String, i64)> = arsenal_store::query_as(
        "SELECT DISTINCT ON (digest) digest, storage_key, size_bytes FROM oci_blobs \
         WHERE repository_id = $1 AND digest = ANY($2) ORDER BY digest, created_at DESC",
    )
    .bind(a.repository_id)
    .bind(&digests)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let mut layers = Vec::new();
    for d in digests {
        let Some((_, key, size)) = blobs.iter().find(|(b, _, _)| *b == d) else {
            continue;
        };
        if u64::try_from(*size).map_or(true, |n| n > image::MAX_LAYER) {
            continue;
        }
        let Ok(bytes) = backend.get(key).await else {
            continue;
        };
        let content = tokio::task::spawn_blocking(move || image::read_layer(&bytes))
            .await
            .unwrap_or_default();
        layers.push((d, content));
    }
    image::components(&layers)
}

/// The OSV advisories of packages found inside an archive, as native-shaped
/// rows naming their package.
async fn nested_advisories(nested: &[Nested]) -> Vec<Raw> {
    let asked: Vec<(&Nested, Dependency)> = nested
        .iter()
        .filter_map(|n| {
            Some((
                n,
                Dependency {
                    name: n.name.clone(),
                    version: Some(n.version.clone()),
                    ecosystem: osv_ecosystem(n.pkg_type)?.to_string(),
                },
            ))
        })
        .collect();
    if asked.is_empty() {
        return Vec::new();
    }
    let deps: Vec<Dependency> = asked.iter().map(|(_, d)| d.clone()).collect();
    let lookup = advisory_client().query_osv_detailed(&deps).await;
    asked
        .iter()
        .zip(lookup.per_dep)
        .flat_map(|((n, _), matches)| {
            matches
                .into_iter()
                .map(|m| raw_of_match(&m, &n.name, &n.version))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The package name and version in a component id (`npm://lodash:4.17.15`
/// → `lodash`, `4.17.15`; Maven keeps `g:a`).
pub fn name_version(id: &ComponentId) -> Option<(String, String)> {
    let (_, rest) = id.scheme.split_once("://")?;
    let (name, version) = rest.rsplit_once(':')?;
    Some((name.to_string(), version.to_string()))
}

/// The registry id of a non-custom hit's advisory, minting it on first sight
/// and merging aliases, summary and description into an existing row. The
/// component is remembered as hit by the issue (`compat_xr_component_issues`),
/// beyond the lifetime of the artifact that carried it.
pub async fn upsert_issue(
    conn: &mut arsenal_store::StoreConnection,
    h: &Hit,
) -> arsenal_store::Result<String> {
    let aliases: Vec<String> = h.aliases.iter().cloned().collect();
    let issue_id: String = arsenal_store::query_scalar(
        r#"INSERT INTO compat_xr_issues (issue_key, osv_id, aliases, provider, severity, summary, description) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (issue_key) DO UPDATE SET aliases = (SELECT json_group_array(value) FROM (SELECT value FROM json_each(compat_xr_issues.aliases) UNION SELECT value FROM json_each(EXCLUDED.aliases))), osv_id = COALESCE(compat_xr_issues.osv_id, EXCLUDED.osv_id), summary = CASE WHEN compat_xr_issues.summary = '' THEN EXCLUDED.summary ELSE compat_xr_issues.summary END, description = CASE WHEN compat_xr_issues.description = '' THEN EXCLUDED.description ELSE compat_xr_issues.description END, updated_at = now() RETURNING issue_id"#,
    )
    .bind(&h.key)
    .bind(&h.osv_id)
    .bind(&aliases)
    .bind(PROVIDER)
    .bind(h.severity)
    .bind(&h.summary)
    .bind(&h.description)
    .fetch_one(&mut *conn)
    .await?;
    arsenal_store::query(
        "INSERT INTO compat_xr_component_issues (component_id, issue_id) VALUES ($1, $2) \
         ON CONFLICT DO NOTHING",
    )
    .bind(&h.component)
    .bind(&issue_id)
    .execute(&mut *conn)
    .await?;
    Ok(issue_id)
}

#[allow(clippy::too_many_arguments)]
async fn store(
    db: &StorePool,
    artifact_id: Uuid,
    repository_id: Uuid,
    format: &str,
    root_pkg_type: &str,
    root: &ComponentId,
    root_licenses: &[String],
    packages: &[Package],
    nested: &[Nested],
    hits: &[Hit],
) -> arsenal_store::Result<()> {
    let mut tx = db.begin().await?;
    arsenal_store::query("DELETE FROM compat_xr_findings WHERE artifact_id = $1")
        .bind(artifact_id)
        .execute(&mut *tx)
        .await?;
    arsenal_store::query("DELETE FROM compat_xr_components WHERE artifact_id = $1")
        .bind(artifact_id)
        .execute(&mut *tx)
        .await?;
    // Packages inside an archive first: they carry their own type and path.
    for n in nested {
        arsenal_store::query(
            "INSERT INTO compat_xr_components (artifact_id, component_id, short_id, purl, \
             pkg_type, licenses, is_root, path) VALUES ($1, $2, $3, $4, $5, $6, false, $7) \
             ON CONFLICT (artifact_id, component_id) DO NOTHING",
        )
        .bind(artifact_id)
        .bind(&n.id.scheme)
        .bind(&n.id.short)
        .bind(&n.id.purl)
        .bind(n.pkg_type)
        .bind(or_unknown(n.licenses.clone()))
        .bind(&n.path)
        .execute(&mut *tx)
        .await?;
    }
    let mut components: Vec<(&ComponentId, Vec<String>, bool)> =
        vec![(root, or_unknown(root_licenses.to_vec()), true)];
    for p in packages {
        if p.id.scheme != root.scheme && !components.iter().any(|(c, _, _)| c.scheme == p.id.scheme)
        {
            components.push((&p.id, or_unknown(p.licenses.clone()), false));
        }
    }
    for (c, licenses, is_root) in &components {
        arsenal_store::query(
            "INSERT INTO compat_xr_components (artifact_id, component_id, short_id, purl, \
             pkg_type, licenses, is_root) VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (artifact_id, component_id) DO NOTHING",
        )
        .bind(artifact_id)
        .bind(&c.scheme)
        .bind(&c.short)
        .bind(&c.purl)
        .bind(if *is_root { root_pkg_type } else { format })
        .bind(licenses)
        .bind(is_root)
        .execute(&mut *tx)
        .await?;
    }
    for h in hits {
        if h.key.starts_with("custom:") {
            // A custom issue is never minted here: a finding only while it exists.
            arsenal_store::query(
                "INSERT INTO compat_xr_findings (artifact_id, issue_id, component_id, severity, \
                 fixed_versions) SELECT $1, issue_id, $3, $4, $5 FROM compat_xr_issues \
                 WHERE issue_key = $2 AND provider = 'Custom' \
                 ON CONFLICT (artifact_id, issue_id, component_id) DO NOTHING",
            )
            .bind(artifact_id)
            .bind(&h.key)
            .bind(&h.component)
            .bind(h.severity)
            .bind(&h.fixed_versions)
            .execute(&mut *tx)
            .await?;
            continue;
        }
        let issue_id = upsert_issue(&mut tx, h).await?;
        arsenal_store::query(
            "INSERT INTO compat_xr_findings (artifact_id, issue_id, component_id, severity, \
             fixed_versions) VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (artifact_id, issue_id, component_id) DO NOTHING",
        )
        .bind(artifact_id)
        .bind(&issue_id)
        .bind(&h.component)
        .bind(h.severity)
        .bind(&h.fixed_versions)
        .execute(&mut *tx)
        .await?;
    }
    arsenal_store::query(
        "INSERT INTO compat_xr_artifacts (artifact_id, repository_id, findings_at, updated_at) \
         VALUES ($1, $2, now(), now()) ON CONFLICT (artifact_id) DO UPDATE SET \
         findings_at = now(), updated_at = now()",
    )
    .bind(artifact_id)
    .bind(repository_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Ingest `artifact_id` unless its findings are newer than its last native
/// scan (for readers of artifacts scanned before the worker ran).
pub async fn ensure(
    db: &StorePool,
    storage: Option<&StorageRegistry>,
    artifact_id: Uuid,
) -> arsenal_store::Result<()> {
    let stale: Option<bool> = arsenal_store::query_scalar(
        "SELECT x.findings_at IS NULL OR x.findings_at < \
           (SELECT max(completed_at) FROM scan_results r WHERE r.artifact_id = $1) \
         FROM (SELECT $1::uuid AS id) a \
         LEFT JOIN compat_xr_artifacts x ON x.artifact_id = a.id",
    )
    .bind(artifact_id)
    .fetch_one(db)
    .await?;
    if stale.unwrap_or(true) {
        ingest(db, storage, artifact_id, true).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Enrichment
// ---------------------------------------------------------------------------

/// The advisory feeds enrichment reads (`COMPAT_XR_OSV_URL`,
/// `COMPAT_XR_NVD_URL`, `NVD_API_KEY`; an empty URL switches a feed off).
#[derive(Clone)]
pub struct Feeds {
    pub http: reqwest::Client,
    pub osv: String,
    pub nvd: String,
    pub nvd_key: Option<String>,
}

impl Feeds {
    pub fn from_env() -> Self {
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        Self::new(
            var("COMPAT_XR_OSV_URL", "https://api.osv.dev"),
            var(
                "COMPAT_XR_NVD_URL",
                "https://services.nvd.nist.gov/rest/json/cves/2.0",
            ),
            std::env::var("NVD_API_KEY").ok().filter(|k| !k.is_empty()),
        )
    }

    pub fn new(osv: String, nvd: String, nvd_key: Option<String>) -> Self {
        Self {
            http: crate::services::http_client::base_client_builder()
                .timeout(std::time::Duration::from_secs(20))
                .user_agent("arsenal-xray/1.0")
                .build()
                .unwrap_or_default(),
            osv: osv.trim_end_matches('/').to_string(),
            nvd,
            nvd_key,
        }
    }

    /// The pause between NVD requests: the public limit is 5 per 30 s
    /// without a key, 50 with one.
    pub fn nvd_interval(&self) -> std::time::Duration {
        if self.nvd_key.is_some() {
            std::time::Duration::from_millis(700)
        } else {
            std::time::Duration::from_millis(6500)
        }
    }
}

/// Feed answer: the record, gone (`404`/empty), or a failure to retry.
enum Fetched {
    Record(Value),
    Gone,
    Failed,
}

async fn fetch(req: reqwest::RequestBuilder) -> Fetched {
    match req.send().await {
        Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => Fetched::Gone,
        Ok(r) if r.status().is_success() => match r.json::<Value>().await {
            Ok(v) => Fetched::Record(v),
            Err(_) => Fetched::Failed,
        },
        _ => Fetched::Failed,
    }
}

/// Retries before a feed gives up on an issue.
const MAX_TRIES: i32 = 5;

/// The UPDATE of [`apply`] with its feed timestamp column (static SQL).
macro_rules! apply_sql {
    ($stamp:ident) => {
        concat!(
            "UPDATE compat_xr_issues SET \
           summary = CASE WHEN $2::text IS NOT NULL AND ($2 <> '') AND source_summary = false \
                          THEN $2 ELSE summary END, \
           source_summary = source_summary OR ($2::text IS NOT NULL AND $2 <> ''), \
           description = CASE WHEN $3::text IS NOT NULL AND (description = '' OR $4 = 'osv') \
                              THEN $3 ELSE description END, \
           aliases = (SELECT json_group_array(value) FROM ( \
             SELECT value FROM json_each(aliases) UNION SELECT value FROM json_each($5) \
             EXCEPT SELECT issue_key)), \
           published = COALESCE(published, $6::timestamptz), \
           cwe = (SELECT json_group_array(value) FROM ( \
             SELECT value FROM json_each(cwe) UNION SELECT value FROM json_each($7))), \
           refs = CASE WHEN jsonb_array_length(refs) = 0 THEN $8 ELSE refs END, \
           cvss_v2_vector = COALESCE(cvss_v2_vector, $9), \
           cvss_v2_score = COALESCE(cvss_v2_score, $10), \
           cvss_v3_vector = COALESCE(cvss_v3_vector, $11), \
           cvss_v3_score = COALESCE(cvss_v3_score, $12), \
           cvss_v4_vector = COALESCE(cvss_v4_vector, $13), \
           osv_affected = COALESCE($14, osv_affected), \
           ",
            stringify!($stamp),
            " = now(), updated_at = now() \
         WHERE issue_id = $1",
        )
    };
}

/// Write what an advisory record adds to `issue_id`; `source` is `osv` or
/// `nvd` (its timestamp is set).
async fn apply(
    db: &StorePool,
    issue_id: &str,
    adv: &Advisory,
    source: &str,
) -> arsenal_store::Result<()> {
    let v2_score = adv.cvss_v2.as_deref().and_then(cvss::v2_score);
    let v3_score = adv.cvss_v3.as_deref().and_then(cvss::v3_score);
    let sql = if source == "osv" {
        apply_sql!(osv_at)
    } else {
        apply_sql!(nvd_at)
    };
    arsenal_store::query(sql)
        .bind(issue_id)
        .bind(&adv.summary)
        .bind(&adv.description)
        .bind(source)
        .bind(&adv.aliases)
        .bind(&adv.published)
        .bind(&adv.cwe)
        .bind(json!(adv.references))
        .bind(&adv.cvss_v2)
        .bind(v2_score)
        .bind(&adv.cvss_v3)
        .bind(v3_score)
        .bind(&adv.cvss_v4)
        .bind(&adv.affected)
        .execute(db)
        .await?;
    Ok(())
}

/// Count a failed fetch; the feed gives up after [`MAX_TRIES`].
async fn failed(
    db: &StorePool,
    issue_id: &str,
    source: &str,
    gone: bool,
) -> arsenal_store::Result<()> {
    let sql = if source == "osv" {
        "UPDATE compat_xr_issues SET osv_tries = osv_tries + 1, \
         osv_at = CASE WHEN $2 OR osv_tries + 1 >= $3 THEN now() ELSE osv_at END \
         WHERE issue_id = $1"
    } else {
        "UPDATE compat_xr_issues SET nvd_tries = nvd_tries + 1, \
         nvd_at = CASE WHEN $2 OR nvd_tries + 1 >= $3 THEN now() ELSE nvd_at END \
         WHERE issue_id = $1"
    };
    arsenal_store::query(sql)
        .bind(issue_id)
        .bind(gone)
        .bind(MAX_TRIES)
        .execute(db)
        .await?;
    Ok(())
}

/// Read issue `issue_id` from OSV (`osv_id`, else its key).
async fn osv_one(
    db: &StorePool,
    feeds: &Feeds,
    issue_id: &str,
    id: &str,
) -> arsenal_store::Result<()> {
    let url = format!("{}/v1/vulns/{}", feeds.osv, id);
    match fetch(feeds.http.get(url)).await {
        Fetched::Record(rec) => apply(db, issue_id, &parse_osv(&rec), "osv").await,
        Fetched::Gone => failed(db, issue_id, "osv", true).await,
        Fetched::Failed => failed(db, issue_id, "osv", false).await,
    }
}

/// Read CVE `key` of issue `issue_id` from NVD.
async fn nvd_one(
    db: &StorePool,
    feeds: &Feeds,
    issue_id: &str,
    key: &str,
) -> arsenal_store::Result<()> {
    let mut req = feeds.http.get(&feeds.nvd).query(&[("cveId", key)]);
    if let Some(k) = &feeds.nvd_key {
        req = req.header("apiKey", k);
    }
    match fetch(req).await {
        Fetched::Record(body) => match parse_nvd(&body) {
            Some(adv) => apply(db, issue_id, &adv, "nvd").await,
            None => failed(db, issue_id, "nvd", true).await,
        },
        Fetched::Gone => failed(db, issue_id, "nvd", true).await,
        Fetched::Failed => failed(db, issue_id, "nvd", false).await,
    }
}

/// Enrich issues not read from OSV yet (up to `limit`), and with `nvd` one
/// CVE from NVD. Returns how many feed requests were made.
pub async fn enrich_pending(
    db: &StorePool,
    feeds: &Feeds,
    limit: i64,
    nvd: bool,
) -> arsenal_store::Result<usize> {
    let mut calls = 0;
    if !feeds.osv.is_empty() {
        let pending: Vec<(String, String, Option<String>)> = arsenal_store::query_as(
            "SELECT issue_id, issue_key, osv_id FROM compat_xr_issues \
             WHERE osv_at IS NULL AND provider <> 'Custom' ORDER BY created_at LIMIT $1",
        )
        .bind(limit)
        .fetch_all(db)
        .await?;
        for (issue_id, key, osv_id) in pending {
            calls += 1;
            osv_one(db, feeds, &issue_id, &osv_id.unwrap_or(key)).await?;
        }
    }
    if nvd && !feeds.nvd.is_empty() {
        let next: Option<(String, String)> = arsenal_store::query_as(
            "SELECT issue_id, issue_key FROM compat_xr_issues WHERE nvd_at IS NULL \
             AND issue_key LIKE 'CVE-%' AND provider <> 'Custom' ORDER BY created_at LIMIT 1",
        )
        .fetch_optional(db)
        .await?;
        if let Some((issue_id, key)) = next {
            calls += 1;
            nvd_one(db, feeds, &issue_id, &key).await?;
        }
    }
    Ok(calls)
}

/// The feeds of on-demand enrichment (read once from the environment).
pub fn shared_feeds() -> &'static Feeds {
    static FEEDS: OnceLock<Feeds> = OnceLock::new();
    FEEDS.get_or_init(Feeds::from_env)
}

/// Enrich, before a reader shows them, the given issues that no feed has
/// read yet: every one from OSV, and up to `nvd_max` CVEs from NVD.
pub async fn enrich_issues(
    db: &StorePool,
    feeds: &Feeds,
    issue_ids: &[String],
    nvd_max: usize,
) -> arsenal_store::Result<()> {
    if issue_ids.is_empty() {
        return Ok(());
    }
    let rows: Vec<(String, String, Option<String>, bool, bool)> = arsenal_store::query_as(
        "SELECT issue_id, issue_key, osv_id, osv_at IS NULL, \
         nvd_at IS NULL AND issue_key LIKE 'CVE-%' FROM compat_xr_issues \
         WHERE issue_id = ANY($1) AND provider <> 'Custom' ORDER BY issue_id",
    )
    .bind(issue_ids)
    .fetch_all(db)
    .await?;
    let mut nvd_left = nvd_max;
    for (issue_id, key, osv_id, osv_due, nvd_due) in rows {
        if osv_due && !feeds.osv.is_empty() {
            osv_one(db, feeds, &issue_id, osv_id.as_deref().unwrap_or(&key)).await?;
        }
        if nvd_due && nvd_left > 0 && !feeds.nvd.is_empty() {
            nvd_left -= 1;
            nvd_one(db, feeds, &issue_id, &key).await?;
        }
    }
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
