use std::io::Read;

use chrono::TimeZone;

use super::*;

fn sample() -> Sbom {
    Sbom {
        serial: Uuid::nil(),
        created: Utc.with_ymd_and_hms(2026, 12, 15, 10, 0, 0).unwrap(),
        root: Component {
            id: "npm://app:1.0.0".into(),
            licenses: vec![],
        },
        components: vec![
            Component {
                id: "npm://lodash:4.17.15".into(),
                licenses: vec!["MIT".into()],
            },
            Component {
                id: "npm://@scope/x:2.0.0".into(),
                licenses: vec!["Unknown".into()],
            },
            Component {
                id: "npm://app:1.0.0".into(),
                licenses: vec![],
            },
        ],
        vulnerabilities: vec![Vulnerability {
            id: "CVE-2020-8203".into(),
            component: "npm://lodash:4.17.15".into(),
            severity: "High".into(),
            fixed_versions: vec!["4.17.19".into()],
        }],
    }
}

#[test]
fn checks_run_in_the_observed_order() {
    use errors::*;
    assert_eq!(select(None, Some("json")), Err(NO_FORMAT));
    assert_eq!(select(Some(""), None), Err(NO_FORMAT));
    assert_eq!(select(Some("foo"), Some("json")), Err(BAD_FORMAT));
    assert_eq!(select(Some("foo"), Some("bogus")), Err(BAD_FORMAT));
    assert_eq!(select(Some("foo"), None), Err(BAD_FORMAT));
    assert_eq!(select(Some("cdx"), None), Err(NO_OUTPUT));
    assert_eq!(select(Some("cdx"), Some("a.json")), Err(BAD_CDX));
    assert_eq!(select(Some("cdx"), Some("xlsx")), Err(BAD_CDX));
    assert_eq!(select(Some("spdx"), Some("xml")), Err(BAD_SPDX));
    assert_eq!(select(Some("cdx"), Some("json")), Ok(Kind::CdxJson));
    assert_eq!(select(Some("cdx"), Some("xml")), Ok(Kind::CdxXml));
    assert_eq!(select(Some("spdx"), Some("json")), Ok(Kind::SpdxJson));
    assert_eq!(select(Some("spdx"), Some("xlsx")), Ok(Kind::SpdxXlsx));
    assert_eq!(
        select(Some("spdx"), Some("tagvalue")),
        Ok(Kind::SpdxTagValue)
    );
}

#[test]
fn purls_follow_the_package_type() {
    assert_eq!(
        purl("npm://lodash:4.17.15").unwrap(),
        "pkg:npm/lodash@4.17.15"
    );
    assert_eq!(purl("npm://@s/a:1").unwrap(), "pkg:npm/%40s/a@1");
    assert_eq!(
        purl("gav://org.apache:commons-lang3:3.1").unwrap(),
        "pkg:maven/org.apache/commons-lang3@3.1"
    );
    assert_eq!(
        purl("pypi://requests:2.0").unwrap(),
        "pkg:pypi/requests@2.0"
    );
    assert_eq!(
        purl("go://github.com/a/b:v1.0.0").unwrap(),
        "pkg:golang/github.com/a/b@v1.0.0"
    );
    assert_eq!(purl("weird://x:1").unwrap(), "pkg:generic/x@1");
    assert!(purl("nope").is_none());
    assert_eq!(name_version("nope"), ("nope".into(), String::new()));
}

#[test]
fn cyclonedx_json_lists_deps_and_vulnerabilities_once() {
    let d = cyclonedx_json(&sample());
    assert_eq!(d["bomFormat"], "CycloneDX");
    assert_eq!(d["specVersion"], "1.5");
    assert_eq!(d["metadata"]["component"]["name"], "app");
    assert_eq!(d["metadata"]["timestamp"], "2026-12-15T10:00:00Z");
    let comps = d["components"].as_array().unwrap();
    assert_eq!(comps.len(), 2, "root is not repeated");
    assert_eq!(comps[0]["purl"], "pkg:npm/lodash@4.17.15");
    assert_eq!(comps[0]["licenses"][0]["license"]["name"], "MIT");
    assert!(comps[1].get("licenses").is_none(), "Unknown is dropped");
    assert_eq!(
        d["dependencies"][0]["dependsOn"].as_array().unwrap().len(),
        2
    );
    let v = &d["vulnerabilities"][0];
    assert_eq!(v["id"], "CVE-2020-8203");
    assert_eq!(v["ratings"][0]["severity"], "high");
    assert_eq!(v["affects"][0]["ref"], "pkg:npm/lodash@4.17.15");
    assert_eq!(v["recommendation"], "Upgrade to 4.17.19");
}

#[test]
fn cyclonedx_xml_is_escaped_and_complete() {
    let mut s = sample();
    s.components[0].licenses = vec!["A&B".into()];
    let x = cyclonedx_xml(&s);
    assert!(x.starts_with("<?xml"));
    assert!(x.contains("serialNumber=\"urn:uuid:00000000-0000-0000-0000-000000000000\""));
    assert!(x.contains("<name>A&amp;B</name>"));
    assert!(x.contains("<purl>pkg:npm/%40scope/x@2.0.0</purl>"));
    assert!(x.contains("<id>CVE-2020-8203</id>"));
    assert!(x.trim_end().ends_with("</bom>"));
    assert_eq!(xml_escape("<'\">"), "&lt;&apos;&quot;&gt;");
}

#[test]
fn spdx_json_describes_the_root() {
    let d = spdx_json(&sample());
    assert_eq!(d["spdxVersion"], "SPDX-2.3");
    let pk = d["packages"].as_array().unwrap();
    assert_eq!(pk.len(), 3);
    assert_eq!(pk[0]["licenseConcluded"], "NOASSERTION");
    assert_eq!(pk[1]["licenseConcluded"], "MIT");
    assert_eq!(
        pk[1]["externalRefs"][0]["referenceLocator"],
        "pkg:npm/lodash@4.17.15"
    );
    let rel = d["relationships"].as_array().unwrap();
    assert_eq!(rel[0]["relationshipType"], "DESCRIBES");
    assert_eq!(rel.len(), 3);
    assert!(pk[2]["SPDXID"]
        .as_str()
        .unwrap()
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'));
}

#[test]
fn spdx_tag_value_has_one_block_per_package() {
    let t = spdx_tag_value(&sample());
    assert!(t.starts_with("SPDXVersion: SPDX-2.3\n"));
    assert_eq!(t.matches("PackageName: ").count(), 3);
    assert_eq!(t.matches("DEPENDS_ON").count(), 2);
    assert!(t.contains("ExternalRef: PACKAGE-MANAGER purl pkg:npm/lodash@4.17.15"));
    let mut two = sample();
    two.components[0].licenses = vec!["MIT".into(), "ISC".into()];
    assert!(spdx_tag_value(&two).contains("PackageLicenseConcluded: MIT AND ISC"));
}

#[test]
fn xlsx_is_a_zip_with_the_sheet() {
    let bytes = spdx_xlsx(&sample()).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut sheet = String::new();
    z.by_name("xl/worksheets/sheet1.xml")
        .unwrap()
        .read_to_string(&mut sheet)
        .unwrap();
    assert!(sheet.contains("<c r=\"B2\" t=\"inlineStr\"><is><t>app</t></is></c>"));
    assert!(z.by_name("[Content_Types].xml").is_ok());
    assert_eq!(column(0), "A");
    assert_eq!(column(25), "Z");
    assert_eq!(column(26), "AA");
    assert_eq!(spdx_rows(&sample()).len(), 4);
}

#[test]
fn write_picks_the_content_type() {
    let s = sample();
    let j = write(Kind::CdxJson, &s).unwrap();
    assert_eq!(j.content_type, "application/json");
    let v: Value = serde_json::from_slice(&j.bytes).unwrap();
    assert_eq!(v["bomFormat"], "CycloneDX");
    assert_eq!(write(Kind::CdxXml, &s).unwrap().extension, "xml");
    assert_eq!(write(Kind::SpdxJson, &s).unwrap().extension, "json");
    assert_eq!(
        write(Kind::SpdxTagValue, &s).unwrap().content_type,
        "text/plain"
    );
    assert_eq!(write(Kind::SpdxXlsx, &s).unwrap().extension, "xlsx");
}
