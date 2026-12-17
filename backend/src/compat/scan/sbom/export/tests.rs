use super::*;
use chrono::TimeZone;
use std::io::Read;

fn body(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn base() -> Value {
    json!({"package_type":"npm","component_name":"lodash:4.17.15","path":"r/lodash/-/lodash-4.17.15.tgz"})
}

fn with(extra: Value) -> Map<String, Value> {
    let mut m = body(base());
    m.extend(body(extra));
    m
}

fn comp(id: &str, licenses: &[&str], root: bool) -> ComponentView {
    ComponentView {
        component_id: id.into(),
        short_id: id.split("://").nth(1).unwrap_or(id).into(),
        pkg_type: "npm".into(),
        licenses: licenses.iter().map(|s| s.to_string()).collect(),
        is_root: root,
        path: None,
    }
}

fn issue(id: &str, cve: &str, comps: &[&str]) -> IssueView {
    IssueView {
        issue_id: id.into(),
        issue_key: cve.into(),
        aliases: vec![cve.into()],
        provider: "OSV".into(),
        issue_type: "security".into(),
        severity: "High".into(),
        summary: "Prototype pollution".into(),
        description: "desc".into(),
        cvss_v2_vector: Some("AV:N/AC:M/Au:N/C:N/I:P/A:P".into()),
        cvss_v2_score: Some(5.8),
        cvss_v3_vector: Some("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H".into()),
        cvss_v3_score: Some(7.4),
        cvss_v4_vector: None,
        cwe: vec!["CWE-1321".into()],
        published: Some(Utc.with_ymd_and_hms(2020, 7, 15, 0, 0, 0).unwrap()),
        created_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
        components: comps.iter().map(|s| s.to_string()).collect(),
        fixed_versions: vec!["4.17.19".into()],
    }
}

fn input() -> Input {
    Input {
        serial: Uuid::nil(),
        created: Utc.with_ymd_and_hms(2026, 12, 16, 0, 0, 0).unwrap(),
        package_type: "npm".into(),
        component_name: "lodash:4.17.15".into(),
        path: "r/lodash/-/lodash-4.17.15.tgz".into(),
        sha256: "ab".repeat(32),
        components: vec![comp("npm://lodash:4.17.15", &["MIT", "CC0-1.0"], true)],
        issues: vec![
            issue("XRAY-1", "CVE-2020-8203", &["npm://lodash:4.17.15"]),
            issue("XRAY-2", "CVE-2021-23337", &["npm://lodash:4.17.15"]),
        ],
    }
}

#[test]
fn required_keys_come_first() {
    assert_eq!(parse(&body(json!({})), false), Err(errors::MISSING));
    let mut m = with(json!({"license":true,"output_format":"json"}));
    m.remove("component_name");
    assert_eq!(parse(&m, false), Err(errors::MISSING));
    let mut m = with(json!({"license":true,"output_format":"json"}));
    m.remove("path");
    m.insert("sha".into(), json!("ab"));
    assert_eq!(parse(&m, false), Err(errors::MISSING));
}

#[test]
fn the_v1_path_selects_nothing() {
    let m = with(json!({"vulnerabilities":true,"output_format":"json"}));
    assert_eq!(parse(&m, true), Err(errors::NONE_SELECTED));
    assert_eq!(parse(&body(base()), false), Err(errors::NONE_SELECTED));
}

#[test]
fn formats_are_checked() {
    assert_eq!(
        parse(&with(json!({"cyclonedx":true})), false),
        Err(errors::MISSING)
    );
    assert_eq!(
        parse(
            &with(json!({"cyclonedx":true,"cyclonedx_format":"xlsx"})),
            false
        ),
        Err(errors::NOT_SUPPORTED)
    );
    for f in ["tag-value", "tagvalue"] {
        assert_eq!(
            parse(&with(json!({"spdx":true,"spdx_format":f})), false),
            Err(errors::NOT_SUPPORTED)
        );
    }
    assert_eq!(
        parse(&with(json!({"license":true,"output_format":"xml"})), false),
        Err(errors::NOT_SUPPORTED)
    );
    let r = parse(
        &with(json!({"spdx":true,"spdx_format":"xlsx","spdx_version":"3.0","vex":true})),
        false,
    )
    .unwrap();
    assert_eq!(r.select.spdx, Some((true, true)));
    assert!(r.select.vex);
}

#[test]
fn entry_prefix_names_the_type_and_sha_suffix() {
    assert_eq!(
        prefix("npm", &"0123456789abcdef".repeat(4)),
        "Npm_456789abcdef"
    );
    assert_eq!(prefix("GENERIC", "ab"), "Generic_ab");
    assert_eq!(prefix("", ""), "Generic_0");
}

#[test]
fn cyclonedx_json_is_17_with_the_package_and_no_dependencies() {
    let d = cyclonedx_json(&input(), false);
    assert_eq!(d["specVersion"], "1.7");
    assert_eq!(d["version"], 1);
    assert!(d["serialNumber"].as_str().unwrap().starts_with("urn:uuid:"));
    assert_eq!(d["metadata"]["component"]["name"], "lodash");
    assert_eq!(d["components"][0]["purl"], "pkg:npm/lodash@4.17.15");
    assert_eq!(d["components"][0]["hashes"][0]["alg"], "SHA-256");
    assert!(d.get("dependencies").is_none());
    assert!(d.get("vulnerabilities").is_none());
}

#[test]
fn vex_lists_each_cve_once_with_ratings_and_analysis() {
    let mut i = input();
    i.issues
        .push(issue("XRAY-3", "CVE-2020-8203", &["npm://lodash:4.17.15"]));
    let v = cdx_vulnerabilities(&i);
    let ids: Vec<&str> = v.iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["CVE-2020-8203", "CVE-2021-23337"]);
    assert_eq!(v[0]["ratings"][0]["severity"], "high");
    assert_eq!(v[0]["analysis"]["state"], "in_triage");
    assert_eq!(v[0]["affects"][0]["ref"], "pkg:npm/lodash@4.17.15");
    assert_eq!(v[0]["cwes"][0], 1321);
}

#[test]
fn cyclonedx_xml_has_the_17_namespace_and_metadata() {
    let x = cyclonedx_xml(&input(), true);
    assert!(
        x.contains("<bom xmlns=\"http://cyclonedx.org/schema/bom/1.7\" serialNumber=\"urn:uuid:")
    );
    assert!(x.contains("version=\"1\""));
    for t in [
        "<timestamp>",
        "<lifecycles>",
        "<tools>",
        "<purl>pkg:npm/lodash@4.17.15</purl>",
    ] {
        assert!(x.contains(t), "{t}");
    }
    assert!(x.contains("<id>CVE-2020-8203</id>"));
}

#[test]
fn spdx2_names_the_package() {
    let d = spdx2_json(&input());
    assert_eq!(d["spdxVersion"], "SPDX-2.3");
    assert_eq!(d["packages"][0]["name"], "lodash");
    assert_eq!(d["packages"][0]["versionInfo"], "4.17.15");
}

#[test]
fn spdx3_vex_links_package_vulnerabilities_and_assessments() {
    let d = spdx3_json(&input(), true);
    assert_eq!(d["@context"], SPDX3_CONTEXT);
    let g = d["@graph"].as_array().unwrap();
    let of = |t: &str| g.iter().filter(|e| e["type"] == t).collect::<Vec<_>>();
    let pkgs = of("software_Package");
    assert_eq!(pkgs.len(), 2);
    let p = pkgs
        .iter()
        .find(|p| p["software_packageVersion"] == "4.17.15")
        .unwrap()["spdxId"]
        .as_str()
        .unwrap();
    let fixed = &pkgs
        .iter()
        .find(|p| p["software_packageVersion"] == "4.17.19")
        .unwrap()["spdxId"];
    let deployed = of("software_Sbom")[0]["element"].as_array().unwrap();
    assert!(deployed.contains(&json!(p)) && !deployed.contains(fixed));
    let fixes = of("security_VexFixedVulnAssessmentRelationship");
    assert_eq!(fixes.len(), 2);
    for fix in fixes {
        assert_eq!(fix["relationshipType"], "fixedIn");
        assert_eq!(fix["to"], json!([fixed]));
        assert_eq!(fix["security_assessedElement"], *fixed);
        assert!(fix["security_vexVersion"].is_string());
    }
    let vulns = of("security_Vulnerability");
    assert_eq!(vulns.len(), 2);
    assert_eq!(vulns[0]["name"], "XRAY-1");
    let assoc: Vec<_> = g
        .iter()
        .filter(|e| e["relationshipType"] == "hasAssociatedVulnerability")
        .collect();
    assert_eq!(assoc.len(), 2);
    assert!(assoc.iter().all(|r| r["from"] == p));
    let v3 = of("security_CvssV3VulnAssessmentRelationship");
    assert_eq!(v3.len(), 2);
    assert_eq!(v3[0]["security_severity"], "high");
    assert_eq!(v3[0]["security_assessedElement"], p);
    assert_eq!(v3[0]["to"], json!([p]));
    assert_eq!(v3[0]["security_score"], 7.4);
    let v2 = of("security_CvssV2VulnAssessmentRelationship");
    assert!(v2.iter().all(|e| e.get("security_severity").is_none()));
    // without vex: no vulnerabilities
    let d = spdx3_json(&input(), false);
    assert!(!d["@graph"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["type"] == "security_Vulnerability"));
}

#[test]
fn model_components_are_machine_learning_models() {
    let sha = "cd".repeat(32);
    for id in [
        format!("pickle://model.pkl:{sha}"),
        format!("pickle:model.pkl:{sha}"),
    ] {
        assert_eq!(
            component_purl(&id).unwrap(),
            format!("pkg:model/pickle/model.pkl@{sha}")
        );
    }
    let mut i = input();
    i.package_type = "generic".into();
    i.components = vec![comp(&format!("pickle://model.pkl:{sha}"), &[], true)];
    i.issues.clear();
    let d = cyclonedx_json(&i, false);
    assert_eq!(d["metadata"]["component"]["type"], "machine-learning-model");
    assert_eq!(d["components"][0]["hashes"][0]["content"], sha);
    assert_eq!(
        d["components"][0]["licenses"][0]["license"]["name"],
        "no-license"
    );
    let s = spdx3_json(&i, false);
    assert!(s["@graph"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["software_packageUrl"] == format!("pkg:model/pickle/model.pkl@{sha}")));
}

#[test]
fn tabular_rows() {
    let rows = security_rows(&input());
    assert_eq!(rows.len(), 2);
    for k in [
        "id",
        "summary",
        "severity",
        "issue_type",
        "component",
        "component_versions",
    ] {
        assert!(rows[0].get(k).is_some(), "{k}");
    }
    assert_eq!(rows[0]["cves"][0]["cve"], "CVE-2020-8203");
    let mut i = input();
    i.components.push(comp("npm://x:1", &[], false));
    assert_eq!(license_rows(&i, false).len(), 3);
    assert_eq!(license_rows(&i, true).len(), 2);
    let pdf = table("t", &rows, Table::Pdf);
    assert!(pdf.starts_with(b"%PDF-"));
    let j: Value = serde_json::from_slice(&table("t", &rows, Table::Json)).unwrap();
    assert_eq!(j["total_count"], 2);
}

fn names(req: Value, extra: &Extra) -> Vec<String> {
    let r = parse(&with(req), false).unwrap();
    entries(&r, &input(), extra)
        .unwrap()
        .into_iter()
        .map(|(n, _)| n)
        .collect()
}

#[test]
fn only_the_selected_documents_are_zipped() {
    let p = prefix("npm", &"ab".repeat(32));
    let e = Extra::default();
    assert_eq!(
        names(json!({"license":true,"output_format":"json"}), &e),
        [format!("{p}_License_Export.json")]
    );
    assert_eq!(
        names(
            json!({"vulnerabilities":true,"license":true,"output_format":"csv"}),
            &e
        ),
        [
            format!("{p}_Security_Export.csv"),
            format!("{p}_License_Export.csv"),
            format!("{p}_Scan_Status.csv")
        ]
    );
    assert_eq!(
        names(json!({"cyclonedx":true,"cyclonedx_format":"xml"}), &e),
        [format!("{p}_SBOM_Export_CycloneDX.xml")]
    );
    assert_eq!(
        names(
            json!({"spdx":true,"spdx_format":"json","spdx_version":"3.0"}),
            &e
        ),
        [format!("{p}_SBOM_Export_SPDX3.json")]
    );
    assert_eq!(
        names(json!({"spdx":true,"spdx_format":"xlsx"}), &e),
        [format!("{p}_SBOM_Export_SPDX.xlsx")]
    );
}

#[test]
fn ignored_violations_need_the_flag() {
    let e = Extra {
        violations: vec![json!({"status":"active"}), json!({"status":"ignored"})],
        operational_risk: vec![],
    };
    let count = |flag: bool| {
        let r = parse(
            &with(
                json!({"violations":true,"output_format":"json","include_ignored_violations":flag}),
            ),
            false,
        )
        .unwrap();
        let (_, b) = entries(&r, &input(), &e).unwrap().remove(0);
        serde_json::from_slice::<Value>(&b).unwrap()["total_count"].clone()
    };
    assert_eq!(count(false), 1);
    assert_eq!(count(true), 2);
}

#[test]
fn the_zip_holds_the_entries() {
    let z = zip(&[("a.json".into(), b"{}".to_vec())]).unwrap();
    let mut ar = zip::ZipArchive::new(std::io::Cursor::new(z)).unwrap();
    let mut s = String::new();
    ar.by_name("a.json")
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    assert_eq!(s, "{}");
}

#[test]
fn an_archive_depends_on_the_packages_inside_it() {
    let sha = "cd".repeat(32);
    let mut inp = input();
    inp.package_type = "generic".into();
    inp.component_name = "bundle.zip".into();
    inp.sha256 = sha.clone();
    let mut lodash = comp("npm://lodash:4.17.15", &["MIT"], false);
    lodash.path = Some("lodash-4.17.15.tgz".into());
    inp.components = vec![
        comp(&format!("generic://sha256:{sha}/bundle.zip"), &[], true),
        lodash,
    ];
    let d = cyclonedx_json(&inp, false);
    let root = format!("pkg:generic/bundle.zip?checksum=sha256:{sha}");
    assert_eq!(d["metadata"]["component"]["bom-ref"], json!(root));
    assert_eq!(d["metadata"]["component"]["name"], "bundle.zip");
    assert_eq!(
        d["dependencies"],
        json!([{ "ref": root, "dependsOn": ["pkg:npm/lodash@4.17.15"] }])
    );
    assert_eq!(
        generic_parts("generic://sha256:ab/x.tar.xz"),
        Some(("x.tar.xz", "ab"))
    );
    assert_eq!(generic_parts("npm://a:1"), None);
}

#[test]
fn no_fixed_claim_for_a_range_an_older_version_or_ambiguous_evidence() {
    let mut i = input();
    i.issues[0].fixed_versions = vec!["[4.17.15]".into(), "4.17.14".into(), ">=4.18".into()];
    i.issues[0]
        .fixed_versions
        .extend(crate::compat::scan::findings::fixed_versions(Some(
            ">4.17.19, <5.0.0",
        )));
    i.issues[1].components.push("npm://other:1.0.0".into());
    let doc = spdx3_json(&i, true);
    assert!(!doc["@graph"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["relationshipType"] == "fixedIn"));
}
