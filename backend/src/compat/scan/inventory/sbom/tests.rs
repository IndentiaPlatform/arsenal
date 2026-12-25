use super::*;

const CDX: &str = r#"{"bomFormat":"CycloneDX","specVersion":"1.7","version":1,
  "metadata":{"component":{"bom-ref":"app","type":"application","name":"epapp","version":"1.0"}},
  "components":[{"bom-ref":"m","name":"minimist","version":"1.2.0","purl":"pkg:npm/minimist@1.2.0"},
                {"bom-ref":"l","name":"lodash","version":"4.17.15","purl":"pkg:npm/lodash@4.17.15"}],
  "dependencies":[{"ref":"app","dependsOn":["m"]},{"ref":"m","dependsOn":["l"]}]}"#;

fn paths(n: &[Nested]) -> Vec<&str> {
    n.iter().map(|n| n.path.as_str()).collect()
}

#[test]
fn file_names_decide() {
    assert_eq!(kind_of("a/B.CDX.JSON"), Some(Kind::CycloneDxJson));
    assert_eq!(kind_of("x.cdx.xml"), Some(Kind::CycloneDxXml));
    assert_eq!(kind_of("x.spdx.json"), Some(Kind::SpdxJson));
    assert_eq!(kind_of("sbom-wrong-ext.json"), None);
    assert!(misnamed("generic", "s/sbom-wrong-ext.json"));
    assert!(misnamed("generic", "s/a.XML"));
    assert!(!misnamed("generic", "s/a.cdx.json"));
    assert!(!misnamed("generic", "s/hello.txt"));
    assert!(!misnamed("npm", "s/package.json"));
}

#[test]
fn cyclonedx_components_keep_their_chain() {
    let n = inventory("", "v1.7.cdx.json", CDX.as_bytes());
    assert_eq!(
        paths(&n),
        [
            "/epapp:1.0/npm:/minimist:1.2.0/minimist:1.2.0",
            "/epapp:1.0/npm:/minimist:1.2.0/lodash:4.17.15/lodash:4.17.15",
        ]
    );
    assert_eq!(n[1].id.scheme, "npm://lodash:4.17.15");
    assert_eq!(
        (n[1].name.as_str(), n[1].version.as_str()),
        ("lodash", "4.17.15")
    );
    assert_eq!(n[1].pkg_type, "npm");
    // The tree comes back from the paths.
    assert_eq!(parent_path(&n[0].path, "minimist:1.2.0"), None);
    assert_eq!(
        chain_key(&n[0].path, "minimist:1.2.0"),
        Some("/epapp:1.0/npm:/minimist:1.2.0")
    );
    assert_eq!(
        parent_path(&n[1].path, "lodash:4.17.15"),
        Some("/epapp:1.0/npm:/minimist:1.2.0")
    );
    // Inside an archive the entry path leads.
    let z = inventory("v.cdx.json/", "v.cdx.json", CDX.as_bytes());
    assert_eq!(
        z[0].path,
        "v.cdx.json//epapp:1.0/npm:/minimist:1.2.0/minimist:1.2.0"
    );
    assert_eq!(chain_key("lib/a.tgz", "a:1"), None);
}

#[test]
fn xml_root_is_named_without_purl() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<bom xmlns="http://cyclonedx.org/schema/bom/1.5" version="1"><metadata><component type="application"><name>epxml</name><version>1.0</version></component></metadata><components><component type="library"><name>lodash</name><version>4.17.15</version><purl>pkg:npm/lodash@4.17.15</purl></component></components></bom>"#;
    let n = inventory("", "epx.cdx.xml", xml.as_bytes());
    assert_eq!(paths(&n), ["/epxml:1.0/npm:/lodash:4.17.15/lodash:4.17.15"]);
}

#[test]
fn spdx_depends_on_builds_the_tree() {
    let doc = r#"{"spdxVersion":"SPDX-2.3","SPDXID":"SPDXRef-DOCUMENT","name":"epspdx",
      "packages":[{"SPDXID":"SPDXRef-app","name":"epspdx","versionInfo":"1.0"},
        {"SPDXID":"SPDXRef-m","name":"minimist","versionInfo":"1.2.0","externalRefs":[{"referenceCategory":"PACKAGE-MANAGER","referenceType":"purl","referenceLocator":"pkg:npm/minimist@1.2.0"}]},
        {"SPDXID":"SPDXRef-l","name":"lodash","versionInfo":"4.17.15","externalRefs":[{"referenceType":"purl","referenceLocator":"pkg:npm/lodash@4.17.15"}]},
        {"SPDXID":"SPDXRef-g","name":"g","externalRefs":[{"referenceType":"purl","referenceLocator":"pkg:maven/org.g/a@2"}]}],
      "relationships":[{"spdxElementId":"SPDXRef-DOCUMENT","relationshipType":"DESCRIBES","relatedSpdxElement":"SPDXRef-app"},
        {"spdxElementId":"SPDXRef-app","relationshipType":"DEPENDS_ON","relatedSpdxElement":"SPDXRef-m"},
        {"spdxElementId":"SPDXRef-l","relationshipType":"DEPENDENCY_OF","relatedSpdxElement":"SPDXRef-m"}]}"#;
    let n = inventory("", "x.spdx.json", doc.as_bytes());
    assert_eq!(
        paths(&n),
        [
            "/epspdx:1.0/npm:/minimist:1.2.0/minimist:1.2.0",
            "/epspdx:1.0/npm:/minimist:1.2.0/lodash:4.17.15/lodash:4.17.15",
            "/epspdx:1.0/gav:/org.g:a:2/org.g:a:2",
        ]
    );
    assert_eq!(n[2].pkg_type, "maven");
    assert_eq!(n[2].name, "org.g:a");
    assert!(inventory("", "x.spdx.json", CDX.as_bytes()).is_empty());
}

#[test]
fn unknown_purl_types_and_bad_documents_give_nothing() {
    let odd = r#"{"bomFormat":"CycloneDX","specVersion":"1.5","version":1,"components":[{"type":"library","name":"zz","version":"1","purl":"pkg:epunknown/zz@1"}]}"#;
    assert!(inventory("", "odd.cdx.json", odd.as_bytes()).is_empty());
    assert!(inventory("", "a.cdx.json", b"not json").is_empty());
    assert!(inventory("", "a.json", CDX.as_bytes()).is_empty());
}
