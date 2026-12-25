use super::*;
use crate::compat::tests::{test_native, test_state};
use axum::body::Body;
use axum::http::{Method, Request};
use chrono::{DateTime, TimeZone};
use tower::ServiceExt;

fn at() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 15, 12, 0, 0).unwrap()
}

fn viol_row(id: u128, watch: &str, policy: &str, rule: Option<u128>) -> Row {
    Row {
        id: Uuid::from_u128(id),
        watch_id: Uuid::from_u128(1000),
        watch_name: watch.into(),
        policy_name: policy.into(),
        rule_name: "r1".into(),
        kind: "security".into(),
        issue_id: "XRAY-1".into(),
        artifact_id: Uuid::from_u128(2000),
        repo_key: "npm-local".into(),
        path: "lodash/-/lodash-4.17.15.tgz".into(),
        components: vec!["npm://lodash:4.17.15".into()],
        severity: "high".into(),
        is_blocking: true,
        fail_build: false,
        created_at: at(),
        ignore_rule_id: rule.map(Uuid::from_u128),
    }
}

fn rule(id: u128, filters: Value) -> StoredRule {
    StoredRule {
        id: Uuid::from_u128(id),
        author: "admin".into(),
        notes: "n".into(),
        filters,
        expires_at: None,
        expires_raw: None,
        created_at: at(),
        deleted_by: None,
        deleted_at: None,
    }
}

fn sel(v: Value) -> Vec<(String, Vec<String>)> {
    selectors(v.as_object().unwrap())
}

#[test]
fn selectors_read_strings_and_object_names() {
    assert_eq!(
        sel(json!({"watches":["w"],"components":[{"name":"npm://lodash"}],"x":"skip","y":[]})),
        vec![
            ("components".to_string(), vec!["npm://lodash".to_string()]),
            ("watches".to_string(), vec!["w".to_string()]),
        ]
    );
}

#[test]
fn rules_are_selected_by_their_filters_or_their_violations() {
    let r = viol_row(1, "w1", "p1", Some(9));
    let rows = [(&r, None)];
    let by_policy = rule(9, json!({"cves":["CVE-2020-8203"],"policies":["p1"]}));
    // The rule names no watch, but its violation is on w1.
    assert!(rule_selected(
        &by_policy,
        &rows,
        &sel(json!({"watches":["w1"]}))
    ));
    assert!(!rule_selected(
        &by_policy,
        &rows,
        &sel(json!({"watches":["w2"]}))
    ));
    // Its own filter hits even without a violation.
    assert!(rule_selected(
        &by_policy,
        &[],
        &sel(json!({"policies":["p1"]}))
    ));
    // AND across kinds.
    assert!(!rule_selected(
        &by_policy,
        &rows,
        &sel(json!({"watches":["w1"],"policies":["p2"]}))
    ));
    assert!(rule_selected(
        &by_policy,
        &rows,
        &sel(json!({"watches":["w1"],"components":["lodash"],"artifacts":["npm-local/lodash/"]}))
    ));
    // No selector selects every rule.
    assert!(rule_selected(&by_policy, &[], &[]));
}

#[test]
fn row_hits_each_kind() {
    let r = viol_row(1, "w1", "p1", Some(9));
    let v = |s: &str| vec![s.to_string()];
    assert!(row_hits("vulnerabilities", &v("xray-1"), &r, None));
    assert!(!row_hits("licenses", &v("XRAY-1"), &r, None));
    assert!(row_hits("packages", &v("lodash"), &r, None));
    assert!(row_hits("artifacts", &v("lodash-4.17.15.tgz"), &r, None));
    assert!(!row_hits("cves", &v("CVE-1"), &r, None));
    assert!(!row_hits("builds", &v("b"), &r, None));
}

#[test]
fn ignored_rows_name_their_rule() {
    let list = group(vec![viol_row(1, "w1", "p1", Some(9))]);
    let r = rule(9, json!({"licenses":["MIT"]}));
    let d = ignored_doc(&list[0], None, Some(&r), "http://h");
    assert_eq!(d["violation_id"], Uuid::from_u128(1).to_string());
    assert_eq!(d["watch_name"], "w1");
    assert_eq!(d["type"], "Security");
    assert_eq!(d["issue_id"], "XRAY-1");
    assert_eq!(d["matched_policies"][0]["is_ignored"], true);
    assert_eq!(
        d["ignore_rule_details"],
        json!({"id": Uuid::from_u128(9).to_string(), "author":"admin",
               "created":"2026-12-15T12:00:00Z","notes":"n"})
    );
    assert_eq!(
        ignored_doc(&list[0], None, None, "http://h")["ignore_rule_details"],
        json!({})
    );
}

#[test]
fn paging_and_bulk_ids() {
    let q = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    assert_eq!(limit_offset(&q(&[])).unwrap(), (DEFAULT_LIMIT, 0));
    assert_eq!(
        limit_offset(&q(&[("limit", "5"), ("offset", "2")])).unwrap(),
        (5, 2)
    );
    assert_eq!(
        limit_offset(&q(&[("limit", "x")])).unwrap_err().message,
        INVALID_PARAM
    );
    let id = Uuid::from_u128(7);
    let body = json!({"ids":[id.to_string(), "nope", 3]});
    assert_eq!(bulk_ids(body.as_object().unwrap()), vec![id]);
}

#[tokio::test]
async fn the_routes_sit_behind_admin_credentials() {
    let app = crate::compat::router(&test_state(), test_native()).with_state(test_state());
    for (m, p) in [
        (Method::GET, "/xray/api/v1/ignore_rules"),
        (Method::POST, "/xray/api/v1/ignore_rules"),
        (Method::GET, "/xray/api/v1/ignore_rules/x"),
        (Method::DELETE, "/xray/api/v1/ignore_rules/x"),
        (Method::POST, "/xray/api/v1/ignore_rules/delete"),
        (Method::POST, "/xray/api/v1/violations/ignore"),
        (Method::POST, "/xray/api/v1/violations/restore"),
        (Method::POST, "/xray/api/v1/violations/ignored"),
        (Method::GET, "/xray/api/v1/violations/ignored/w"),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(m.clone())
                    .uri(p)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{m} {p}");
    }
}
