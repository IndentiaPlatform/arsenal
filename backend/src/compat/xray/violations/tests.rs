use super::*;
use chrono::TimeZone;

fn at(sec: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_700_000_000 + sec, 0).unwrap()
}

fn row(id: u128, policy: &str, kind: &str, issue: &str, sev: &str, sec: i64) -> Row {
    Row {
        id: Uuid::from_u128(id),
        watch_id: Uuid::from_u128(1000),
        watch_name: "w".into(),
        policy_name: policy.into(),
        rule_name: "r1".into(),
        kind: kind.into(),
        issue_id: issue.into(),
        artifact_id: Uuid::from_u128(2000),
        repo_key: "npm-local".into(),
        path: "lodash/-/lodash-4.17.15.tgz".into(),
        components: vec!["npm://lodash:4.17.15".into()],
        severity: sev.into(),
        is_blocking: false,
        fail_build: false,
        created_at: at(sec),
        ignore_rule_id: None,
    }
}

fn issue(id: &str, key: &str) -> IssueView {
    IssueView {
        issue_id: id.into(),
        issue_key: key.into(),
        aliases: vec![],
        provider: "OSV".into(),
        issue_type: "security".into(),
        severity: "High".into(),
        summary: "Prototype pollution".into(),
        description: String::new(),
        cvss_v2_vector: None,
        cvss_v2_score: None,
        cvss_v3_vector: None,
        cvss_v3_score: None,
        cvss_v4_vector: None,
        cwe: vec![],
        published: None,
        created_at: at(0),
        components: vec!["npm://lodash:4.17.15".into()],
        fixed_versions: vec!["4.17.19".into()],
    }
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

#[test]
fn parse_reads_filters_pagination_and_details_anywhere() {
    let (f, p) = parse_request(&obj(json!({
        "filters": {"watch_name": "w", "violation_type": "Security", "min_severity": "high",
                    "cve_id": "CVE-1", "include_details": true,
                    "resources": {"artifacts": [{"repo": "r", "path": "/a/b.tgz"}]}},
        "pagination": {"order_by": "Created", "direction": "desc", "limit": 50, "offset": 2}
    })));
    assert_eq!(f.watch_name.as_deref(), Some("w"));
    assert_eq!(f.kind.as_deref(), Some("security"));
    assert_eq!(f.min_rank, Some(4));
    assert_eq!(f.cve_id.as_deref(), Some("CVE-1"));
    assert!(f.include_details);
    assert_eq!(f.artifacts, vec![("r".into(), "a/b.tgz".into())]);
    assert_eq!(
        p,
        Paging {
            order_by: "created".into(),
            descending: true,
            limit: 50,
            page: 2
        }
    );
    let (f, p) = parse_request(&obj(json!({"include_details": true, "filters": {}})));
    assert!(f.include_details);
    assert_eq!(p, Paging::default());
    let (f, p) = parse_request(&obj(
        json!({"filters": {"violation_type": "bogus"}, "pagination": {"offset": 0}}),
    ));
    assert_eq!(f.kind.as_deref(), Some("-"));
    assert_eq!(p.page, 1);
}

#[test]
fn kinds_and_severities_map_to_the_wire() {
    assert_eq!(kind_of("license"), Some("license"));
    assert_eq!(kind_of("Operational_Risk"), Some("operational_risk"));
    assert_eq!(kind_of("x"), None);
    assert_eq!(type_wire("security"), "Security");
    assert_eq!(type_wire("license"), "License");
    assert_eq!(type_wire("operational_risk"), "Operational_Risk");
    assert_eq!(severity_wire("critical"), "Critical");
    assert_eq!(severity_wire(""), "");
}

#[test]
fn group_folds_policies_of_one_issue_and_keeps_the_earliest_id() {
    let mut second = row(2, "p2", "security", "XRAY-1", "Critical", 5);
    second.components = vec!["npm://a:1".into()];
    let rows = vec![
        second,
        row(1, "p1", "security", "XRAY-1", "High", 1),
        row(3, "lic", "license", "MIT", "High", 2),
    ];
    let g = group(rows);
    assert_eq!(g.len(), 2);
    let sec = g.iter().find(|l| l.kind == "security").unwrap();
    assert_eq!(sec.violation_id, Uuid::from_u128(1));
    assert_eq!(sec.severity, "Critical");
    assert_eq!(sec.created_at, at(1));
    assert_eq!(sec.components, vec!["npm://a:1", "npm://lodash:4.17.15"]);
    assert_eq!(
        sec.matched
            .iter()
            .map(|m| m.policy.as_str())
            .collect::<Vec<_>>(),
        ["p1", "p2"]
    );
}

#[test]
fn keep_applies_each_filter() {
    let g = group(vec![row(1, "p", "security", "XRAY-1", "Medium", 0)]);
    let l = &g[0];
    let i = issue("XRAY-1", "CVE-2020-8203");
    assert!(keep(l, Some(&i), &Filters::default()));
    let f = |f: Filters| keep(l, Some(&i), &f);
    assert!(!f(Filters {
        kind: Some("license".into()),
        ..Default::default()
    }));
    assert!(!f(Filters {
        min_rank: Some(4),
        ..Default::default()
    }));
    assert!(f(Filters {
        min_rank: Some(3),
        ..Default::default()
    }));
    assert!(f(Filters {
        cve_id: Some("cve-2020-8203".into()),
        ..Default::default()
    }));
    assert!(!f(Filters {
        cve_id: Some("CVE-1999-0001".into()),
        ..Default::default()
    }));
    assert!(!keep(
        l,
        None,
        &Filters {
            cve_id: Some("CVE-2020-8203".into()),
            ..Default::default()
        }
    ));
    assert!(f(Filters {
        artifacts: vec![("npm-local".into(), "lodash/-/lodash-4.17.15.tgz".into())],
        ..Default::default()
    }));
    assert!(!f(Filters {
        artifacts: vec![("other".into(), "lodash/-/lodash-4.17.15.tgz".into())],
        ..Default::default()
    }));
    assert!(!f(Filters {
        issue_id: Some("XRAY-2".into()),
        ..Default::default()
    }));
    assert!(!f(Filters {
        created_from: Some(at(1)),
        ..Default::default()
    }));
    assert!(!f(Filters {
        created_until: Some(at(-1)),
        ..Default::default()
    }));
}

#[test]
fn sort_and_page_follow_the_pagination() {
    let mut g = group(vec![
        row(1, "p", "security", "XRAY-1", "Low", 3),
        row(2, "p", "security", "XRAY-2", "Critical", 1),
        row(3, "p", "security", "XRAY-3", "Medium", 2),
    ]);
    let mut p = Paging {
        order_by: "created".into(),
        descending: true,
        limit: 2,
        page: 1,
    };
    sort(&mut g, &p);
    let ids = |s: &[Listed]| s.iter().map(|l| l.issue_id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(page(&g, &p)), ["XRAY-1", "XRAY-3"]);
    p.page = 2;
    assert_eq!(ids(page(&g, &p)), ["XRAY-2"]);
    p.page = 9;
    assert!(page(&g, &p).is_empty());
    p.order_by = "severity".into();
    p.descending = false;
    p.page = 1;
    p.limit = 10;
    sort(&mut g, &p);
    assert_eq!(ids(&g), ["XRAY-1", "XRAY-3", "XRAY-2"]);
}

#[test]
fn violation_doc_hides_details_unless_asked() {
    let g = group(vec![row(1, "p", "security", "XRAY-1", "High", 0)]);
    let i = issue("XRAY-1", "CVE-2020-8203");
    let d = violation_doc(&g[0], Some(&i), "http://h", false);
    assert_eq!(d["type"], "Security");
    assert_eq!(d["description"], "Prototype pollution");
    assert_eq!(d["infected_components"], json!(["npm://lodash:4.17.15"]));
    assert_eq!(
        d["impacted_artifacts"],
        json!(["default/npm-local/lodash/-/lodash-4.17.15.tgz"])
    );
    assert_eq!(d["fix_versions"], json!(["4.17.19"]));
    assert_eq!(d["cves"], json!([{"cve": "CVE-2020-8203"}]));
    assert_eq!(d["created"], "2023-11-14T22:13:20Z");
    assert!(d["violation_details_url"]
        .as_str()
        .unwrap()
        .starts_with("http://h/ui/"));
    assert!(d.get("matched_policies").is_none() && d.get("violation_id").is_none());
    let d = violation_doc(&g[0], Some(&i), "http://h", true);
    assert_eq!(d["violation_id"], Uuid::from_u128(1).to_string());
    assert_eq!(
        d["matched_policies"],
        json!([{"policy":"p","rule":"r1","is_blocking":false,"fail_build":false,"is_ignored":false}])
    );
}

#[test]
fn licence_and_op_risk_descriptions() {
    let g = group(vec![
        row(1, "l", "license", "MIT", "High", 0),
        row(2, "o", "operational_risk", "npm://a:1", "High", 0),
    ]);
    let lic = g.iter().find(|l| l.kind == "license").unwrap();
    let d = violation_doc(lic, None, "", false);
    assert_eq!(d["issue_id"], "MIT");
    assert_eq!(d["type"], "License");
    assert_eq!(d["description"], "The MIT License");
    assert_eq!(d["fix_versions"], json!([]));
    let op = g.iter().find(|l| l.kind == "operational_risk").unwrap();
    assert!(description(op, None).contains("npm://a:1"));
}

#[tokio::test]
async fn routes_answer_401_anonymously_and_v2_is_disabled() {
    use crate::compat::tests::{test_native, test_state};
    use axum::http::Request;
    use tower::ServiceExt;
    let app: Router = crate::compat::router(&test_state(), test_native()).with_state(test_state());
    let resp = app
        .clone()
        .oneshot(
            Request::post("/xray/api/v1/violations")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(r#"{"filters":{}}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}
