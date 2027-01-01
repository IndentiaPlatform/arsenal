//! The component export of `POST /xray/api/v2/component/exportDetails`
//! (plan task 7.1, REQ-XRAY-DATA-030-037): request validation, the zip entry
//! names and the documents, all pure.
//!
//! - CycloneDX 1.7 JSON and XML (any `cyclonedx_version` is ignored), with
//!   VEX `vulnerabilities[]` when `vex` is set
//! - SPDX 2.3 JSON and XLSX, SPDX 3.0 JSON-LD (with `security_Vulnerability`,
//!   `hasAssociatedVulnerability` and CVSS assessment relationships when
//!   `vex` is set) and XLSX
//! - the security, licence, violation and operational-risk exports as
//!   json/csv/pdf, plus `Scan_Status.csv` with csv
//!
//! A model component (`pickle://model.pkl:<sha256>` or `pickle:model.pkl:<sha256>`)
//! is a `machine-learning-model` with the `pkg:model/<format>/<file>@<sha256>` purl.

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::{name_version, purl, spdx_xlsx, xml_escape, Component, Sbom, Vulnerability, TOOL};
use crate::compat::scan::cvss;
use crate::compat::scan::inventory::model;
use crate::compat::scan::view::{ComponentView, IssueView};
use crate::compat::xray::report_model::{to_csv, to_pdf};

/// The `400` texts of the export, in check order.
pub mod errors {
    pub const MISSING: &str = "One parameter or more are missing";
    pub const NOT_SUPPORTED: &str = "Format is not supported";
    /// The deprecated v1 path (sic).
    pub const NONE_SELECTED: &str = "Non of the export options were selected";
}

/// A tabular content export (`output_format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    Json,
    Csv,
    Pdf,
}

impl Table {
    pub fn extension(self) -> &'static str {
        match self {
            Table::Json => "json",
            Table::Csv => "csv",
            Table::Pdf => "pdf",
        }
    }
}

/// What the request selects.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selection {
    /// CycloneDX: `Some(true)` for XML.
    pub cyclonedx_xml: Option<bool>,
    /// SPDX: `(version 3, xlsx)`.
    pub spdx: Option<(bool, bool)>,
    pub vex: bool,
    pub vulnerabilities: bool,
    pub license: bool,
    pub violations: bool,
    pub operational_risk: bool,
    pub table: Option<Table>,
    pub exclude_unknown_license: bool,
    pub include_ignored_violations: bool,
}

/// A validated export request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub package_type: String,
    pub component_name: String,
    /// `<repo>/<path>`.
    pub path: String,
    pub select: Selection,
}

fn text<'a>(body: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn flag(body: &Map<String, Value>, key: &str) -> bool {
    body.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Validates an export request; `v1` is the deprecated path, which reads no
/// content flag.
pub fn parse(body: &Map<String, Value>, v1: bool) -> Result<Request, &'static str> {
    let (Some(package_type), Some(component_name), Some(path)) = (
        text(body, "package_type"),
        text(body, "component_name"),
        text(body, "path"),
    ) else {
        return Err(errors::MISSING);
    };
    if v1 {
        return Err(errors::NONE_SELECTED);
    }
    let mut s = Selection {
        vex: flag(body, "vex"),
        vulnerabilities: flag(body, "vulnerabilities"),
        license: flag(body, "license"),
        violations: flag(body, "violations"),
        operational_risk: flag(body, "operational_risk"),
        exclude_unknown_license: flag(body, "exclude_unknown_license"),
        include_ignored_violations: flag(body, "include_ignored_violations"),
        ..Selection::default()
    };
    if flag(body, "cyclonedx") {
        s.cyclonedx_xml = Some(
            match text(body, "cyclonedx_format").map(str::to_ascii_lowercase) {
                None => return Err(errors::MISSING),
                Some(f) if f == "json" => false,
                Some(f) if f == "xml" => true,
                Some(_) => return Err(errors::NOT_SUPPORTED),
            },
        );
    }
    if flag(body, "spdx") {
        let xlsx = match text(body, "spdx_format").map(str::to_ascii_lowercase) {
            None => return Err(errors::MISSING),
            Some(f) if f == "json" => false,
            Some(f) if f == "xlsx" => true,
            Some(_) => return Err(errors::NOT_SUPPORTED),
        };
        let v3 = text(body, "spdx_version").is_some_and(|v| v.starts_with('3'));
        s.spdx = Some((v3, xlsx));
    }
    if s.vulnerabilities || s.license || s.violations || s.operational_risk {
        s.table = Some(
            match text(body, "output_format").map(str::to_ascii_lowercase) {
                None => return Err(errors::MISSING),
                Some(f) if f == "json" => Table::Json,
                Some(f) if f == "csv" => Table::Csv,
                Some(f) if f == "pdf" => Table::Pdf,
                Some(_) => return Err(errors::NOT_SUPPORTED),
            },
        );
    }
    if s.cyclonedx_xml.is_none() && s.spdx.is_none() && s.table.is_none() {
        return Err(errors::NONE_SELECTED);
    }
    Ok(Request {
        package_type: package_type.to_string(),
        component_name: component_name.to_string(),
        path: path.to_string(),
        select: s,
    })
}

/// The `<Type>_<sha suffix>` prefix of every zip entry (`Npm_3a6c1f0e2b9d`).
pub fn prefix(package_type: &str, sha256: &str) -> String {
    let mut chars = package_type.chars();
    let ty: String = match chars.next() {
        Some(c) => c
            .to_uppercase()
            .chain(chars.flat_map(char::to_lowercase))
            .collect(),
        None => "Generic".into(),
    };
    let sha: String = sha256
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_hexdigit)
        .collect();
    let suffix = if sha.len() > 12 {
        &sha[sha.len() - 12..]
    } else if sha.is_empty() {
        "0"
    } else {
        &sha
    };
    format!("{ty}_{suffix}")
}

/// Everything the documents are written from.
#[derive(Debug, Clone)]
pub struct Input {
    pub serial: Uuid,
    pub created: DateTime<Utc>,
    pub package_type: String,
    /// The requested `name:version`.
    pub component_name: String,
    /// `<repo>/<path>`.
    pub path: String,
    pub sha256: String,
    pub components: Vec<ComponentView>,
    pub issues: Vec<IssueView>,
}

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

/// `(format, file, sha256)` of a model component id.
pub fn model_parts(id: &str) -> Option<(&str, &str, &str)> {
    // A model inside an image is `model://<format>:<file>:<sha256>`.
    let id = id.strip_prefix("model://").unwrap_or(id);
    let (scheme, rest) = id.split_once("://").or_else(|| id.split_once(':'))?;
    if !model::is_format(scheme) {
        return None;
    }
    let (file, sha) = rest.rsplit_once(':')?;
    (!file.is_empty() && !sha.is_empty()).then_some((scheme, file, sha))
}

/// `(file, sha256)` of a generic file's component id
/// (`generic://sha256:<sha>/<file>`).
pub fn generic_parts(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("generic://sha256:")?;
    let (sha, file) = rest.split_once('/')?;
    (!file.is_empty() && !sha.is_empty()).then_some((file, sha))
}

/// The purl of a component id (models and generic files included).
pub fn component_purl(id: &str) -> Option<String> {
    if let Some((file, sha)) = generic_parts(id) {
        return Some(format!("pkg:generic/{file}?checksum=sha256:{sha}"));
    }
    match model_parts(id) {
        Some((f, file, sha)) => Some(format!("pkg:model/{f}/{file}@{sha}")),
        None => purl(id),
    }
}

/// The name and version a component is listed with.
fn component_name_version(id: &str) -> (String, String) {
    if let Some((file, sha)) = generic_parts(id) {
        return (file.to_string(), sha.to_string());
    }
    match model_parts(id) {
        Some((_, file, sha)) => (file.to_string(), sha.to_string()),
        None => name_version(id),
    }
}

/// The `dependencies` of a document: the root depends on the packages found
/// inside it (an archive's content, REQ-XRAY-DATA-092). Empty when nothing is
/// nested, so a component without children has no `dependencies`.
pub fn nested_dependencies(root: &ComponentView, comps: &[ComponentView]) -> Vec<Value> {
    let refs: Vec<String> = comps
        .iter()
        .filter(|c| !c.is_root && c.path.is_some())
        .map(reference)
        .collect();
    if refs.is_empty() {
        return Vec::new();
    }
    vec![json!({ "ref": reference(root), "dependsOn": refs })]
}

fn is_unknown(l: &str) -> bool {
    l.is_empty() || l.eq_ignore_ascii_case("unknown")
}

/// The licences a component is listed with (`no-license` for a model
/// without one).
fn listed_licenses(c: &ComponentView) -> Vec<String> {
    let known: Vec<String> = c
        .licenses
        .iter()
        .filter(|l| !is_unknown(l))
        .cloned()
        .collect();
    if known.is_empty() && model_parts(&c.component_id).is_some() {
        vec!["no-license".into()]
    } else {
        known
    }
}

/// The components of an input, the root first, each once and only those
/// with a purl. A missing root is made from the requested `name:version`.
fn listed(input: &Input) -> (ComponentView, Vec<ComponentView>) {
    let root = input
        .components
        .iter()
        .find(|c| c.is_root)
        .cloned()
        .unwrap_or_else(|| ComponentView {
            component_id: format!(
                "{}://{}",
                input.package_type.to_ascii_lowercase(),
                input.component_name
            ),
            short_id: input.component_name.clone(),
            pkg_type: input.package_type.to_ascii_lowercase(),
            licenses: Vec::new(),
            is_root: true,
            path: None,
        });
    let mut all = vec![root.clone()];
    for c in &input.components {
        if !all.iter().any(|o| o.component_id == c.component_id) {
            all.push(c.clone());
        }
    }
    all.retain(|c| component_purl(&c.component_id).is_some());
    (root, all)
}

fn reference(c: &ComponentView) -> String {
    component_purl(&c.component_id).unwrap_or_else(|| c.component_id.clone())
}

fn stamp(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn cdx_type(c: &ComponentView) -> &'static str {
    if model_parts(&c.component_id).is_some() {
        "machine-learning-model"
    } else {
        "library"
    }
}

/// The SHA-256 a component is listed with: the artifact's for the root, a
/// model's own.
fn sha_of(c: &ComponentView, input: &Input) -> Option<String> {
    if let Some((_, _, sha)) = model_parts(&c.component_id) {
        return Some(sha.to_string());
    }
    (c.is_root && !input.sha256.trim().is_empty()).then(|| input.sha256.trim().to_string())
}

fn cdx_component(c: &ComponentView, input: &Input) -> Value {
    let (name, version) = component_name_version(&c.component_id);
    let mut m = Map::new();
    m.insert("bom-ref".into(), json!(reference(c)));
    m.insert("type".into(), json!(cdx_type(c)));
    m.insert("name".into(), json!(name));
    m.insert("version".into(), json!(version));
    if let Some(sha) = sha_of(c, input) {
        m.insert(
            "hashes".into(),
            json!([{ "alg": "SHA-256", "content": sha }]),
        );
    }
    let lic: Vec<Value> = listed_licenses(c)
        .into_iter()
        .map(|l| json!({ "license": { "name": l } }))
        .collect();
    if !lic.is_empty() {
        m.insert("licenses".into(), Value::Array(lic));
    }
    if let Some(p) = component_purl(&c.component_id) {
        m.insert("purl".into(), json!(p));
    }
    Value::Object(m)
}

// ---------------------------------------------------------------------------
// Vulnerabilities
// ---------------------------------------------------------------------------

/// The CVSS v3 qualitative severity of a score.
pub fn v3_severity(score: f64) -> &'static str {
    if score >= 9.0 {
        "critical"
    } else if score >= 7.0 {
        "high"
    } else if score >= 4.0 {
        "medium"
    } else if score > 0.0 {
        "low"
    } else {
        "none"
    }
}

fn cdx_severity(s: &str) -> &'static str {
    match s.to_ascii_lowercase().as_str() {
        "critical" => "critical",
        "high" => "high",
        "medium" => "medium",
        "low" => "low",
        "information" | "info" => "info",
        _ => "unknown",
    }
}

fn v3_score(i: &IssueView) -> Option<(f64, String)> {
    let v = i.cvss_v3_vector.as_ref()?;
    Some((i.cvss_v3_score.or_else(|| cvss::v3_score(v))?, v.clone()))
}

fn v2_score(i: &IssueView) -> Option<(f64, String)> {
    let v = i.cvss_v2_vector.as_ref()?;
    Some((i.cvss_v2_score.or_else(|| cvss::v2_score(v))?, v.clone()))
}

/// The CycloneDX VEX entries: one per CVE (the issue id when it has none),
/// affecting the components the issue hits.
pub fn cdx_vulnerabilities(input: &Input) -> Vec<Value> {
    let (_, comps) = listed(input);
    let mut out: Vec<(String, Value)> = Vec::new();
    for i in &input.issues {
        let ids = {
            let cves = i.cves();
            if cves.is_empty() {
                vec![i.issue_id.clone()]
            } else {
                cves
            }
        };
        let affects: Vec<Value> = i
            .components
            .iter()
            .filter_map(|id| comps.iter().find(|c| &c.component_id == id))
            .map(|c| json!({ "ref": reference(c) }))
            .collect();
        let mut ratings = Vec::new();
        if let Some((score, vector)) = v3_score(i) {
            ratings.push(json!({
                "score": score,
                "severity": v3_severity(score),
                "method": if vector.starts_with("CVSS:3.0") { "CVSSv3" } else { "CVSSv31" },
                "vector": vector,
            }));
        }
        if let Some((score, vector)) = v2_score(i) {
            ratings.push(json!({ "score": score, "method": "CVSSv2", "vector": vector }));
        }
        if ratings.is_empty() {
            ratings.push(json!({ "severity": cdx_severity(&i.severity) }));
        }
        for id in ids {
            if out.iter().any(|(o, _)| *o == id) {
                continue;
            }
            let mut v = json!({
                "bom-ref": format!("{id}-{}", i.issue_id),
                "id": id,
                "source": { "name": i.provider },
                "ratings": ratings,
                "description": if i.summary.is_empty() { &i.description } else { &i.summary },
                "analysis": { "state": "in_triage" },
                "affects": affects,
            });
            let cwes: Vec<u64> = i
                .cwe
                .iter()
                .filter_map(|c| c.trim_start_matches("CWE-").parse().ok())
                .collect();
            if !cwes.is_empty() {
                v["cwes"] = json!(cwes);
            }
            if let Some(p) = i.published {
                v["published"] = json!(stamp(&p));
            }
            if !i.fixed_versions.is_empty() {
                v["recommendation"] = json!(format!("Upgrade to {}", i.fixed_versions.join(", ")));
            }
            out.push((id, v));
        }
    }
    out.into_iter().map(|(_, v)| v).collect()
}

// ---------------------------------------------------------------------------
// CycloneDX 1.7
// ---------------------------------------------------------------------------

pub const CDX_VERSION: &str = "1.7";
const CDX_NS: &str = "http://cyclonedx.org/schema/bom/1.7";

/// The CycloneDX 1.7 JSON document. A component without children has no
/// `dependencies`.
pub fn cyclonedx_json(input: &Input, vex: bool) -> Value {
    let (root, comps) = listed(input);
    let mut doc = json!({
        "bomFormat": "CycloneDX",
        "specVersion": CDX_VERSION,
        "serialNumber": format!("urn:uuid:{}", input.serial),
        "version": 1,
        "metadata": {
            "timestamp": stamp(&input.created),
            "lifecycles": [{ "phase": "operations" }],
            "tools": { "components": [{
                "type": "application",
                "name": TOOL,
                "publisher": "Arsenal",
            }] },
            "component": cdx_component(&root, input),
        },
        "components": comps.iter().map(|c| cdx_component(c, input)).collect::<Vec<_>>(),
    });
    let deps = nested_dependencies(&root, &comps);
    if !deps.is_empty() {
        doc["dependencies"] = Value::Array(deps);
    }
    if vex {
        doc["vulnerabilities"] = json!(cdx_vulnerabilities(input));
    }
    doc
}

fn xml_component(c: &ComponentView, input: &Input, tag: &str, out: &mut String) {
    let (name, version) = component_name_version(&c.component_id);
    out.push_str(&format!(
        "<{tag} type=\"{}\" bom-ref=\"{}\"><name>{}</name><version>{}</version>",
        cdx_type(c),
        xml_escape(&reference(c)),
        xml_escape(&name),
        xml_escape(&version)
    ));
    if let Some(sha) = sha_of(c, input) {
        out.push_str(&format!(
            "<hashes><hash alg=\"SHA-256\">{}</hash></hashes>",
            xml_escape(&sha)
        ));
    }
    let lic = listed_licenses(c);
    if !lic.is_empty() {
        out.push_str("<licenses>");
        for l in lic {
            out.push_str(&format!(
                "<license><name>{}</name></license>",
                xml_escape(&l)
            ));
        }
        out.push_str("</licenses>");
    }
    if let Some(p) = component_purl(&c.component_id) {
        out.push_str(&format!("<purl>{}</purl>", xml_escape(&p)));
    }
    out.push_str(&format!("</{tag}>"));
}

/// The CycloneDX 1.7 XML document.
pub fn cyclonedx_xml(input: &Input, vex: bool) -> String {
    let (root, comps) = listed(input);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<bom xmlns=\"{CDX_NS}\" serialNumber=\"urn:uuid:{}\" version=\"1\"><metadata><timestamp>{}</timestamp><lifecycles><lifecycle><phase>operations</phase></lifecycle></lifecycles><tools><components><component type=\"application\"><publisher>Arsenal</publisher><name>{TOOL}</name></component></components></tools>",
        input.serial,
        stamp(&input.created)
    );
    xml_component(&root, input, "component", &mut out);
    out.push_str("</metadata><components>");
    for c in &comps {
        xml_component(c, input, "component", &mut out);
    }
    out.push_str("</components>");
    if vex {
        out.push_str("<vulnerabilities>");
        for v in cdx_vulnerabilities(input) {
            let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            out.push_str(&format!(
                "<vulnerability bom-ref=\"{}\"><id>{}</id><source><name>{}</name></source><ratings>",
                xml_escape(&s("bom-ref")),
                xml_escape(&s("id")),
                xml_escape(v["source"]["name"].as_str().unwrap_or(""))
            ));
            for r in v["ratings"].as_array().into_iter().flatten() {
                out.push_str("<rating>");
                if let Some(score) = r.get("score").and_then(Value::as_f64) {
                    out.push_str(&format!("<score>{score}</score>"));
                }
                if let Some(sev) = r.get("severity").and_then(Value::as_str) {
                    out.push_str(&format!("<severity>{sev}</severity>"));
                }
                if let Some(m) = r.get("method").and_then(Value::as_str) {
                    out.push_str(&format!("<method>{m}</method>"));
                }
                if let Some(vec) = r.get("vector").and_then(Value::as_str) {
                    out.push_str(&format!("<vector>{}</vector>", xml_escape(vec)));
                }
                out.push_str("</rating>");
            }
            out.push_str(&format!(
                "</ratings><description>{}</description><analysis><state>in_triage</state></analysis><affects>",
                xml_escape(&s("description"))
            ));
            for a in v["affects"].as_array().into_iter().flatten() {
                out.push_str(&format!(
                    "<target><ref>{}</ref></target>",
                    xml_escape(a["ref"].as_str().unwrap_or(""))
                ));
            }
            out.push_str("</affects></vulnerability>");
        }
        out.push_str("</vulnerabilities>");
    }
    out.push_str("</bom>\n");
    out
}

// ---------------------------------------------------------------------------
// SPDX
// ---------------------------------------------------------------------------

/// The input as the SPDX 2.3 writer's [`Sbom`].
pub fn as_sbom(input: &Input) -> Sbom {
    let (root, comps) = listed(input);
    let comp = |c: &ComponentView| Component {
        id: c.component_id.clone(),
        licenses: c.licenses.clone(),
    };
    Sbom {
        serial: input.serial,
        created: input.created,
        root: comp(&root),
        components: comps.iter().skip(1).map(comp).collect(),
        vulnerabilities: input
            .issues
            .iter()
            .flat_map(|i| {
                i.components.iter().map(move |c| Vulnerability {
                    id: i.cves().into_iter().next().unwrap_or(i.issue_id.clone()),
                    component: c.clone(),
                    severity: i.severity.clone(),
                    fixed_versions: i.fixed_versions.clone(),
                })
            })
            .collect(),
    }
}

/// The SPDX 2.3 JSON document.
pub fn spdx2_json(input: &Input) -> Value {
    super::spdx_json(&as_sbom(input))
}

pub const SPDX3_CONTEXT: &str = "https://spdx.org/rdf/3.0.1/spdx-context.jsonld";

fn spdx3_id(serial: &Uuid, kind: &str, s: &str) -> String {
    let body: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("https://github.com/IndentiaPlatform/arsenal/spdx/{serial}#SPDXRef-{kind}-{body}")
}

/// A VEX fixedIn target must be an actual fixed version, never the deployed
/// vulnerable package. IssueView folds fixes across components, so only use
/// exact, newer npm releases when attribution to one component is unambiguous.
fn fixed_npm_releases(issue: &IssueView) -> std::collections::BTreeSet<String> {
    let mut releases = std::collections::BTreeSet::new();
    let [component] = issue.components.as_slice() else {
        return releases;
    };
    if issue.provider != crate::compat::scan::findings::PROVIDER || !component.starts_with("npm://")
    {
        return releases;
    }
    let Some((package, installed)) = component.rsplit_once(':') else {
        return releases;
    };
    let Ok(installed) = semver::Version::parse(installed) else {
        return releases;
    };
    for fix in &issue.fixed_versions {
        let version = fix
            .strip_prefix('[')
            .and_then(|v| v.strip_suffix(']'))
            .unwrap_or(fix);
        if let Ok(v) = semver::Version::parse(version) {
            if v.cmp_precedence(&installed).is_gt() {
                releases.insert(format!("{package}:{version}"));
            }
        }
    }
    releases
}

/// The SPDX 3.0 JSON-LD document. With `vex`, one `security_Vulnerability`
/// per issue (named by the issue id), a `hasAssociatedVulnerability`
/// relationship from each hit package, and the CVSS assessments.
pub fn spdx3_json(input: &Input, vex: bool) -> Value {
    let (root, comps) = listed(input);
    let ci = "_:creationinfo";
    let tool_id = spdx3_id(&input.serial, "Tool", TOOL);
    let pkg_id = |c: &ComponentView| spdx3_id(&input.serial, "Package", &reference(c));
    let mut graph: Vec<Value> = vec![
        json!({
            "type": "CreationInfo",
            "@id": ci,
            "specVersion": "3.0.1",
            "created": stamp(&input.created),
            "createdBy": [tool_id],
        }),
        json!({ "type": "Tool", "spdxId": tool_id, "creationInfo": ci, "name": TOOL }),
    ];
    let mut elements: Vec<String> = Vec::new();
    for c in &comps {
        let (name, version) = component_name_version(&c.component_id);
        let mut p = json!({
            "type": "software_Package",
            "spdxId": pkg_id(c),
            "creationInfo": ci,
            "name": name,
            "software_packageVersion": version,
        });
        if let Some(u) = component_purl(&c.component_id) {
            p["software_packageUrl"] = json!(u);
        }
        if model_parts(&c.component_id).is_some() {
            p["software_primaryPurpose"] = json!("model");
        }
        elements.push(pkg_id(c));
        graph.push(p);
    }
    let mut rels: Vec<Value> = Vec::new();
    let mut n = 0usize;
    let mut rel = |from: &str, ty: &str, to: Vec<String>| {
        n += 1;
        json!({
            "type": "Relationship",
            "spdxId": spdx3_id(&input.serial, "Relationship", &n.to_string()),
            "creationInfo": ci,
            "from": from,
            "relationshipType": ty,
            "to": to,
        })
    };
    let others: Vec<String> = comps
        .iter()
        .filter(|c| c.component_id != root.component_id)
        .map(pkg_id)
        .collect();
    if !others.is_empty() {
        rels.push(rel(&pkg_id(&root), "contains", others));
    }
    let mut fixes = std::collections::BTreeMap::new();
    if vex {
        for i in &input.issues {
            let vid = spdx3_id(&input.serial, "Vulnerability", &i.issue_id);
            let mut v = json!({
                "type": "security_Vulnerability",
                "spdxId": vid,
                "creationInfo": ci,
                "name": i.issue_id,
                "summary": if i.summary.is_empty() { &i.issue_key } else { &i.summary },
                "description": i.description,
                "security_publishedTime": stamp(&i.published.unwrap_or(i.created_at)),
            });
            let ext: Vec<Value> = i
                .cves()
                .into_iter()
                .map(|c| json!({ "type": "ExternalIdentifier", "externalIdentifierType": "cve", "identifier": c }))
                .collect();
            if !ext.is_empty() {
                v["externalIdentifier"] = json!(ext);
            }
            elements.push(vid.clone());
            graph.push(v);
            for c in i
                .components
                .iter()
                .filter_map(|id| comps.iter().find(|c| &c.component_id == id))
            {
                let p = pkg_id(c);
                rels.push(rel(&p, "hasAssociatedVulnerability", vec![vid.clone()]));
                for fixed in fixed_npm_releases(i) {
                    let Some(url) = purl(&fixed) else {
                        continue;
                    };
                    let next = fixes.len() + 1;
                    let target = fixes.entry(url.clone()).or_insert_with(|| {
                        let id = spdx3_id(&input.serial, "Remediation", &next.to_string());
                        let (name, version) = component_name_version(&fixed);
                        // Referenced only by fixedIn. It is not a member of the deployed SBOM.
                        graph.push(json!({"type":"software_Package", "spdxId":id, "creationInfo":ci,
                            "name":name, "software_packageVersion":version, "software_packageUrl":url}));
                        id
                    });
                    let mut fixed_in = rel(&vid, "fixedIn", vec![target.clone()]);
                    fixed_in["type"] = json!("security_VexFixedVulnAssessmentRelationship");
                    fixed_in["security_assessedElement"] = json!(target);
                    fixed_in["security_vexVersion"] = json!("1");
                    rels.push(fixed_in);
                }
                let mut assess = |ty: &str, score: f64, vector: String, sev: Option<&str>| {
                    let mut a = rel(&vid, "hasAssessmentFor", vec![p.clone()]);
                    a["type"] = json!(ty);
                    a["security_assessedElement"] = json!(p);
                    a["security_score"] = json!(score);
                    a["security_vectorString"] = json!(vector);
                    if let Some(s) = sev {
                        a["security_severity"] = json!(s);
                    }
                    rels.push(a);
                };
                if let Some((score, vector)) = v3_score(i) {
                    assess(
                        "security_CvssV3VulnAssessmentRelationship",
                        score,
                        vector,
                        Some(v3_severity(score)),
                    );
                }
                if let Some((score, vector)) = v2_score(i) {
                    assess(
                        "security_CvssV2VulnAssessmentRelationship",
                        score,
                        vector,
                        None,
                    );
                }
            }
        }
    }
    elements.extend(
        rels.iter()
            .filter_map(|r| r["spdxId"].as_str().map(str::to_string)),
    );
    let sbom_id = spdx3_id(&input.serial, "Sbom", "1");
    graph.push(json!({
        "type": "software_Sbom",
        "spdxId": sbom_id,
        "creationInfo": ci,
        "rootElement": [pkg_id(&root)],
        "element": elements,
        "software_sbomType": ["deployed"],
    }));
    graph.push(json!({
        "type": "SpdxDocument",
        "spdxId": spdx3_id(&input.serial, "Document", "1"),
        "creationInfo": ci,
        "name": input.path,
        "dataLicense": "https://spdx.org/licenses/CC0-1.0",
        "rootElement": [sbom_id],
        "element": [],
    }));
    graph.extend(rels);
    json!({ "@context": SPDX3_CONTEXT, "@graph": graph })
}

// ---------------------------------------------------------------------------
// Tabular exports
// ---------------------------------------------------------------------------

/// The security export rows: one per issue and hit component.
pub fn security_rows(input: &Input) -> Vec<Value> {
    let mut out = Vec::new();
    for i in &input.issues {
        for c in &i.components {
            let (name, version) = component_name_version(c);
            let cves: Vec<Value> = i
                .cves()
                .into_iter()
                .map(|cve| {
                    json!({
                        "cve": cve,
                        "cvss_v2": i.cvss_v2_vector.as_ref().map(|v| cvss::wire(i.cvss_v2_score, &cvss::v2_vector(v))),
                        "cvss_v3": i.cvss_v3_vector.as_ref().map(|v| cvss::wire(i.cvss_v3_score, v)),
                    })
                })
                .collect();
            out.push(json!({
                "id": i.issue_id,
                "summary": if i.summary.is_empty() { &i.issue_key } else { &i.summary },
                "description": i.description,
                "severity": i.severity,
                "issue_type": i.issue_type,
                "provider": i.provider,
                "cves": cves,
                "component": name,
                "component_id": c,
                "component_versions": {
                    "id": c,
                    "vulnerable_versions": [version],
                    "fixed_versions": i.fixed_versions,
                },
                "published": stamp(&i.published.unwrap_or(i.created_at)),
                "edited": stamp(&i.created_at),
            }));
        }
    }
    out
}

/// The licence export rows: one per component and licence.
pub fn license_rows(input: &Input, exclude_unknown: bool) -> Vec<Value> {
    let mut out = Vec::new();
    for c in &input.components {
        let (name, version) = component_name_version(&c.component_id);
        let mut lic = c.licenses.clone();
        if lic.is_empty() {
            lic.push("Unknown".into());
        }
        for l in lic {
            if exclude_unknown && is_unknown(&l) {
                continue;
            }
            out.push(json!({
                "license_key": l,
                "license_name": crate::compat::xray::summary::license_full_name(&l),
                "component": name,
                "component_id": c.component_id,
                "version": version,
                "package_type": c.pkg_type,
                "unknown": is_unknown(&l),
                "references": crate::compat::xray::summary::license_urls(&l),
            }));
        }
    }
    out
}

/// The `Scan_Status.csv` of a csv export.
pub fn scan_status_csv(input: &Input) -> String {
    to_csv(&[json!({
        "artifact": input.path,
        "component": input.component_name,
        "package_type": input.package_type,
        "sha256": input.sha256,
        "scan_status": "DONE",
    })])
}

/// One tabular document.
pub fn table(title: &str, rows: &[Value], fmt: Table) -> Vec<u8> {
    match fmt {
        Table::Json => serde_json::to_vec(&json!({ "data": rows, "total_count": rows.len() }))
            .unwrap_or_default(),
        Table::Csv => to_csv(rows).into_bytes(),
        Table::Pdf => {
            let lines: Vec<String> = to_csv(rows).lines().map(str::to_string).collect();
            to_pdf(title, &lines)
        }
    }
}

/// The rows the database supplies for the violation and operational-risk
/// exports (the report row shapes).
#[derive(Debug, Clone, Default)]
pub struct Extra {
    pub violations: Vec<Value>,
    pub operational_risk: Vec<Value>,
}

/// The zip entries of a request, in order.
pub fn entries(
    req: &Request,
    input: &Input,
    extra: &Extra,
) -> std::io::Result<Vec<(String, Vec<u8>)>> {
    let p = prefix(&req.package_type, &input.sha256);
    let s = &req.select;
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(xml) = s.cyclonedx_xml {
        out.push(if xml {
            (
                format!("{p}_SBOM_Export_CycloneDX.xml"),
                cyclonedx_xml(input, s.vex).into_bytes(),
            )
        } else {
            (
                format!("{p}_SBOM_Export_CycloneDX.json"),
                serde_json::to_vec_pretty(&cyclonedx_json(input, s.vex)).unwrap_or_default(),
            )
        });
    }
    if let Some((v3, xlsx)) = s.spdx {
        let name = if v3 { "SPDX3" } else { "SPDX" };
        let bytes = match (v3, xlsx) {
            (_, true) => spdx_xlsx(&as_sbom(input))?,
            (true, false) => {
                serde_json::to_vec_pretty(&spdx3_json(input, s.vex)).unwrap_or_default()
            }
            (false, false) => serde_json::to_vec_pretty(&spdx2_json(input)).unwrap_or_default(),
        };
        out.push((
            format!(
                "{p}_SBOM_Export_{name}.{}",
                if xlsx { "xlsx" } else { "json" }
            ),
            bytes,
        ));
    }
    if let Some(fmt) = s.table {
        let ext = fmt.extension();
        if s.vulnerabilities {
            out.push((
                format!("{p}_Security_Export.{ext}"),
                table("Security Export", &security_rows(input), fmt),
            ));
        }
        if s.license {
            out.push((
                format!("{p}_License_Export.{ext}"),
                table(
                    "License Export",
                    &license_rows(input, s.exclude_unknown_license),
                    fmt,
                ),
            ));
        }
        if s.violations {
            let rows: Vec<Value> = extra
                .violations
                .iter()
                .filter(|r| {
                    s.include_ignored_violations
                        || r.get("status").and_then(Value::as_str) != Some("ignored")
                })
                .cloned()
                .collect();
            out.push((
                format!("{p}_Violations_Export.{ext}"),
                table("Violations Export", &rows, fmt),
            ));
        }
        if s.operational_risk {
            out.push((
                format!("{p}_Operational_Risk_Export.{ext}"),
                table("Operational Risk Export", &extra.operational_risk, fmt),
            ));
        }
        if fmt == Table::Csv {
            out.push((
                format!("{p}_Scan_Status.csv"),
                scan_status_csv(input).into_bytes(),
            ));
        }
    }
    Ok(out)
}

/// The zip of `entries`.
pub fn zip(entries: &[(String, Vec<u8>)]) -> std::io::Result<Vec<u8>> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in entries {
        zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .map_err(std::io::Error::other)?;
        zip.write_all(body)?;
    }
    Ok(zip.finish().map_err(std::io::Error::other)?.into_inner())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
