use std::collections::HashMap;

use super::*;

fn lodash() -> ComponentId {
    component_id("npm", None, "lodash", "4.17.15")
}

#[test]
fn component_ids_have_three_forms() {
    assert_eq!(
        lodash(),
        ComponentId {
            scheme: "npm://lodash:4.17.15".into(),
            short: "lodash:4.17.15".into(),
            purl: "pkg:npm/lodash@4.17.15".into(),
        }
    );
    let gav = component_id(
        "maven",
        Some("commons-collections"),
        "commons-collections",
        "3.2.1",
    );
    assert_eq!(
        gav.scheme,
        "gav://commons-collections:commons-collections:3.2.1"
    );
    assert_eq!(
        gav.purl,
        "pkg:maven/commons-collections/commons-collections@3.2.1"
    );
    let scoped = component_id("npm", Some("@types"), "node", "1.0.0");
    assert_eq!(scoped.scheme, "npm://@types/node:1.0.0");
    assert_eq!(scoped.purl, "pkg:npm/%40types/node@1.0.0");
    let py = component_id("pypi", None, "Zope.Interface", "5.0");
    assert_eq!(py.scheme, "pypi://zope-interface:5.0");
    assert_eq!(
        component_id("rubygems", None, "rack", "2.0").scheme,
        "gem://rack:2.0"
    );
    assert_eq!(
        component_id("mystery", None, "x", "1").scheme,
        "generic://x:1"
    );
}

#[test]
fn purls_map_back_to_component_ids() {
    assert_eq!(
        component_from_purl("pkg:npm/lodash@4.17.15"),
        Some(lodash())
    );
    assert_eq!(
        component_from_purl("pkg:npm/%40types/node@1.0.0")
            .unwrap()
            .scheme,
        "npm://@types/node:1.0.0"
    );
    assert_eq!(
        component_from_purl("pkg:maven/org.a/b@1.0?type=jar")
            .unwrap()
            .scheme,
        "gav://org.a:b:1.0"
    );
    assert_eq!(
        component_from_purl("pkg:golang/github.com/x/y@v1.2.0")
            .unwrap()
            .scheme,
        "go://github.com/x/y:v1.2.0"
    );
    assert_eq!(
        component_from_purl("pkg:deb/debian/openssl@3.0.1")
            .unwrap()
            .scheme,
        "deb://openssl:3.0.1"
    );
    assert_eq!(component_from_purl("pkg:npm/lodash"), None);
    assert_eq!(component_from_purl("npm/lodash@1"), None);
    assert_eq!(decode("a%2Fb%zz%4"), "a/b%zz%4");
}

#[test]
fn root_components_follow_the_metadata() {
    let md = json!({"groupId":"commons-collections","artifactId":"commons-collections","version":"3.2.1"});
    assert_eq!(
        root_component("maven", "x", None, "aa", "c/c/3.2.1/c.jar", &md).scheme,
        "gav://commons-collections:commons-collections:3.2.1"
    );
    assert_eq!(
        root_component(
            "npm",
            "lodash",
            Some("4.17.15"),
            "aa",
            "lodash/-/lodash-4.17.15.tgz",
            &Value::Null
        ),
        lodash()
    );
    let scoped = json!({"name":"@acme/util","version":"2.0.0"});
    assert_eq!(
        root_component("npm", "util", None, "aa", "p", &scoped).scheme,
        "npm://@acme/util:2.0.0"
    );
    let py = json!({"pkg_info":{"name":"urllib3","version":"1.24.1"}});
    assert_eq!(
        root_component(
            "pypi",
            "urllib3-1.24.1-py2.py3-none-any.whl",
            None,
            "aa",
            "p",
            &py
        )
        .scheme,
        "pypi://urllib3:1.24.1"
    );
    assert_eq!(
        root_component(
            "generic",
            "a.zip",
            Some("1"),
            "abc",
            "d/a.zip",
            &Value::Null
        )
        .scheme,
        "generic://sha256:abc/a.zip"
    );
    // No version anywhere: the file itself.
    assert_eq!(
        root_component("npm", "x", None, "abc", "d/x.tgz", &Value::Null).scheme,
        "generic://sha256:abc/x.tgz"
    );
    assert_eq!(
        name_version(&lodash()),
        Some(("lodash".into(), "4.17.15".into()))
    );
}

#[test]
fn severities_and_keys() {
    assert_eq!(severity_wire("high"), "High");
    assert_eq!(severity_wire("MODERATE"), "Medium");
    assert_eq!(severity_wire("info"), "Information");
    assert_eq!(severity_wire("?"), "Unknown");
    assert!(severity_rank("Critical") > severity_rank("High"));
    assert_eq!(
        osv_id_of(Some("https://osv.dev/vulnerability/GHSA-p6mc-m468-83gw")),
        Some("GHSA-p6mc-m468-83gw".into())
    );
    assert_eq!(osv_id_of(Some("https://nvd.nist.gov/x")), None);
    assert_eq!(issue_key(Some("cve-2020-8203"), None, "t"), "CVE-2020-8203");
    assert_eq!(issue_key(Some("NSWG-ECO-516"), None, "t"), "NSWG-ECO-516");
    assert_eq!(
        issue_key(None, Some("https://osv.dev/vulnerability/GHSA-1"), "t"),
        "GHSA-1"
    );
    assert_eq!(issue_key(Some(" "), None, " title "), "title");
    assert_eq!(mint(7), "XRAY-7");
}

#[test]
fn fixed_versions_take_the_xray_form() {
    assert_eq!(fixed_versions(Some("4.17.19")), vec!["[4.17.19]"]);
    assert_eq!(fixed_versions(Some(">=4.17.19")), vec!["[4.17.19]"]);
    assert_eq!(
        fixed_versions(Some("4.17.21, 4.17.20")),
        vec!["[4.17.21]", "[4.17.20]"]
    );
    assert!(fixed_versions(Some("")).is_empty());
    assert!(fixed_versions(None).is_empty());
    assert_eq!(
        fixed_versions(Some("[4.17.19] | >= v4.17.21")),
        vec!["[4.17.19]", "[4.17.21]"]
    );
    for range in [
        ">4.17.19",
        "<=5.0.0",
        "~4.17.19",
        "^4.17.19",
        "[4.17.19,5.0.0)",
    ] {
        assert!(fixed_versions(Some(range)).is_empty(), "{range}");
    }
}

fn raw(cve: &str, sev: &str, fixed: Option<&str>, url: Option<&str>) -> Raw {
    Raw {
        severity: sev.into(),
        title: format!("title {cve}"),
        description: Some(format!("about {cve}")),
        cve_id: Some(cve.into()),
        component: Some("lodash".into()),
        version: Some("4.17.15".into()),
        fixed_version: fixed.map(String::from),
        source_url: url.map(String::from),
    }
}

#[test]
fn duplicates_across_scanners_fold_into_one_hit() {
    let pkgs = vec![Package {
        name: "lodash".into(),
        version: Some("4.17.15".into()),
        id: lodash(),
        licenses: vec![],
    }];
    let rows = vec![
        raw(
            "CVE-2020-8203",
            "high",
            Some("4.17.19"),
            Some("https://osv.dev/vulnerability/GHSA-p6mc-m468-83gw"),
        ),
        raw("CVE-2020-8203", "critical", Some(">=4.17.19"), None),
        raw("CVE-2020-8203", "high", Some("4.17.20"), None),
        raw("NSWG-ECO-516", "high", Some(">=4.17.19"), None),
    ];
    let hits = dedupe(&rows, &pkgs, &lodash());
    // the NSWG report is not in Xray's feed
    assert_eq!(hits.len(), 1);
    let h = &hits[0];
    assert_eq!(h.key, "CVE-2020-8203");
    assert_eq!(h.component, "npm://lodash:4.17.15");
    assert_eq!(h.severity, "Critical");
    assert_eq!(h.osv_id.as_deref(), Some("GHSA-p6mc-m468-83gw"));
    assert!(h.aliases.contains("GHSA-p6mc-m468-83gw"));
    assert_eq!(h.fixed_versions, vec!["[4.17.19]", "[4.17.20]"]);
    assert_eq!(h.summary, "title CVE-2020-8203");
    assert!(!in_feed("NSWG-ECO-516"));
    assert!(in_feed("GHSA-p6mc-m468-83gw"));
    assert!(in_feed("CVE-2020-8203"));
}

#[test]
fn findings_land_on_the_package_they_name() {
    let inner = component_id("npm", None, "minimist", "1.2.0");
    let pkgs = vec![
        Package {
            name: "minimist".into(),
            version: Some("1.2.0".into()),
            id: inner.clone(),
            licenses: vec![],
        },
        Package {
            name: "minimist".into(),
            version: Some("0.0.8".into()),
            id: component_id("npm", None, "minimist", "0.0.8"),
            licenses: vec![],
        },
    ];
    let root = generic_component("abc", "a.zip");
    let mut r = raw("CVE-1", "low", None, None);
    r.component = Some("minimist".into());
    r.version = Some("0.0.8".into());
    assert_eq!(
        dedupe(&[r.clone()], &pkgs, &root)[0].component,
        "npm://minimist:0.0.8"
    );
    r.version = Some("9".into());
    assert_eq!(
        dedupe(&[r.clone()], &pkgs, &root)[0].component,
        inner.scheme
    );
    r.component = Some("other".into());
    assert_eq!(dedupe(&[r.clone()], &pkgs, &root)[0].component, root.scheme);
    r.component = None;
    assert_eq!(dedupe(&[r], &pkgs, &root)[0].component, root.scheme);
}

#[test]
fn advisory_matches_become_rows() {
    let m = AdvisoryMatch {
        id: "GHSA-r9hx".into(),
        summary: None,
        details: Some("d".into()),
        severity: "HIGH".into(),
        aliases: vec!["PYSEC-1".into(), "CVE-2019-11324".into()],
        affected_version: None,
        fixed_version: Some("1.24.2".into()),
        source: "osv.dev".into(),
        source_url: None,
    };
    let r = raw_of_match(&m, "urllib3", "1.24.1");
    assert_eq!(r.cve_id.as_deref(), Some("CVE-2019-11324"));
    assert_eq!(r.title, "Vulnerability GHSA-r9hx");
    assert_eq!(
        r.source_url.as_deref(),
        Some("https://osv.dev/vulnerability/GHSA-r9hx")
    );
    let root = component_id("pypi", None, "urllib3", "1.24.1");
    let hits = dedupe(&[r], &[], &root);
    assert_eq!(hits[0].severity, "High");
    assert_eq!(hits[0].fixed_versions, vec!["[1.24.2]"]);
    let bare = AdvisoryMatch {
        aliases: vec![],
        ..m
    };
    assert_eq!(
        raw_of_match(&bare, "u", "1").cve_id.as_deref(),
        Some("GHSA-r9hx")
    );
    let alpine = AdvisoryMatch {
        id: "ALPINE-CVE-2021-42374".into(),
        aliases: vec![],
        ..bare
    };
    assert_eq!(
        raw_of_match(&alpine, "busybox", "1").cve_id.as_deref(),
        Some("CVE-2021-42374")
    );
    assert_eq!(
        distro_cve("DEBIAN-CVE-2019-1543").as_deref(),
        Some("CVE-2019-1543")
    );
    assert_eq!(distro_cve("GHSA-xxxx"), None);
    assert_eq!(distro_cve("PYSEC-2019-1"), None);
}

#[test]
fn licence_names_normalise_to_keys() {
    let n = |s: &str| normalize_license(s);
    assert_eq!(n("MIT").as_deref(), Some("MIT"));
    assert_eq!(n("The MIT License").as_deref(), Some("MIT"));
    assert_eq!(
        n("The Apache Software License, Version 2.0").as_deref(),
        Some("Apache-2.0")
    );
    assert_eq!(n("Apache 2.0").as_deref(), Some("Apache-2.0"));
    assert_eq!(n("Apache License 1.1").as_deref(), Some("Apache-1.1"));
    assert_eq!(
        n("License :: OSI Approved :: MIT License").as_deref(),
        Some("MIT")
    );
    assert_eq!(n("New BSD License").as_deref(), Some("BSD-3-Clause"));
    assert_eq!(n("Simplified BSD").as_deref(), Some("BSD-2-Clause"));
    assert_eq!(n("ISC").as_deref(), Some("ISC"));
    assert_eq!(n("Mozilla Public License 2.0").as_deref(), Some("MPL-2.0"));
    assert_eq!(n("MPL 1.1").as_deref(), Some("MPL-1.1"));
    assert_eq!(n("Eclipse Public License 1.0").as_deref(), Some("EPL-1.0"));
    assert_eq!(n("EPL-2.0").as_deref(), Some("EPL-2.0"));
    assert_eq!(
        n("GNU Lesser General Public License v3").as_deref(),
        Some("LGPL-3.0")
    );
    assert_eq!(n("LGPL-2.1-only").as_deref(), Some("LGPL-2.1"));
    assert_eq!(
        n("GNU Affero General Public License").as_deref(),
        Some("AGPL-3.0")
    );
    assert_eq!(n("GPL-3.0-only").as_deref(), Some("GPL-3.0"));
    assert_eq!(
        n("GNU General Public License v2").as_deref(),
        Some("GPL-2.0")
    );
    assert_eq!(n("GPL"), None);
    assert_eq!(n("CC0-1.0").as_deref(), Some("CC0-1.0"));
    assert_eq!(n("Unlicense").as_deref(), Some("Unlicense"));
    assert_eq!(
        n("Python Software Foundation License").as_deref(),
        Some("PSF-2.0")
    );
    assert_eq!(n("0BSD").as_deref(), Some("0BSD"));
    assert_eq!(n("Zlib").as_deref(), Some("Zlib"));
    assert_eq!(n("some custom words"), None);
    assert_eq!(n("  "), None);
}

#[test]
fn declared_licences_handle_every_shape() {
    assert_eq!(
        license_keys(&json!("(MIT OR Apache-2.0)")),
        vec!["MIT", "Apache-2.0"]
    );
    assert_eq!(
        license_keys(&json!("GPL-2.0 WITH Classpath-exception-2.0")),
        vec!["GPL-2.0"]
    );
    assert_eq!(license_keys(&json!({"type":"MIT"})), vec!["MIT"]);
    assert_eq!(
        license_keys(&json!([{"type":"MIT"},{"type":"MIT"},"ISC"])),
        vec!["MIT", "ISC"]
    );
    assert!(license_keys(&json!(3)).is_empty());
    assert_eq!(
        metadata_licenses(&json!({"version_data":{"license":"MIT"}})),
        vec!["MIT"]
    );
    assert_eq!(
        metadata_licenses(&json!({"pkg_info":{"license":"MIT"}})),
        vec!["MIT"]
    );
    assert_eq!(
        metadata_licenses(
            &json!({"pkg_info":{"license":"","classifiers":["Topic :: X","License :: OSI Approved :: BSD License"]}})
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        metadata_licenses(
            &json!({"pkg_info":{"classifiers":["License :: OSI Approved :: Apache Software License 2.0"]}})
        ),
        vec!["Apache-2.0"]
    );
    assert!(metadata_licenses(&Value::Null).is_empty());
    assert_eq!(or_unknown(vec![]), vec!["Unknown"]);
    assert_eq!(or_unknown(vec!["MIT".into()]), vec!["MIT"]);
}

#[test]
fn pom_licences_are_read_from_the_licenses_block() {
    let pom = "<project><name>Commons</name><licenses><license>\
               <name>The Apache Software License, Version 2.0</name><url>u</url></license>\
               <license><name>MIT</name></license></licenses></project>";
    assert_eq!(pom_licenses(pom), vec!["Apache-2.0", "MIT"]);
    assert!(pom_licenses("<project><name>x</name></project>").is_empty());
    assert!(pom_licenses("<licenses><license><name>broken").is_empty());
}

fn osv_record() -> Value {
    json!({
        "id": "GHSA-p6mc-m468-83gw",
        "summary": "Prototype Pollution in lodash",
        "details": "Versions of lodash prior to 4.17.19 are vulnerable",
        "aliases": ["CVE-2020-8203"],
        "published": "2020-07-15T19:15:48Z",
        "database_specific": {"cwe_ids": ["CWE-1321", "CWE-770"]},
        "references": [{"type":"ADVISORY","url":"https://nvd.nist.gov/vuln/detail/CVE-2020-8203"}],
        "severity": [{"type":"CVSS_V3","score":"CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H"}],
        "affected": [
            {"package":{"name":"lodash","ecosystem":"npm"},
             "ranges":[{"type":"SEMVER","events":[{"introduced":"3.7.0"},{"fixed":"4.17.19"}]}]},
            {"package":{"name":"lodash-es","ecosystem":"npm"},
             "ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"4.17.20"}]}]}
        ]
    })
}

fn nvd_answer() -> Value {
    json!({"vulnerabilities":[{"cve":{
        "id":"CVE-2020-8203",
        "published":"2020-07-15T17:15:11.797",
        "descriptions":[{"lang":"es","value":"x"},{"lang":"en","value":"Prototype pollution attack"}],
        "metrics":{
            "cvssMetricV2":[{"type":"Primary","cvssData":{"vectorString":"AV:N/AC:M/Au:N/C:N/I:P/A:P"}}],
            "cvssMetricV31":[{"type":"Secondary","cvssData":{"vectorString":"CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H"}}]
        },
        "weaknesses":[{"description":[{"lang":"en","value":"CWE-770"}]},
                      {"description":[{"lang":"en","value":"CWE-1321"},{"lang":"en","value":"NVD-CWE-Other"}]}],
        "references":[{"url":"https://github.com/lodash/lodash/issues/4744"}]
    }}]})
}

#[test]
fn osv_records_parse() {
    let a = parse_osv(&osv_record());
    assert_eq!(a.summary.as_deref(), Some("Prototype Pollution in lodash"));
    assert_eq!(a.aliases, vec!["GHSA-p6mc-m468-83gw", "CVE-2020-8203"]);
    assert_eq!(a.cwe, vec!["CWE-1321", "CWE-770"]);
    assert_eq!(a.references.len(), 1);
    assert!(a.cvss_v3.as_deref().unwrap().starts_with("CVSS:3.1/"));
    assert_eq!(a.cvss_v2, None);
    assert_eq!(a.published.as_deref(), Some("2020-07-15T19:15:48Z"));
    let empty = parse_osv(&json!({}));
    assert_eq!(empty, Advisory::default());
}

#[test]
fn nvd_answers_parse() {
    let a = parse_nvd(&nvd_answer()).unwrap();
    assert_eq!(
        a.cvss_v2.as_deref(),
        Some("CVSS:2.0/AV:N/AC:M/Au:N/C:N/I:P/A:P")
    );
    assert!(a.cvss_v3.unwrap().starts_with("CVSS:3.1/"));
    assert_eq!(a.cwe, vec!["CWE-770", "CWE-1321"]);
    assert_eq!(a.description.as_deref(), Some("Prototype pollution attack"));
    assert_eq!(a.published.as_deref(), Some("2020-07-15T17:15:11.797"));
    assert!(parse_nvd(&json!({"vulnerabilities":[]})).is_none());
}

#[test]
fn vulnerable_ranges_follow_the_osv_events() {
    let aff = osv_record()["affected"].clone();
    assert_eq!(
        vulnerable_ranges(&aff, "npm", "lodash"),
        vec!["[3.7.0, 4.17.19)"]
    );
    assert_eq!(
        vulnerable_ranges(&aff, "npm", "lodash-es"),
        vec!["(,4.17.20)"]
    );
    assert!(vulnerable_ranges(&aff, "PyPI", "lodash").is_empty());
    let more = json!([{"package":{"name":"Foo_Bar","ecosystem":"PyPI"},"ranges":[{"events":[
        {"introduced":"1.0"},{"last_affected":"1.4"},{"introduced":"2.0"}]}]}]);
    assert_eq!(
        vulnerable_ranges(&more, "pypi", "foo-bar"),
        vec!["[1.0, 1.4]", "[2.0,)"]
    );
    let open = json!([{"package":{"name":"x","ecosystem":"npm"},"ranges":[{"events":[{"introduced":"0"}]}]}]);
    assert_eq!(vulnerable_ranges(&open, "npm", "x"), vec!["(,)"]);
    assert_eq!(osv_ecosystem("pypi"), Some("PyPI"));
    assert_eq!(osv_ecosystem("maven"), Some("Maven"));
    assert_eq!(osv_ecosystem("generic"), None);
}

#[test]
fn nvd_pacing_follows_the_key() {
    let f = Feeds::new("http://o/".into(), "http://n".into(), None);
    assert_eq!(f.osv, "http://o");
    assert!(f.nvd_interval().as_millis() > 6000);
    let k = Feeds::new("o".into(), "n".into(), Some("k".into()));
    assert!(k.nvd_interval().as_millis() < 1000);
}

// ---------------------------------------------------------------------------
// DB-backed
// ---------------------------------------------------------------------------

async fn repo(db: &StorePool, format: &str, root: &str) -> Uuid {
    arsenal_store::query_scalar(
        "INSERT INTO repositories (key, name, format, repo_type, storage_backend, storage_path) \
         VALUES ($1, $1, $2::repository_format, 'local', 'filesystem', $3) RETURNING id",
    )
    .bind(format!("xrf-{}", Uuid::new_v4().simple()))
    .bind(format)
    .bind(root)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn artifact(
    db: &StorePool,
    repo: Uuid,
    path: &str,
    name: &str,
    version: Option<&str>,
) -> Uuid {
    arsenal_store::query_scalar(
        "INSERT INTO artifacts (repository_id, path, name, version, size_bytes, checksum_sha256, \
         content_type, storage_key) VALUES ($1, $2, $3, $4, 6, $5, 'application/octet-stream', $2) \
         RETURNING id",
    )
    .bind(repo)
    .bind(path)
    .bind(name)
    .bind(version)
    .bind("a".repeat(64))
    .fetch_one(db)
    .await
    .unwrap()
}

async fn metadata(db: &StorePool, artifact: Uuid, format: &str, md: Value) {
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, $2, $3)",
    )
    .bind(artifact)
    .bind(format)
    .bind(md)
    .execute(db)
    .await
    .unwrap();
}

async fn scan(
    db: &StorePool,
    artifact: Uuid,
    repo: Uuid,
    ty: &str,
    completeness: Option<&str>,
) -> Uuid {
    let id: Uuid = arsenal_store::query_scalar(
        "INSERT INTO scan_results (artifact_id, repository_id, scan_type, status, started_at, \
         completed_at) VALUES ($1, $2, $3, 'completed', now(), now()) RETURNING id",
    )
    .bind(artifact)
    .bind(repo)
    .bind(ty)
    .fetch_one(db)
    .await
    .unwrap();
    if let Some(c) = completeness {
        arsenal_store::query("UPDATE scan_results SET scan_completeness = $2 WHERE id = $1")
            .bind(id)
            .bind(c)
            .execute(db)
            .await
            .unwrap();
    }
    id
}

#[allow(clippy::too_many_arguments)]
async fn finding(
    db: &StorePool,
    scan: Uuid,
    artifact: Uuid,
    sev: &str,
    cve: &str,
    fixed: &str,
    url: Option<&str>,
) {
    arsenal_store::query(
        "INSERT INTO scan_findings (scan_result_id, artifact_id, severity, title, cve_id, \
         affected_component, affected_version, fixed_version, source_url) \
         VALUES ($1, $2, $3, $4, $4, 'lodash', '4.17.15', $5, $6)",
    )
    .bind(scan)
    .bind(artifact)
    .bind(sev)
    .bind(cve)
    .bind(fixed)
    .bind(url)
    .execute(db)
    .await
    .unwrap();
}

/// The enriched columns the lodash test reads.
type Enriched = (
    String,
    Option<String>,
    Option<f64>,
    Option<f64>,
    Vec<String>,
    Option<chrono::DateTime<chrono::Utc>>,
    i32,
    Value,
);

/// Lodash scanned by OSV and Trivy (with Trivy's duplicate row): one issue
/// per advisory, stable ids across re-ingests, MIT from the npm metadata,
/// then the OSV and NVD feeds fill CVSS, CWE and the publication date.
#[tokio::test]
async fn ingest_folds_scanners_and_enrichment_fills_the_issue() {
    let Some(db) = crate::testing::try_pool_with(2).await else {
        return;
    };
    let n = Uuid::new_v4().as_u128() % 1_000_000;
    let cve = format!("CVE-2098-{n}");
    let other = format!("GHSA-t-{n}");
    let ghsa = format!("GHSA-t{n}");
    let r = repo(&db, "npm", "/tmp/none").await;
    let a = artifact(
        &db,
        r,
        "lodash/-/lodash-4.17.15.tgz",
        "lodash",
        Some("4.17.15"),
    )
    .await;
    metadata(
        &db,
        a,
        "npm",
        json!({"name":"lodash","version":"4.17.15","version_data":{"license":"MIT"}}),
    )
    .await;
    let dep = scan(&db, a, r, "dependency", None).await;
    let fs = scan(&db, a, r, "filesystem", None).await;
    let osv_url = format!("https://osv.dev/vulnerability/{ghsa}");
    finding(&db, dep, a, "high", &cve, "4.17.19", Some(&osv_url)).await;
    finding(&db, fs, a, "high", &cve, ">=4.17.19", None).await;
    finding(&db, fs, a, "high", &cve, ">=4.17.19", None).await;
    finding(&db, fs, a, "medium", &other, ">=4.17.19", None).await;
    arsenal_store::query(
        "INSERT INTO scan_packages (scan_result_id, artifact_id, name, version, purl) \
         VALUES ($1, $2, 'lodash', '4.17.15', 'pkg:npm/lodash@4.17.15')",
    )
    .bind(fs)
    .bind(a)
    .execute(&db)
    .await
    .unwrap();

    ingest(&db, None, a, false).await.unwrap();
    let rows: Vec<(String, String, String, Vec<String>)> = arsenal_store::query_as(
        "SELECT f.issue_id, i.issue_key, f.component_id, f.fixed_versions FROM compat_xr_findings f \
         JOIN compat_xr_issues i USING (issue_id) WHERE f.artifact_id = $1 ORDER BY i.issue_key",
    )
    .bind(a)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].1, cve);
    assert!(rows[0].0.starts_with("XRAY-"));
    assert_eq!(rows[0].2, "npm://lodash:4.17.15");
    assert_eq!(rows[0].3, vec!["[4.17.19]"]);
    assert_eq!(rows[1].1, other);
    let comps: Vec<(String, Vec<String>, bool)> = arsenal_store::query_as(
        "SELECT component_id, licenses, is_root FROM compat_xr_components WHERE artifact_id = $1",
    )
    .bind(a)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        comps,
        vec![("npm://lodash:4.17.15".into(), vec!["MIT".into()], true)]
    );

    // Re-ingest keeps the ids; ensure() sees fresh findings and does nothing.
    ingest(&db, None, a, false).await.unwrap();
    ensure(&db, None, a).await.unwrap();
    let again: Vec<String> = arsenal_store::query_scalar(
        "SELECT f.issue_id FROM compat_xr_findings f JOIN compat_xr_issues i USING (issue_id) \
         WHERE f.artifact_id = $1 ORDER BY i.issue_key",
    )
    .bind(a)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(again, rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>());

    // Enrichment against mock feeds.
    let server = wiremock::MockServer::start().await;
    let mut rec = osv_record();
    rec["id"] = json!(ghsa);
    rec["aliases"] = json!([cve]);
    wiremock::Mock::given(wiremock::matchers::path(format!("/v1/vulns/{ghsa}")))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(rec))
        .mount(&server)
        .await;
    wiremock::Mock::given(wiremock::matchers::path("/nvd"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(nvd_answer()))
        .mount(&server)
        .await;
    let feeds = Feeds::new(server.uri(), format!("{}/nvd", server.uri()), None);
    // Other tests' issues may be pending too: run until ours are done.
    for _ in 0..20 {
        enrich_pending(&db, &feeds, 200, false).await.unwrap();
        let done: bool = arsenal_store::query_scalar(
            "SELECT bool_and(osv_at IS NOT NULL) FROM compat_xr_issues WHERE issue_key = ANY($1)",
        )
        .bind(vec![cve.clone(), other.clone()])
        .fetch_one(&db)
        .await
        .unwrap();
        if done {
            break;
        }
    }
    // NVD one at a time; force ours to be next.
    arsenal_store::query(
        "UPDATE compat_xr_issues SET nvd_at = now() WHERE nvd_at IS NULL AND issue_key <> $1",
    )
    .bind(&cve)
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(enrich_pending(&db, &feeds, 0, true).await.unwrap(), 1);

    let (summary, v2, v2s, v3s, cwe, published, osv_tries, refs): Enriched = arsenal_store::query_as(
        "SELECT summary, cvss_v2_vector, cvss_v2_score, cvss_v3_score, cwe, published, osv_tries, \
         refs FROM compat_xr_issues WHERE issue_key = $1",
    )
    .bind(&cve)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(summary, "Prototype Pollution in lodash");
    assert_eq!(v2.as_deref(), Some("CVSS:2.0/AV:N/AC:M/Au:N/C:N/I:P/A:P"));
    assert_eq!(v2s, Some(5.8));
    assert_eq!(v3s, Some(7.4));
    let cwe: BTreeSet<String> = cwe.into_iter().collect();
    assert_eq!(
        cwe,
        BTreeSet::from(["CWE-1321".to_string(), "CWE-770".to_string()])
    );
    assert!(published.is_some());
    assert_eq!(osv_tries, 0);
    assert_eq!(refs.as_array().map(Vec::len), Some(1));
    // The other advisory id is unknown to the (mock) feed: given up at once.
    let (osv_at, tries): (Option<chrono::DateTime<chrono::Utc>>, i32) = arsenal_store::query_as(
        "SELECT osv_at, osv_tries FROM compat_xr_issues WHERE issue_key = $1",
    )
    .bind(&other)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(osv_at.is_some());
    assert_eq!(tries, 1);

    arsenal_store::query("DELETE FROM repositories WHERE id = $1")
        .bind(r)
        .execute(&db)
        .await
        .unwrap();
    arsenal_store::query("DELETE FROM compat_xr_issues WHERE issue_key = ANY($1)")
        .bind(vec![cve, other])
        .execute(&db)
        .await
        .unwrap();
}

/// A Maven jar: licences from the pom beside it, identity from the GAV
/// metadata; an artifact without a vulnerability scan stores its root.
#[tokio::test]
async fn maven_licences_come_from_the_pom() {
    let Some(db) = crate::testing::try_pool_with(2).await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().to_string();
    let registry = StorageRegistry::new(HashMap::new(), "filesystem".into());
    let storage = registry
        .backend_for(&StorageLocation {
            backend: "filesystem".into(),
            path: root.clone(),
        })
        .unwrap();
    let dirp = "commons-collections/commons-collections/3.2.1";
    let pom = format!("{dirp}/commons-collections-3.2.1.pom");
    storage
        .put(
            &pom,
            bytes::Bytes::from_static(
                b"<project><licenses><license><name>The Apache Software License, Version 2.0</name></license></licenses></project>",
            ),
        )
        .await
        .unwrap();
    let r = repo(&db, "maven", &root).await;
    let jar = artifact(
        &db,
        r,
        &format!("{dirp}/commons-collections-3.2.1.jar"),
        "commons-collections",
        Some("3.2.1"),
    )
    .await;
    artifact(&db, r, &pom, "commons-collections", Some("3.2.1")).await;
    metadata(&db, jar, "maven", json!({"groupId":"commons-collections","artifactId":"commons-collections","version":"3.2.1"})).await;
    let fs = scan(&db, jar, r, "filesystem", None).await;
    arsenal_store::query(
        "INSERT INTO scan_findings (scan_result_id, artifact_id, severity, title, cve_id, \
         affected_component, affected_version, fixed_version) VALUES \
         ($1, $2, 'critical', 't', 'CVE-2015-7501', 'commons-collections:commons-collections', '3.2.1', '3.2.2'), \
         ($1, $2, 'critical', 't', 'CVE-2015-7501', 'commons-collections:commons-collections', '3.2.1', '3.2.2')",
    )
    .bind(fs)
    .bind(jar)
    .execute(&db)
    .await
    .unwrap();
    ingest(&db, Some(&registry), jar, false).await.unwrap();
    let comps: Vec<(String, Vec<String>)> = arsenal_store::query_as(
        "SELECT component_id, licenses FROM compat_xr_components WHERE artifact_id = $1",
    )
    .bind(jar)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        comps,
        vec![(
            "gav://commons-collections:commons-collections:3.2.1".into(),
            vec!["Apache-2.0".into()]
        )]
    );
    let n: i64 = arsenal_store::query_scalar(
        "SELECT count(*) FROM compat_xr_findings WHERE artifact_id = $1",
    )
    .bind(jar)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(n, 1);

    // An uncatalogued wheel without the fallback: just its root, Unknown.
    let p = repo(&db, "pypi", &root).await;
    let whl = artifact(
        &db,
        p,
        "urllib3/urllib3-1.24.1-py2.py3-none-any.whl",
        "urllib3",
        Some("1.24.1"),
    )
    .await;
    scan(&db, whl, p, "dependency", Some("not_cataloged")).await;
    ingest(&db, Some(&registry), whl, false).await.unwrap();
    let comps: Vec<(String, Vec<String>)> = arsenal_store::query_as(
        "SELECT component_id, licenses FROM compat_xr_components WHERE artifact_id = $1",
    )
    .bind(whl)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        comps,
        vec![("pypi://urllib3:1.24.1".into(), vec!["Unknown".into()])]
    );
    // A missing artifact is a no-op.
    ingest(&db, None, Uuid::new_v4(), false).await.unwrap();

    for id in [r, p] {
        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(id)
            .execute(&db)
            .await
            .unwrap();
    }
    arsenal_store::query(
        "DELETE FROM compat_xr_issues WHERE issue_key = 'CVE-2015-7501' AND NOT EXISTS \
                 (SELECT 1 FROM compat_xr_findings f WHERE f.issue_id = compat_xr_issues.issue_id)",
    )
    .execute(&db)
    .await
    .unwrap();
}
