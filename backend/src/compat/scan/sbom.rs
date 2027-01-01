//! SBOM document writers (plan task 5.3, reused by phase 7).
//!
//! Pure functions from an [`Sbom`] (a root component, its dependencies with
//! licences, and the issues found on them) to the five documents the Xray
//! SBOM download serves: CycloneDX JSON and XML, and SPDX JSON, tag-value and
//! XLSX. The XLSX is a minimal single-sheet workbook written with the `zip`
//! crate already in the tree.

pub mod export;

use std::io::Write;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

/// The tool name the documents carry.
pub const TOOL: &str = "arsenal-xray";

/// One component of the document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Component {
    /// The Xray component id (`npm://lodash:4.17.15`).
    pub id: String,
    pub licenses: Vec<String>,
}

/// One issue on one component.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Vulnerability {
    /// The CVE when there is one, else the issue id.
    pub id: String,
    /// The Xray component id it was found on.
    pub component: String,
    pub severity: String,
    pub fixed_versions: Vec<String>,
}

/// Everything a document is written from.
#[derive(Debug, Clone, PartialEq)]
pub struct Sbom {
    pub serial: Uuid,
    pub created: DateTime<Utc>,
    pub root: Component,
    pub components: Vec<Component>,
    pub vulnerabilities: Vec<Vulnerability>,
}

/// A served document: its content type, file extension and bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub content_type: &'static str,
    pub extension: &'static str,
    pub bytes: Vec<u8>,
}

/// A selectable document kind (`format` and `output_file` of the request).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    CdxJson,
    CdxXml,
    SpdxJson,
    SpdxXlsx,
    SpdxTagValue,
}

/// The `400` texts of the SBOM download (REQ-XRAY-DATA-117), in check order.
pub mod errors {
    pub const NO_FORMAT: &str = "please provide format parameter (value can be cdx or spdk)";
    pub const BAD_FORMAT: &str = "please provide only valid values to format - cdx or spdx";
    pub const NO_OUTPUT: &str = "please provide 'output_file' parameter";
    pub const BAD_CDX: &str = "please provide a valid output file for cdx format - json or xml";
    pub const BAD_SPDX: &str =
        "please provide a valid output file for spdx format - json, xlsx or tagvalue";
}

/// The document kind of a request, or the `400` text, checking `format`
/// before `output_file`. Empty values count as missing.
pub fn select(format: Option<&str>, output_file: Option<&str>) -> Result<Kind, &'static str> {
    let format = format.map(str::trim).filter(|s| !s.is_empty());
    let output = output_file.map(str::trim).filter(|s| !s.is_empty());
    let cdx = match format {
        None => return Err(errors::NO_FORMAT),
        Some("cdx") => true,
        Some("spdx") => false,
        Some(_) => return Err(errors::BAD_FORMAT),
    };
    let Some(output) = output else {
        return Err(errors::NO_OUTPUT);
    };
    match (cdx, output) {
        (true, "json") => Ok(Kind::CdxJson),
        (true, "xml") => Ok(Kind::CdxXml),
        (true, _) => Err(errors::BAD_CDX),
        (false, "json") => Ok(Kind::SpdxJson),
        (false, "xlsx") => Ok(Kind::SpdxXlsx),
        (false, "tagvalue") => Ok(Kind::SpdxTagValue),
        (false, _) => Err(errors::BAD_SPDX),
    }
}

/// Writes the document of `kind`.
pub fn write(kind: Kind, sbom: &Sbom) -> std::io::Result<Document> {
    let (content_type, extension, bytes) = match kind {
        Kind::CdxJson => ("application/json", "json", to_json(&cyclonedx_json(sbom))),
        Kind::CdxXml => ("application/xml", "xml", cyclonedx_xml(sbom).into_bytes()),
        Kind::SpdxJson => ("application/json", "json", to_json(&spdx_json(sbom))),
        Kind::SpdxTagValue => ("text/plain", "spdx", spdx_tag_value(sbom).into_bytes()),
        Kind::SpdxXlsx => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "xlsx",
            spdx_xlsx(sbom)?,
        ),
    };
    Ok(Document {
        content_type,
        extension,
        bytes,
    })
}

fn to_json(v: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(v).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Component coordinates
// ---------------------------------------------------------------------------

/// The scheme, name and version of an Xray component id.
fn split(id: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = id.split_once("://")?;
    let (name, version) = rest.rsplit_once(':')?;
    (!scheme.is_empty() && !name.is_empty() && !version.is_empty())
        .then_some((scheme, name, version))
}

/// The name and version of a component (the whole id as the name when it
/// does not parse).
pub fn name_version(id: &str) -> (String, String) {
    split(id).map_or((id.to_string(), String::new()), |(_, n, v)| {
        (n.to_string(), v.to_string())
    })
}

/// Percent-encodes the characters a purl segment may not carry.
fn purl_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' | '~' => out.push(c),
            other => {
                let mut buf = [0u8; 4];
                for b in other.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

/// The package URL of an Xray component id
/// (`npm://@s/a:1` → `pkg:npm/%40s/a@1`, `gav://g:a:1` → `pkg:maven/g/a@1`).
pub fn purl(id: &str) -> Option<String> {
    let (scheme, name, version) = split(id)?;
    let ty = match scheme {
        "gav" => "maven",
        "go" => "golang",
        "gem" => "gem",
        "pypi" => "pypi",
        "npm" => "npm",
        "nuget" => "nuget",
        "deb" => "deb",
        "rpm" => "rpm",
        "docker" => "docker",
        "alpine" => "alpine",
        "cargo" => "cargo",
        "composer" => "composer",
        _ => "generic",
    };
    let (ns, n) = match (scheme, name.rsplit_once([':', '/'])) {
        ("gav", Some((g, a))) => (Some(g.replace(':', "/")), a),
        ("npm", Some((s, a))) if s.starts_with('@') => (Some(s.to_string()), a),
        ("go", Some((p, a))) => (Some(p.to_string()), a),
        // `alpine://<release>:<pkg>:<version>` → `pkg:alpine/alpine/<pkg>@<version>`.
        ("alpine", Some((_, p))) => (Some("alpine".to_string()), p),
        _ => (None, name),
    };
    let ns = ns.map(|ns| {
        ns.split('/')
            .map(purl_segment)
            .collect::<Vec<_>>()
            .join("/")
            + "/"
    });
    Some(format!(
        "pkg:{ty}/{}{}@{}",
        ns.unwrap_or_default(),
        purl_segment(n),
        purl_segment(version)
    ))
}

/// The bom-ref / SPDX id suffix of a component.
fn bom_ref(c: &Component) -> String {
    purl(&c.id).unwrap_or_else(|| c.id.clone())
}

/// A string reduced to the SPDX id character set.
fn spdx_id(s: &str) -> String {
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
    format!("SPDXRef-Package-{body}")
}

/// The licence expression of a component, `NOASSERTION` when none is known.
fn spdx_license(c: &Component) -> String {
    let known: Vec<&str> = c
        .licenses
        .iter()
        .map(String::as_str)
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("unknown"))
        .collect();
    if known.is_empty() {
        "NOASSERTION".into()
    } else if known.len() == 1 {
        known[0].to_string()
    } else {
        known.join(" AND ")
    }
}

fn timestamp(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The root followed by every other component, each once.
fn all(sbom: &Sbom) -> Vec<&Component> {
    let mut out = vec![&sbom.root];
    for c in &sbom.components {
        if !out.iter().any(|o| o.id == c.id) {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// CycloneDX
// ---------------------------------------------------------------------------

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

fn cdx_component(c: &Component) -> Value {
    let (name, version) = name_version(&c.id);
    let mut m = serde_json::Map::new();
    m.insert("bom-ref".into(), json!(bom_ref(c)));
    m.insert("type".into(), json!("library"));
    m.insert("name".into(), json!(name));
    m.insert("version".into(), json!(version));
    if let Some(p) = purl(&c.id) {
        m.insert("purl".into(), json!(p));
    }
    let lic: Vec<Value> = c
        .licenses
        .iter()
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("unknown"))
        .map(|l| json!({ "license": { "name": l } }))
        .collect();
    if !lic.is_empty() {
        m.insert("licenses".into(), Value::Array(lic));
    }
    Value::Object(m)
}

/// The CycloneDX 1.5 JSON document.
pub fn cyclonedx_json(sbom: &Sbom) -> Value {
    let components: Vec<Value> = all(sbom).into_iter().skip(1).map(cdx_component).collect();
    let refs: Vec<Value> = all(sbom)
        .into_iter()
        .skip(1)
        .map(|c| json!(bom_ref(c)))
        .collect();
    let vulns: Vec<Value> = sbom
        .vulnerabilities
        .iter()
        .map(|v| {
            let affected = Component {
                id: v.component.clone(),
                licenses: Vec::new(),
            };
            let mut d = json!({
                "bom-ref": format!("{}-{}", v.id, bom_ref(&affected)),
                "id": v.id,
                "ratings": [{ "severity": cdx_severity(&v.severity) }],
                "affects": [{ "ref": bom_ref(&affected) }],
            });
            if !v.fixed_versions.is_empty() {
                d["recommendation"] = json!(format!("Upgrade to {}", v.fixed_versions.join(", ")));
            }
            d
        })
        .collect();
    json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": format!("urn:uuid:{}", sbom.serial),
        "version": 1,
        "metadata": {
            "timestamp": timestamp(&sbom.created),
            "tools": [{ "vendor": "Arsenal", "name": TOOL }],
            "component": cdx_component(&sbom.root),
        },
        "components": components,
        "dependencies": [{ "ref": bom_ref(&sbom.root), "dependsOn": refs }],
        "vulnerabilities": vulns,
    })
}

/// Escapes text for XML content and attribute values.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn cdx_xml_component(c: &Component, out: &mut String) {
    let (name, version) = name_version(&c.id);
    out.push_str(&format!(
        "    <component type=\"library\" bom-ref=\"{}\">\n      <name>{}</name>\n      <version>{}</version>\n",
        xml_escape(&bom_ref(c)),
        xml_escape(&name),
        xml_escape(&version)
    ));
    let lic: Vec<&String> = c
        .licenses
        .iter()
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("unknown"))
        .collect();
    if !lic.is_empty() {
        out.push_str("      <licenses>\n");
        for l in lic {
            out.push_str(&format!(
                "        <license><name>{}</name></license>\n",
                xml_escape(l)
            ));
        }
        out.push_str("      </licenses>\n");
    }
    if let Some(p) = purl(&c.id) {
        out.push_str(&format!("      <purl>{}</purl>\n", xml_escape(&p)));
    }
    out.push_str("    </component>\n");
}

/// The CycloneDX 1.5 XML document.
pub fn cyclonedx_xml(sbom: &Sbom) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<bom xmlns=\"http://cyclonedx.org/schema/bom/1.5\" serialNumber=\"urn:uuid:{}\" version=\"1\">\n",
        sbom.serial
    ));
    out.push_str(&format!(
        "  <metadata>\n    <timestamp>{}</timestamp>\n    <tools><tool><vendor>Arsenal</vendor><name>{TOOL}</name></tool></tools>\n",
        timestamp(&sbom.created)
    ));
    let mut root = String::new();
    cdx_xml_component(&sbom.root, &mut root);
    out.push_str(&root);
    out.push_str("  </metadata>\n  <components>\n");
    for c in all(sbom).into_iter().skip(1) {
        cdx_xml_component(c, &mut out);
    }
    out.push_str("  </components>\n");
    if !sbom.vulnerabilities.is_empty() {
        out.push_str("  <vulnerabilities>\n");
        for v in &sbom.vulnerabilities {
            let r = bom_ref(&Component {
                id: v.component.clone(),
                licenses: Vec::new(),
            });
            out.push_str(&format!(
                "    <vulnerability>\n      <id>{}</id>\n      <ratings><rating><severity>{}</severity></rating></ratings>\n      <affects><target><ref>{}</ref></target></affects>\n    </vulnerability>\n",
                xml_escape(&v.id),
                cdx_severity(&v.severity),
                xml_escape(&r)
            ));
        }
        out.push_str("  </vulnerabilities>\n");
    }
    out.push_str("</bom>\n");
    out
}

// ---------------------------------------------------------------------------
// SPDX
// ---------------------------------------------------------------------------

fn namespace(sbom: &Sbom) -> String {
    format!(
        "https://github.com/IndentiaPlatform/arsenal/spdx/{}",
        sbom.serial
    )
}

/// The SPDX 2.3 JSON document.
pub fn spdx_json(sbom: &Sbom) -> Value {
    let comps = all(sbom);
    let packages: Vec<Value> = comps
        .iter()
        .map(|c| {
            let (name, version) = name_version(&c.id);
            let mut p = json!({
                "SPDXID": spdx_id(&bom_ref(c)),
                "name": name,
                "versionInfo": version,
                "downloadLocation": "NOASSERTION",
                "filesAnalyzed": false,
                "licenseConcluded": spdx_license(c),
                "licenseDeclared": spdx_license(c),
                "copyrightText": "NOASSERTION",
            });
            if let Some(purl) = purl(&c.id) {
                p["externalRefs"] = json!([{
                    "referenceCategory": "PACKAGE-MANAGER",
                    "referenceType": "purl",
                    "referenceLocator": purl,
                }]);
            }
            p
        })
        .collect();
    let root = spdx_id(&bom_ref(&sbom.root));
    let mut rels = vec![json!({
        "spdxElementId": "SPDXRef-DOCUMENT",
        "relationshipType": "DESCRIBES",
        "relatedSpdxElement": root,
    })];
    rels.extend(comps.iter().skip(1).map(|c| {
        json!({
            "spdxElementId": root,
            "relationshipType": "DEPENDS_ON",
            "relatedSpdxElement": spdx_id(&bom_ref(c)),
        })
    }));
    json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": sbom.root.id,
        "documentNamespace": namespace(sbom),
        "creationInfo": {
            "created": timestamp(&sbom.created),
            "creators": [format!("Tool: {TOOL}")],
        },
        "documentDescribes": [root],
        "packages": packages,
        "relationships": rels,
    })
}

/// The SPDX 2.3 tag-value document.
pub fn spdx_tag_value(sbom: &Sbom) -> String {
    let comps = all(sbom);
    let root = spdx_id(&bom_ref(&sbom.root));
    let mut out = format!(
        "SPDXVersion: SPDX-2.3\nDataLicense: CC0-1.0\nSPDXID: SPDXRef-DOCUMENT\nDocumentName: {}\nDocumentNamespace: {}\nCreator: Tool: {TOOL}\nCreated: {}\n",
        sbom.root.id,
        namespace(sbom),
        timestamp(&sbom.created)
    );
    for c in &comps {
        let (name, version) = name_version(&c.id);
        out.push_str(&format!(
            "\nPackageName: {name}\nSPDXID: {}\nPackageVersion: {version}\nPackageDownloadLocation: NOASSERTION\nFilesAnalyzed: false\nPackageLicenseConcluded: {lic}\nPackageLicenseDeclared: {lic}\nPackageCopyrightText: NOASSERTION\n",
            spdx_id(&bom_ref(c)),
            lic = spdx_license(c)
        ));
        if let Some(p) = purl(&c.id) {
            out.push_str(&format!("ExternalRef: PACKAGE-MANAGER purl {p}\n"));
        }
    }
    out.push_str(&format!(
        "\nRelationship: SPDXRef-DOCUMENT DESCRIBES {root}\n"
    ));
    for c in comps.iter().skip(1) {
        out.push_str(&format!(
            "Relationship: {root} DEPENDS_ON {}\n",
            spdx_id(&bom_ref(c))
        ));
    }
    out
}

/// The rows of the SPDX workbook: a header, then one row per package.
pub fn spdx_rows(sbom: &Sbom) -> Vec<Vec<String>> {
    let mut rows = vec![vec![
        "SPDX ID".to_string(),
        "Package Name".into(),
        "Version".into(),
        "License Concluded".into(),
        "Package URL".into(),
    ]];
    for c in all(sbom) {
        let (name, version) = name_version(&c.id);
        rows.push(vec![
            spdx_id(&bom_ref(c)),
            name,
            version,
            spdx_license(c),
            purl(&c.id).unwrap_or_default(),
        ]);
    }
    rows
}

/// The column letters of index `i` (0 → `A`, 26 → `AA`).
fn column(mut i: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (i % 26) as u8);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// A single-sheet XLSX of the SPDX packages, cells as inline strings.
pub fn spdx_xlsx(sbom: &Sbom) -> std::io::Result<Vec<u8>> {
    let mut sheet = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
    );
    for (r, row) in spdx_rows(sbom).iter().enumerate() {
        sheet.push_str(&format!("<row r=\"{}\">", r + 1));
        for (c, cell) in row.iter().enumerate() {
            sheet.push_str(&format!(
                "<c r=\"{}{}\" t=\"inlineStr\"><is><t>{}</t></is></c>",
                column(c),
                r + 1,
                xml_escape(cell)
            ));
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");

    let parts: [(&str, String); 5] = [
        (
            "[Content_Types].xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>".into(),
        ),
        (
            "_rels/.rels",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>".into(),
        ),
        (
            "xl/workbook.xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"Packages\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>".into(),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>".into(),
        ),
        ("xl/worksheets/sheet1.xml", sheet),
    ];
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, body) in parts {
        zip.start_file(name, options)
            .map_err(std::io::Error::other)?;
        zip.write_all(body.as_bytes())?;
    }
    Ok(zip.finish().map_err(std::io::Error::other)?.into_inner())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
