use super::*;
use crate::compat::scan::evaluate::{ActiveWatch, IgnoreRule, WatchRef};
use crate::compat::xray::policy_model::Policy;

const ROOT: &str = "npm://epaudit:1.0.0";
const LODASH: &str = "npm://lodash:4.17.15";

fn tree() -> Value {
    json!({
        "component_id": ROOT,
        "nodes": [
            {"component_id": LODASH},
            {"component_id": "npm://a:1.0.0", "nodes": [
                {"component_id": LODASH},
                {"component_id": ROOT}
            ]},
            {"component_id": ""},
            {"nodes": []}
        ]
    })
}

fn row(id: &str, key: &str) -> IssueRow {
    IssueRow {
        issue_id: id.into(),
        issue_key: key.into(),
        aliases: vec!["GHSA-p6mc-m468-83gw".into()],
        provider: "OSV".into(),
        issue_type: "security".into(),
        summary: "Prototype Pollution in lodash".into(),
        description: "d".into(),
        cvss_v2_vector: Some("AV:N/AC:M/Au:N/C:P/I:P/A:P".into()),
        cvss_v2_score: None,
        cvss_v3_vector: Some("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H".into()),
        cvss_v3_score: Some(7.4),
        cvss_v4_vector: None,
        cwe: vec!["CWE-1321".into(), "NVD-CWE-noinfo".into()],
        published: None,
        created_at: Utc::now(),
        refs: json!(["https://github.com/advisories/GHSA-p6mc-m468-83gw"]),
        osv_affected: Some(json!([{
            "package": {"ecosystem": "npm", "name": "lodash"},
            "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "4.17.19"}]}]
        }])),
    }
}

fn outcome() -> Outcome {
    Outcome {
        components: vec![
            Comp {
                id: LODASH.into(),
                paths: vec![vec![ROOT.into(), LODASH.into()]],
                licenses: vec!["MIT".into()],
            },
            Comp {
                id: "npm://a:1.0.0".into(),
                paths: vec![vec![ROOT.into(), "npm://a:1.0.0".into()]],
                licenses: vec![],
            },
        ],
        hits: vec![StoredHit {
            issue_id: "XRAY-1".into(),
            component: LODASH.into(),
            severity: "High".into(),
            fixed_versions: vec!["[4.17.19]".into()],
        }],
        package_type: None,
    }
}

fn rendering<'a>(
    o: &'a Outcome,
    issues: &'a [IssueView],
    extra: &'a HashMap<String, IssueExtra>,
) -> Rendering<'a> {
    Rendering {
        scan_id: Uuid::nil(),
        root: ROOT,
        outcome: o,
        issues,
        extra,
        include_vulnerabilities: true,
        include_licenses: true,
        violations: None,
    }
}

#[test]
fn walk_lists_components_with_paths_from_the_root() {
    let comps = walk(ROOT, tree().get("nodes"));
    let ids: Vec<&str> = comps.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(ids, vec![LODASH, "npm://a:1.0.0"]);
    assert_eq!(
        comps[0].1,
        vec![
            vec![ROOT.to_string(), LODASH.to_string()],
            vec![ROOT.to_string(), "npm://a:1.0.0".into(), LODASH.into()],
        ]
    );
}

#[test]
fn walk_without_nodes_scans_the_root() {
    let comps = walk(LODASH, None);
    assert_eq!(
        comps,
        vec![(LODASH.to_string(), vec![vec![LODASH.to_string()]])]
    );
    assert!(walk("", None).is_empty());
}

#[test]
fn walk_caps_paths_per_component() {
    let nodes: Vec<Value> = (0..20)
        .map(|i| json!({"component_id": format!("npm://p{i}:1"), "nodes": [{"component_id": LODASH}]}))
        .collect();
    let comps = walk(ROOT, Some(&Value::Array(nodes)));
    let lodash = comps.iter().find(|(c, _)| c == LODASH).unwrap();
    assert_eq!(lodash.1.len(), MAX_PATHS);
}

#[test]
fn ids_parse_into_scheme_name_and_version() {
    assert_eq!(parse_id(LODASH), Some(("npm", "lodash", "4.17.15")));
    assert_eq!(
        parse_id("gav://org.x:y:1.0"),
        Some(("gav", "org.x:y", "1.0"))
    );
    assert_eq!(parse_id("npm://x"), None);
    assert_eq!(parse_id("lodash:1"), None);
    assert_eq!(package_type("gav"), "maven");
    assert_eq!(package_type("npm"), "npm");
}

#[test]
fn components_keep_the_id_as_sent() {
    let c = component("gav://commons-collections:commons-collections:3.2.1").unwrap();
    assert_eq!(
        c.scheme,
        "gav://commons-collections:commons-collections:3.2.1"
    );
    assert_eq!(
        c.purl,
        "pkg:maven/commons-collections/commons-collections@3.2.1"
    );
    let s = component("npm://@types/node:1.0.0").unwrap();
    assert_eq!(s.purl, "pkg:npm/%40types/node@1.0.0");
    assert!(component("bogus").is_none());
}

#[test]
fn dependencies_name_the_osv_ecosystem() {
    let comps = vec![
        (LODASH.to_string(), vec![]),
        ("generic://x:1".to_string(), vec![]),
        ("pypi://urllib3:1.24.1".to_string(), vec![]),
    ];
    let deps = dependencies(&comps);
    assert_eq!(deps.len(), 2);
    assert_eq!(deps[0].0, 0);
    assert_eq!(deps[0].1.ecosystem, "npm");
    assert_eq!(deps[1].0, 2);
    assert_eq!(deps[1].1.ecosystem, "PyPI");
    assert_eq!(packages(&comps).len(), 3);
}

#[test]
fn findings_land_on_their_exact_node() {
    let comps = vec![
        (LODASH.to_string(), vec![]),
        ("npm://lodash:4.17.21".to_string(), vec![]),
    ];
    let pkgs = packages(&comps);
    let root = component(ROOT).unwrap();
    let raw = |comp: &str, fix: &str| Raw {
        severity: "high".into(),
        title: "Prototype Pollution".into(),
        cve_id: Some("CVE-2020-8203".into()),
        component: Some(comp.into()),
        fixed_version: Some(fix.into()),
        source_url: Some("https://osv.dev/vulnerability/GHSA-p6mc-m468-83gw".into()),
        ..Raw::default()
    };
    let hits = place(
        &[raw(LODASH, "4.17.19"), raw(LODASH, "4.17.20")],
        &pkgs,
        &root,
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].component, LODASH);
    assert_eq!(hits[0].key, "CVE-2020-8203");
    assert_eq!(hits[0].fixed_versions, vec!["[4.17.19]", "[4.17.20]"]);
}

#[test]
fn cves_carry_scores_vectors_and_cwe_details() {
    let rows = vec![row("XRAY-1", "CVE-2020-8203")];
    let issues = issue_views(&outcome(), &rows);
    let cves = cves_doc(&issues[0]);
    assert_eq!(cves.len(), 1);
    let c = &cves[0];
    assert_eq!(c["cve"], "CVE-2020-8203");
    assert_eq!(c["cvss_v3_score"], "7.4");
    assert!(c["cvss_v3_vector"].as_str().unwrap().starts_with("CVSS:3"));
    assert_eq!(c["cvss_v2_vector"], "AV:N/AC:M/Au:N/C:P/I:P/A:P");
    assert_eq!(c["cvss_v2_score"], "6.8");
    assert!(c.get("cvss_v4_score").is_none() && c.get("cvss_v4_vector").is_none());
    let d = c["cwe_details"].as_object().unwrap();
    assert_eq!(d.len(), 1);
    assert!(d["CWE-1321"]["name"]
        .as_str()
        .unwrap()
        .contains("Prototype"));
}

#[test]
fn unknown_scores_are_empty_but_present() {
    let mut r = row("XRAY-1", "CVE-2020-8203");
    r.cvss_v2_vector = None;
    r.cwe = vec![];
    let issues = issue_views(&outcome(), &[r]);
    let c = &cves_doc(&issues[0])[0];
    assert_eq!(c["cvss_v2_score"], "");
    assert_eq!(c["cvss_v2_vector"], "");
    assert!(c.get("cwe_details").is_none());
}

#[test]
fn render_gives_vulnerabilities_licences_and_header() {
    let o = outcome();
    let rows = vec![row("XRAY-1", "CVE-2020-8203")];
    let issues = issue_views(&o, &rows);
    let extra = extras(&rows);
    let doc = render(&rendering(&o, &issues, &extra));
    assert_eq!(doc["status"], "completed");
    assert_eq!(doc["progress_percentage"], 100);
    assert_eq!(doc["package_type"], "npm");
    assert_eq!(doc["component_id"], ROOT);
    assert_eq!(doc["top_vuln_severity"], "High");
    let v = &doc["vulnerabilities"][0];
    assert_eq!(v["issue_id"], "XRAY-1");
    assert_eq!(v["provider"], "OSV");
    assert_eq!(v["is_high_profile"], false);
    assert_eq!(
        v["references"][0],
        "https://github.com/advisories/GHSA-p6mc-m468-83gw"
    );
    let c = &v["components"][LODASH];
    assert_eq!(c["component_id"], LODASH);
    assert_eq!(c["package_name"], "lodash");
    assert_eq!(c["package_version"], "4.17.15");
    assert_eq!(c["package_type"], "npm");
    assert_eq!(c["fixed_versions"], json!(["[4.17.19]"]));
    assert_eq!(c["infected_versions"], json!(["(,4.17.19)"]));
    assert_eq!(c["impact_paths"][0][0]["component_id"], ROOT);
    assert_eq!(c["impact_paths"][0][1]["component_id"], LODASH);
    assert!(v["components"].get("npm://a:1.0.0").is_none());
    let l = &doc["licenses"];
    assert_eq!(l.as_array().unwrap().len(), 1);
    assert_eq!(l[0]["license_key"], "MIT");
    assert_eq!(l[0]["license_name"], "The MIT License");
    assert!(!l[0]["references"].as_array().unwrap().is_empty());
    assert_eq!(
        l[0]["components"][LODASH]["impact_paths"][0][0]["component_id"],
        ROOT
    );
}

#[test]
fn render_leaves_out_what_was_not_asked() {
    let o = outcome();
    let rows = vec![row("XRAY-1", "CVE-2020-8203")];
    let issues = issue_views(&o, &rows);
    let extra = extras(&rows);
    let mut r = rendering(&o, &issues, &extra);
    r.include_vulnerabilities = false;
    r.include_licenses = false;
    let doc = render(&r);
    assert!(doc.get("vulnerabilities").is_none());
    assert!(doc.get("licenses").is_none());
    assert_eq!(doc["top_vuln_severity"], "High");
    let clean = Outcome::default();
    let doc = render(&rendering(&clean, &[], &extra));
    assert!(doc.get("top_vuln_severity").is_none());
    assert_eq!(doc["vulnerabilities"], json!([]));
}

fn policy(name: &str, kind: &str, rules: Value) -> Policy {
    Policy {
        id: Uuid::new_v4(),
        name: name.into(),
        project_key: None,
        policy_type: kind.into(),
        description: None,
        rules,
        author: "admin".into(),
        created_at: Utc::now(),
        modified_at: Utc::now(),
    }
}

#[test]
fn watch_mode_gives_violations_with_policies_and_fail_build() {
    let o = outcome();
    let rows = vec![row("XRAY-1", "CVE-2020-8203")];
    let issues = issue_views(&o, &rows);
    let extra = extras(&rows);
    let sec = policy(
        "p-sec",
        "security",
        json!([{"name": "r1", "priority": 1, "criteria": {"min_severity": "high"},
                 "actions": {"fail_build": true}}]),
    );
    let lic = policy(
        "p-lic",
        "license",
        json!([{"name": "r2", "priority": 1, "criteria": {"banned_licenses": ["MIT"]},
                 "actions": {}}]),
    );
    let w = ActiveWatch {
        watch: WatchRef {
            id: Uuid::new_v4(),
            name: "w1".into(),
            resources: json!([{"type": "all-repos"}]),
        },
        policies: vec![sec.clone(), lic.clone()],
    };
    let found = violations(&o, ROOT, None, &issues, std::slice::from_ref(&w), &[]);
    assert_eq!(found.len(), 2);
    let mut names = HashMap::new();
    names.insert(
        w.watch.id,
        (
            "w1".to_string(),
            [(sec.id, "p-sec".to_string()), (lic.id, "p-lic".to_string())]
                .into_iter()
                .collect::<HashMap<_, _>>(),
        ),
    );
    let mut r = rendering(&o, &issues, &extra);
    r.violations = Some((&found, &names));
    let doc = render(&r);
    assert!(doc.get("vulnerabilities").is_none());
    let v = doc["violations"].as_array().unwrap();
    assert_eq!(v.len(), 2);
    let s = v.iter().find(|v| v["type"] == "security").unwrap();
    assert_eq!(s["watch_name"], "w1");
    assert_eq!(
        s["policies"],
        json!([{"policy": "p-sec", "rule": "r1", "is_blocking": false}])
    );
    assert_eq!(s["fail_build"], true);
    assert!(s["components"].get(LODASH).is_some());
    let l = v.iter().find(|v| v["type"] == "license").unwrap();
    assert_eq!(l["license_key"], "MIT");
    assert_eq!(l["fail_build"], false);
    assert!(l["components"].get(LODASH).is_some());
    assert_eq!(doc["top_vuln_severity"], "High");

    // An ignored violation is left out.
    let mut ignored = found.clone();
    for v in &mut ignored {
        v.ignore_rule_id = Some(Uuid::new_v4());
    }
    r.violations = Some((&ignored, &names));
    assert_eq!(render(&r)["violations"], json!([]));
}

#[test]
fn violations_ignore_rules_by_watch() {
    let o = outcome();
    let rows = vec![row("XRAY-1", "CVE-2020-8203")];
    let issues = issue_views(&o, &rows);
    let sec = policy(
        "p",
        "security",
        json!([{"name": "r1", "criteria": {"min_severity": "low"}, "actions": {}}]),
    );
    let w = ActiveWatch {
        watch: WatchRef {
            id: Uuid::new_v4(),
            name: "w1".into(),
            resources: json!([]),
        },
        policies: vec![sec],
    };
    let rule = IgnoreRule {
        id: Uuid::new_v4(),
        filters: json!({"cves": ["CVE-2020-8203"]}),
        expires_at: None,
    };
    let found = violations(
        &o,
        ROOT,
        Some("npm-local/x"),
        &issues,
        &[w],
        std::slice::from_ref(&rule),
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].ignore_rule_id, Some(rule.id));
}

#[test]
fn deps_dev_keys_and_licences() {
    assert_eq!(
        depsdev_key(LODASH),
        Some(("npm", "lodash".to_string(), "4.17.15".to_string()))
    );
    assert_eq!(
        depsdev_key("gav://g:a:1").map(|k| k.1),
        Some("g:a".to_string())
    );
    assert!(depsdev_key("generic://x:1").is_none());
    assert_eq!(
        depsdev_licenses(&json!({"licenses": ["MIT OR Apache-2.0"]})),
        vec!["MIT", "Apache-2.0"]
    );
    assert!(depsdev_licenses(&json!({})).is_empty());
}

#[test]
fn component_views_mark_unknown_licences() {
    let v = component_views(&outcome(), ROOT);
    assert_eq!(v[0].licenses, vec!["MIT"]);
    assert_eq!(v[1].licenses, vec![findings::UNKNOWN_LICENSE]);
    assert_eq!(v[0].short_id, "lodash:4.17.15");
    assert_eq!(v[0].pkg_type, "npm");
}

#[test]
fn extras_read_string_and_object_references() {
    let mut r = row("XRAY-1", "CVE-1");
    r.refs = json!(["https://a", {"url": "https://b"}, 3]);
    let e = extras(&[r]);
    assert_eq!(e["XRAY-1"].references, vec!["https://a", "https://b"]);
}

#[test]
fn top_severity_is_the_worst() {
    let docs = vec![
        json!({"severity": "Low"}),
        json!({"severity": "Critical"}),
        json!({"severity": "Unknown"}),
    ];
    assert_eq!(top_severity(&docs).as_deref(), Some("Critical"));
    assert_eq!(top_severity(&[json!({"severity": "Unknown"})]), None);
}

const BUSYBOX: &str = "alpine://3.10:busybox:1.30.1-r5";

#[test]
fn os_packages_parse_with_release_and_epoch() {
    assert_eq!(
        os_package(BUSYBOX),
        Some(("alpine", "3.10", "busybox", "1.30.1-r5"))
    );
    assert_eq!(
        os_package("debian://buster:bsdutils:1:2.33.1-0.1"),
        Some(("debian", "buster", "bsdutils", "1:2.33.1-0.1"))
    );
    assert_eq!(os_package("npm://lodash:4.17.15"), None);
    assert_eq!(os_package("alpine://3.10:busybox"), None);
    assert_eq!(
        os_ecosystem("alpine", "3.10").as_deref(),
        Some("Alpine:v3.10")
    );
    assert_eq!(
        os_ecosystem("alpine", "3.10.9").as_deref(),
        Some("Alpine:v3.10")
    );
    assert_eq!(
        os_ecosystem("debian", "buster").as_deref(),
        Some("Debian:10")
    );
    assert_eq!(os_ecosystem("ubuntu", "focal"), None);
    assert_eq!(os_ecosystem("alpine", "edge"), None);
}

#[test]
fn os_packages_are_osv_queries_and_components() {
    let comps = walk(
        "docker://alpine:3.10",
        Some(&json!([{"component_id": BUSYBOX}, {"component_id": "debian://buster:libc6:1:2.28"}])),
    );
    let deps = dependencies(&comps);
    assert_eq!(deps.len(), 2);
    assert_eq!(deps[0].1.ecosystem, "Alpine:v3.10");
    assert_eq!(deps[0].1.name, "busybox");
    assert_eq!(deps[0].1.version.as_deref(), Some("1.30.1-r5"));
    assert_eq!(deps[1].1.ecosystem, "Debian:10");
    assert_eq!(deps[1].1.version.as_deref(), Some("1:2.28"));
    let pkgs = packages(&comps);
    assert_eq!(pkgs[0].name, "busybox");
    assert_eq!(pkgs[0].id.scheme, BUSYBOX);
    assert_eq!(
        pkgs[0].id.purl,
        "pkg:apk/alpine/busybox@1.30.1-r5?distro=3.10"
    );
    let c = Comp {
        id: BUSYBOX.into(),
        paths: vec![],
        licenses: vec![],
    };
    let doc = component_doc(&c, Map::new());
    assert_eq!(doc["package_name"], "busybox");
    assert_eq!(doc["package_version"], "1.30.1-r5");
    assert_eq!(doc["package_type"], "alpine");
}

#[test]
fn later_alpine_branches_add_only_advisories_the_own_branch_never_records() {
    let deps = vec![(
        3usize,
        Dependency {
            name: "busybox".into(),
            version: Some("1.30.1-r5".into()),
            ecosystem: "Alpine:v3.10".into(),
        },
    )];
    let reqs = later_requests(&deps);
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].2.first().map(String::as_str), Some("Alpine:v3.11"));
    assert_eq!(reqs[0].2.last().map(String::as_str), Some("Alpine:v3.30"));
    let batch = later_batch(&reqs);
    assert_eq!(batch.len(), reqs[0].2.len() + 1);
    assert!(batch[0].get("version").is_none());
    assert_eq!(batch[1]["version"], "1.30.1-r5");
    assert_eq!(batch[1]["package"]["ecosystem"], "Alpine:v3.11");
    // own branch knows 28831 (fixed there in r5); v3.11 adds 42374
    let mut answers = vec![vec!["ALPINE-CVE-2021-28831".to_string()]];
    answers.push(vec![
        "ALPINE-CVE-2021-28831".to_string(),
        "ALPINE-CVE-2021-42374".to_string(),
    ]);
    answers.push(vec!["ALPINE-CVE-2022-1".to_string()]);
    answers.resize(batch.len(), Vec::new());
    let q = later_queries(&reqs, &answers);
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].0, 3);
    assert_eq!(q[0].1.ecosystem, "Alpine:v3.11");
    assert_eq!(q[0].1.name, "busybox");
    assert_eq!(
        q[0].2.iter().cloned().collect::<Vec<_>>(),
        vec!["ALPINE-CVE-2021-42374".to_string()]
    );
    // nothing new anywhere: no later query
    let none = vec![vec!["ALPINE-CVE-2021-28831".to_string()]; batch.len()];
    assert!(later_queries(&reqs, &none).is_empty());
    // a short answer adds nothing
    assert!(later_queries(&reqs, &answers[..1]).is_empty());
    // only Alpine asks later branches
    let deb = vec![(
        0usize,
        Dependency {
            ecosystem: "Debian:10".into(),
            ..deps[0].1.clone()
        },
    )];
    assert!(later_requests(&deb).is_empty());
}

#[test]
fn batch_ids_read_each_query() {
    let body = json!({"results": [{}, {"vulns": [{"id": "A"}, {"id": "B"}]}]});
    assert_eq!(
        batch_ids(&body),
        Some(vec![vec![], vec!["A".to_string(), "B".to_string()]])
    );
    assert_eq!(batch_ids(&json!({})), None);
}

#[test]
fn the_root_package_type_follows_the_graph() {
    let mut o = outcome();
    o.package_type = Some("oci".into());
    let extra = HashMap::new();
    let doc = render(&rendering(&o, &[], &extra));
    assert_eq!(doc["package_type"], "oci");
}

#[test]
fn unknown_severities_follow_the_cvss_band() {
    let mut r = row("XRAY-9", "CVE-2021-42374");
    r.cvss_v3_score = None;
    r.cvss_v3_vector = None;
    r.cvss_v2_score = None;
    assert_eq!(severity_of("High", &r), "High");
    assert_eq!(severity_of("Unknown", &r), "Unknown");
    r.cvss_v2_score = Some(9.3);
    assert_eq!(severity_of("Unknown", &r), "High");
    r.cvss_v3_vector = Some("CVSS:3.1/AV:L/AC:H/PR:L/UI:N/S:U/C:L/I:N/A:H".into());
    assert_eq!(severity_of("Unknown", &r), "Medium");
    r.cvss_v3_score = Some(9.8);
    assert_eq!(severity_of("Unknown", &r), "Critical");
    r.cvss_v3_score = Some(2.0);
    assert_eq!(severity_of("", &r), "Low");
}

#[test]
fn graph_enriches_only_unambiguous_scanner_issues() {
    let o = outcome();
    let rows = vec![row("XRAY-1", "CVE-2099-1234")];
    let mut issues = issue_views(&o, &rows);
    let extra = extras(&rows);
    let catalog = crate::compat::scan::research::fixture();
    let render_issue = |i: &IssueView| {
        vulnerability_with_research(&rendering(&o, std::slice::from_ref(i), &extra), i, &catalog)
    };
    let issue = &mut issues[0];
    let doc = render_issue(issue);
    assert_eq!(doc["severity"], "High");
    assert_eq!(
        doc["extended_information"]["jfrog_research_severity"],
        "Critical"
    );
    assert_eq!(
        doc["extended_information"]["remediation"],
        "Upgrade the test package"
    );
    issue.provider = "Custom".into();
    assert!(render_issue(issue).get("extended_information").is_none());
    issue.provider = "OSV".into();
    issue.aliases.push("CVE-2099-2345".into());
    assert!(render_issue(issue).get("extended_information").is_none());
}
