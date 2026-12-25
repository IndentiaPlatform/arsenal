use chrono::TimeZone;

use super::*;

fn t(d: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, d, 0, 0, 0).unwrap()
}

fn issue(id: &str, cve: &str, v2: Option<f64>, v3: Option<f64>) -> IssueView {
    IssueView {
        issue_id: id.into(),
        issue_key: cve.into(),
        aliases: vec![],
        provider: "OSV".into(),
        issue_type: "security".into(),
        severity: "High".into(),
        summary: "Prototype Pollution".into(),
        description: "d".into(),
        cvss_v2_vector: v2.map(|_| "AV:N/AC:M/Au:N/C:N/I:P/A:P".to_string()),
        cvss_v2_score: v2,
        cvss_v3_vector: v3.map(|_| "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H".to_string()),
        cvss_v3_score: v3,
        cvss_v4_vector: None,
        cwe: vec!["CWE-770".into()],
        published: Some(t(2)),
        created_at: t(1),
        components: vec!["npm://lodash:4.17.15".into()],
        fixed_versions: vec!["[4.17.19]".into()],
    }
}

fn comps() -> Vec<ComponentView> {
    vec![ComponentView {
        component_id: "npm://lodash:4.17.15".into(),
        short_id: "lodash:4.17.15".into(),
        pkg_type: "Npm".into(),
        licenses: vec!["MIT".into()],
        is_root: true,
        path: None,
    }]
}

fn ctx() -> ArtifactCtx {
    ArtifactCtx {
        repo_key: "npm-local".into(),
        path: "lodash/-/lodash-4.17.15.tgz".into(),
        scanned_at: Some(t(3)),
        project_keys: vec![],
    }
}

#[test]
fn v1_and_v2_read_different_content_filters() {
    let row = json!({"issue_id":"XRAY-1","impacted_artifact":"npm://lodash:4.17.15","vulnerable_component":"npm://lodash:4.17.15",
        "severity":"High","cvss3_max_score":7.4,"cwe":["CWE-770"],"published":"2020-07-15T19:15:48Z"});
    let m = |f: Value, v2: bool| vuln_content_matches(&row, &f, v2);
    for v2 in [false, true] {
        assert!(m(json!({}), v2));
        assert!(m(json!({"issue_id":"XRAY-1"}), v2));
        assert!(!m(json!({"issue_id":"XRAY-2"}), v2));
        assert!(!m(json!({"impacted_artifact":"nomatch*"}), v2));
        assert!(m(json!({"search_key":"zzz"}), v2));
    }
    // v2: severity[], cvss_v3_range, cwe[]; ignores the v1 keys
    assert!(m(json!({"severity":["high"]}), true));
    assert!(!m(json!({"severity":["Critical"]}), true));
    assert!(!m(json!({"cvss_v3_range":{"from":0,"to":1}}), true));
    assert!(m(json!({"cvss_v3_range":{"from":0,"to":10}}), true));
    assert!(m(json!({"cwe":["cwe-770"]}), true));
    assert!(!m(json!({"cwe":["CWE-1"]}), true));
    assert!(m(
        json!({"min_severity":"Critical","vulnerable_component":["*no*"]}),
        true
    ));
    assert!(m(json!({"vulnerable_component":"*no*"}), true));
    // v1: min_severity, vulnerable_component, published; ignores the v2 keys
    assert!(m(json!({"min_severity":"high"}), false));
    assert!(m(json!({"min_severity":"Medium"}), false));
    assert!(!m(json!({"min_severity":"Critical"}), false));
    assert!(m(
        json!({"severity":["Critical"],"cvss_v3_range":{"from":0,"to":1}}),
        false
    ));
    assert!(!m(json!({"vulnerable_component":"*react*"}), false));
    assert!(m(
        json!({"vulnerable_component":["*react*","*lodash*"]}),
        false
    ));
    assert!(m(json!({"published":"2020-01-01T00:00:00Z"}), false));
    assert!(!m(json!({"published":"2100-01-01T00:00:00Z"}), false));
}

#[test]
fn v1_published_must_be_a_timestamp() {
    let bad = |f: Value| {
        vuln_filter_check(&f, false)
            .err()
            .map(|e| (e.status, e.message))
    };
    assert_eq!(
        bad(json!({"published":{"start":"2100-01-01T00:00:00Z"}})),
        Some((StatusCode::BAD_REQUEST, BAD_FILTERS.to_string()))
    );
    assert!(bad(json!({"published":"yesterday"})).is_some());
    assert!(bad(json!({"published":"2100-01-01T00:00:00Z"})).is_none());
    assert!(bad(json!({})).is_none());
    assert!(vuln_filter_check(&json!({"published":{"start":"x"}}), true).is_ok());
}

#[test]
fn oprisk_rows_carry_the_assessment() {
    let mut fields = HashMap::new();
    let mut f = Map::new();
    f.insert("risk".into(), json!("High"));
    f.insert("latest_version".into(), json!("4.17.21"));
    fields.insert("npm://lodash:4.17.15".to_string(), f);
    let rows = oprisk_rows(&ctx(), &comps(), &fields);
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!(r["component"], "npm://lodash:4.17.15");
    assert_eq!(r["artifact"], "npm://lodash:4.17.15");
    assert_eq!(r["path"], "npm-local/lodash/-/lodash-4.17.15.tgz");
    assert_eq!(r["project_keys"], json!([]));
    assert_eq!(r["package_type"], "npm");
    assert_eq!(r["risk"], "High");
    assert_eq!(r["artifact_scan_time"], "2026-01-03T00:00:00Z");
    assert!(oprisk_rows(&ctx(), &comps(), &HashMap::new()).is_empty());
}

fn fact(
    kind: &str,
    issue_id: &str,
    policy: &str,
    watch: Uuid,
    ignore: Option<IgnoreRef>,
) -> ViolationFact {
    ViolationFact {
        kind: kind.into(),
        severity: "High".into(),
        issue_id: issue_id.into(),
        components: vec!["npm://lodash:4.17.15".into()],
        watch_id: watch,
        watch_name: format!("w-{}", &watch.to_string()[..4]),
        policy_name: policy.into(),
        ignore,
        created: t(4),
        updated: t(5),
    }
}

#[test]
fn violation_rows_follow_the_row_contract() {
    let w = Uuid::new_v4();
    let rule = IgnoreRef {
        id: Uuid::new_v4(),
        author: "admin".into(),
        created: t(1),
        notes: "conformance".into(),
    };
    let issues = vec![
        issue("XRAY-1", "CVE-2020-8203", Some(5.8), Some(7.4)),
        issue("XRAY-2", "GHSA-x", None, None),
    ];
    let mut op = HashMap::new();
    let mut f = Map::new();
    for (k, v) in [
        ("risk", json!("High")),
        ("risk_reason", json!("old")),
        ("released", json!("2019-07-19T02:28:46Z")),
        ("is_eol", json!(false)),
        ("latest_version", json!("4.17.21")),
        ("newer_versions", json!(3)),
        ("cadence", json!(8.5)),
        ("version", json!("4.17.15")),
    ] {
        f.insert(k.into(), v);
    }
    op.insert("npm://lodash:4.17.15".to_string(), f);
    let a = ctx();
    let c = comps();
    let sha = "ab".repeat(32);
    let vctx = ViolationCtx {
        artifact: &a,
        sha256: &sha,
        issues: &issues,
        comps: &c,
        oprisk: &op,
    };
    let facts = vec![
        fact("security", "XRAY-1", "p2", w, None),
        fact("security", "XRAY-1", "p1", w, None),
        fact("security", "XRAY-2", "p1", w, Some(rule.clone())),
        fact("license", "MIT", "l", w, None),
        fact("operational_risk", "npm://lodash:4.17.15", "o", w, None),
    ];
    let rows = violation_rows(&vctx, &facts);
    // the two policies of XRAY-1 merge into one row
    assert_eq!(rows.len(), 4);
    let sec = &rows[0];
    assert_eq!(sec["policy_names"], json!(["p1", "p2"]));
    assert_eq!(sec["watch_id"], json!(w.to_string()));
    assert_eq!(sec["vulnerable_component_sha"].as_str().unwrap().len(), 64);
    assert_eq!(sec["ui_label"], "CVE-2020-8203");
    assert_eq!(sec["cvss2_max_score"], 5.8);
    assert_eq!(sec["cvss3_max_score"], 7.4);
    assert_eq!(sec["status"], "active");
    assert_eq!(sec["ignore_rule_details"], json!({}));
    assert_eq!(sec["license_key"], "");
    assert_eq!(sec["issue_ticket"], json!([]));
    assert_eq!(sec["severity_source"], "CVSS V3 from OSV");
    assert_eq!(sec["published"], "2026-01-02T00:00:00Z");
    assert_eq!(
        sec["cves"][0]["cvss_v2_vector"],
        "CVSS:2.0/AV:N/AC:M/Au:N/C:N/I:P/A:P"
    );
    assert_eq!(sec["package_type"], "npm");
    // an issue without scores: zeros, and the v3 keys present
    let bare = &rows[1];
    assert_eq!(bare["cvss2_max_score"], 0.0);
    assert_eq!(bare["cvss3_max_score"], 0.0);
    assert!(bare["cves"][0].get("cvss_v3_score").is_some());
    assert_eq!(bare["ui_label"], "XRAY-2");
    assert_eq!(bare["severity_source"], "OSV");
    assert_eq!(bare["status"], "ignored");
    assert_eq!(
        bare["ignore_rule_details"]["id"],
        json!(rule.id.to_string())
    );
    assert_eq!(bare["ignore_rule_details"]["notes"], "conformance");
    assert_eq!(
        bare["ignore_rule_details"]["created"],
        "2026-01-01T00:00:00Z"
    );
    let lic = &rows[2];
    assert_eq!(lic["license_key"], "MIT");
    assert_eq!(lic["license_name"], "MIT License");
    assert_eq!(lic["summary"], "MIT License");
    assert_eq!(lic["ui_label"], "MIT");
    assert_eq!(lic["cvss3_max_score"], 0);
    let ops = &rows[3];
    assert_eq!(ops["latest_version"], "4.17.21");
    assert_eq!(ops["summary"], "old");
    assert_eq!(ops["license_name"], "");
    assert!(ops.get("risk").is_none() && ops.get("commits").is_none());

    let v1 = violation_v1(sec);
    assert!(v1.get("cve_ids").is_none() && v1.get("_created").is_none());
    assert!(v1.get("watch_name").is_some());

    // a missing issue still gives a row of the contract
    let none = ViolationCtx {
        issues: &[],
        ..vctx
    };
    let r = violation_rows(&none, &facts[..1]);
    assert_eq!(r[0]["summary"], "XRAY-1");
    assert_eq!(r[0]["severity_source"], "");
}

#[test]
fn v2_groups_by_issue_and_policy_set() {
    let w = Uuid::new_v4();
    let issues = vec![issue("XRAY-1", "CVE-2020-8203", None, Some(7.4))];
    let a = ctx();
    let c = comps();
    let mut other = ctx();
    other.path = "other/lodash-4.17.15.tgz".into();
    let op = HashMap::new();
    let one = ViolationCtx {
        artifact: &a,
        sha256: "",
        issues: &issues,
        comps: &c,
        oprisk: &op,
    };
    let two = ViolationCtx {
        artifact: &other,
        ..one
    };
    let rule = IgnoreRef {
        id: Uuid::new_v4(),
        author: "a".into(),
        created: t(1),
        notes: String::new(),
    };
    let mut rows = violation_rows(&one, &[fact("security", "XRAY-1", "p", w, None)]);
    rows.extend(violation_rows(
        &two,
        &[fact("security", "XRAY-1", "p", w, Some(rule))],
    ));
    rows.extend(violation_rows(
        &one,
        &[fact("license", "MIT", "l", w, None)],
    ));
    let v2 = violation_v2(&rows);
    assert_eq!(v2.len(), 2);
    let g = &v2[0];
    assert_eq!(g["active_count"], 1);
    assert_eq!(g["ignored_count"], 1);
    assert_eq!(g["impacted_artifacts"], json!(["npm://lodash:4.17.15"]));
    assert_eq!(g["component_ids"], json!(["npm://lodash:4.17.15"]));
    assert_eq!(
        g["paths"],
        json!([
            "npm-local/lodash/-/lodash-4.17.15.tgz",
            "npm-local/other/lodash-4.17.15.tgz"
        ])
    );
    assert_eq!(g["watch_names"].as_array().unwrap().len(), 1);
    assert_eq!(g["issue_tickets"], json!([]));
    assert_eq!(g["created"], "2026-01-04T00:00:00Z");
    for k in V1_ONLY {
        assert!(g.get(k).is_none(), "{k}");
    }
    assert!(g.get("cve_ids").is_none() && g.get("_created").is_none());
    assert_eq!(v2[1]["license_key"], "MIT");
    assert!(violation_v2(&[]).is_empty());
}

#[test]
fn research_is_separate_from_cvss_in_both_report_versions() {
    let issues = [issue("XRAY-1", "CVE-2099-1234", None, Some(7.4))];
    let ctx = ViolationCtx {
        artifact: &ctx(),
        sha256: "",
        issues: &issues,
        comps: &comps(),
        oprisk: &HashMap::new(),
    };
    let f = fact("security", "XRAY-1", "p", Uuid::new_v4(), None);
    let catalog = crate::compat::scan::research::fixture();
    let row = Value::Object(kind_fields(&catalog, &ctx, &f, "npm://lodash:4.17.15"));
    for view in [violation_v1(&row), violation_v2(&[row])[0].clone()] {
        assert_eq!(view["jfrog_severity"], "Critical");
        assert_eq!(view["cvss3_max_score"], 7.4);
    }
    assert!(!kind_fields(&Default::default(), &ctx, &f, "").contains_key("jfrog_severity"));
}
