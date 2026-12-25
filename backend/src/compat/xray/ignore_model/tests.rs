use super::*;
use chrono::TimeZone;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 15, 12, 0, 0).unwrap()
}

fn parse(body: Value) -> Result<NewRule, XrayError> {
    parse_rule(body.to_string().as_bytes(), now())
}

fn err_of(body: Value) -> (StatusCode, String) {
    let e = parse(body).expect_err("refused");
    (e.status, e.message)
}

#[test]
fn a_licence_rule_is_stored_as_given() {
    let r = parse(json!({"notes":"n","ignore_filters":{"licenses":["GPL-3.0"]}})).unwrap();
    assert_eq!(r.filters, json!({"licenses":["GPL-3.0"]}));
    assert_eq!((r.expires_at, r.expires_raw), (None, None));
    assert_eq!(r.notes, "n");
}

#[test]
fn any_vulnerability_adds_any_cve() {
    let r = parse(
        json!({"notes":"n","ignore_filters":{"vulnerabilities":["any"],
        "components":[{"name":"npm://lodash","version":"4.17.15"}]}}),
    )
    .unwrap();
    assert_eq!(
        r.filters,
        json!({"vulnerabilities":["any"],"cves":["any"],
               "components":[{"name":"npm://lodash","version":"4.17.15"}]})
    );
    let r = parse(
        json!({"notes":"n","ignore_filters":{"vulnerabilities":["any"],"packages":["lodash"]}}),
    )
    .unwrap();
    assert_eq!(
        r.filters,
        json!({"vulnerabilities":["any"],"cves":["any"],"packages":["lodash"]})
    );
}

#[test]
fn release_bundles_v2_get_the_prefix_and_artifact_paths_their_folder() {
    let r = parse(json!({"notes":"n","ignore_filters":{"vulnerabilities":["any"],
        "release_bundles_v2":[{"name":"rb","version":"1"},{"name":"releaseBundleV2://x","version":"2"}]}}))
    .unwrap();
    assert_eq!(
        r.filters["release_bundles_v2"],
        json!([{"name":"releaseBundleV2://rb","version":"1"},{"name":"releaseBundleV2://x","version":"2"}])
    );
    assert_eq!(folder_of("r/lodash/-/lodash-4.17.15.tgz"), "r/lodash/-/");
    assert_eq!(folder_of("xp-repo/lodash/"), "xp-repo/lodash/");
    assert_eq!(folder_of("file"), "file");
    let r = parse(json!({"notes":"n","ignore_filters":{"cves":["CVE-1"],
        "artifacts":[{"name":"lodash","version":"1","path":"xp-repo/lodash/"}]}}))
    .unwrap();
    assert_eq!(r.filters["artifacts"][0]["path"], "xp-repo/lodash/");
}

#[test]
fn validation_failures() {
    let bad = (StatusCode::BAD_REQUEST, VALIDATION.to_string());
    for body in [
        json!({"notes":"x"}),
        json!({"notes":"x","ignore_filters":{}}),
        json!({"notes":"x","ignore_filters":{"cves":[]}}),
        json!({"ignore_filters":{"cves":["CVE-1"],"components":[{"name":"x"}]}}),
        json!({"notes":"  ","ignore_filters":{"cves":["CVE-1"],"components":[{"name":"x"}]}}),
        json!({"notes":"x","expires_at":"2020-01-01T00:00:00Z",
               "ignore_filters":{"cves":["CVE-1"],"components":[{"name":"x"}]}}),
        json!({"notes":"x","ignore_filters":{"vulnerabilities":["any"],
               "components":[{"name":"l","version":"1","path":"a/b"}]}}),
        json!({"notes":"x","ignore_filters":{"vulnerabilities":["any"],"watches":["w"]}}),
        json!({"notes":"x","ignore_filters":{"cves":["CVE-1"],"watches":["w"]}}),
    ] {
        assert_eq!(err_of(body.clone()), bad, "{body}");
    }
    // A licence objective scoped by a watch is fine, and so is a security
    // objective with a second scope.
    parse(json!({"notes":"x","ignore_filters":{"licenses":["MIT"],"watches":["w"]}})).unwrap();
    parse(
        json!({"notes":"x","ignore_filters":{"cves":["CVE-1"],"watches":["w"],"policies":["p"]}}),
    )
    .unwrap();
}

#[test]
fn parse_failures() {
    let bad = (StatusCode::BAD_REQUEST, PARSE.to_string());
    for body in [
        json!({"notes":"x","ignore_filters":{"vulnerabilities":["any"],"release_bundles":[{"name":"rb","version":"1"}]}}),
        json!({"notes":"x","ignore_filters":{"vulnerabilities":["any"],"release_bundles":["rb"]}}),
        json!({"notes":"x","ignore_filters":{"vulnerabilities":["any"],"docker_layers":["sha256:abc"]}}),
        json!({"notes":"x","ignore_filters":{"vulnerabilities":["any"],"docker_layers":[{"sha256":"abc"}]}}),
        json!({"notes":"x","ignore_filters":{"suspicious_checksum":true,"components":[{"name":"x"}]}}),
        json!({"notes":"x","ignore_filters":{"vulnerabilities":["any"],"git_repositories":[{"name":"g"}]}}),
        json!({"notes":"x","ignore_filters":{"vulnerabilities":["any"],"packages":[{"name":"lodash"}]}}),
        json!({"notes":"x","ignore_filters":{"components":["lodash"]}}),
        json!({"notes":"x","ignore_filters":{"cves":"CVE-1"}}),
        json!({"notes":"x","ignore_filters":[]}),
        json!({"notes":1,"ignore_filters":{"cves":["CVE-1"]}}),
        json!({"notes":"x","expires_at":"tomorrow","ignore_filters":{"licenses":["MIT"]}}),
        json!([]),
    ] {
        assert_eq!(err_of(body.clone()), bad, "{body}");
    }
    assert_eq!(parse_rule(b"{not json", now()).unwrap_err().message, PARSE);
}

#[test]
fn projects_and_expiry_are_kept() {
    let r = parse(json!({"notes":"x","expires_at":"2099-01-01T00:00:00Z",
        "ignore_filters":{"cves":["CVE-1"],"projects":["p1"],"unknown":["dropped"]}}))
    .unwrap();
    assert_eq!(r.projects, vec!["p1".to_string()]);
    assert_eq!(r.expires_raw.as_deref(), Some("2099-01-01T00:00:00Z"));
    assert_eq!(r.filters, json!({"cves":["CVE-1"],"projects":["p1"]}));
}

fn stored(id: u128, filters: Value, created: i64) -> StoredRule {
    StoredRule {
        id: Uuid::from_u128(id),
        author: "admin".into(),
        notes: "n".into(),
        filters,
        expires_at: None,
        expires_raw: None,
        created_at: now() + chrono::Duration::seconds(created),
        deleted_by: None,
        deleted_at: None,
    }
}

#[test]
fn the_document_carries_expiry_and_deletion_only_when_set() {
    let mut r = stored(1, json!({"licenses":["MIT"]}), 0);
    let d = r.doc(now());
    assert_eq!(d["is_expired"], false);
    assert_eq!(d["created"], "2026-12-15T12:00:00Z");
    for k in [
        "expires_at",
        "deleted_by",
        "deleted_at",
        "automatic_info",
        "project_key",
    ] {
        assert!(d.get(k).is_none(), "{k}");
    }
    r.expires_at = Some(now() - chrono::Duration::seconds(1));
    r.expires_raw = Some("raw".into());
    r.deleted_by = Some("admin".into());
    r.deleted_at = Some(now());
    let d = r.doc(now());
    assert_eq!(
        (&d["is_expired"], &d["expires_at"], &d["deleted_by"]),
        (&json!(true), &json!("raw"), &json!("admin"))
    );
    assert_eq!(d["ignore_filters"], json!({"licenses":["MIT"]}));
    assert_eq!(
        created_info(Uuid::from_u128(1)),
        "Successfully added Ignore rule with id: 00000000-0000-0000-0000-000000000001"
    );
}

fn query(pairs: &[(&str, &str)]) -> Result<ListQuery, XrayError> {
    parse_list_query(
        &pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

#[test]
fn the_list_query_rejects_unknown_parameters() {
    for q in [
        vec![("watch_name", "x")],
        vec![("page_num", "0")],
        vec![("num_of_rows", "x")],
        vec![("expires_before", "never")],
    ] {
        assert_eq!(query(&q).unwrap_err().message, FILTER_PARAMS, "{q:?}");
    }
    let q = query(&[
        ("cve", "CVE-1"),
        ("num_of_rows", "100"),
        ("direction", "asc"),
    ])
    .unwrap();
    assert_eq!((q.num_of_rows, q.descending), (100, false));
}

#[test]
fn list_filters_sort_and_page() {
    let rules = vec![
        stored(
            1,
            json!({"cves":["CVE-1"],"components":[{"name":"npm://lodash","version":"1"}]}),
            0,
        ),
        stored(
            2,
            json!({"cves":["CVE-2"],"watches":["w"],"policies":["p"]}),
            5,
        ),
        stored(3, json!({"licenses":["MIT"],"watches":["w"]}), 10),
    ];
    let keep = |pairs: &[(&str, &str)]| -> Vec<u128> {
        let q = query(pairs).unwrap();
        rules
            .iter()
            .filter(|r| list_keep(r, &q))
            .map(|r| r.id.as_u128())
            .collect()
    };
    assert_eq!(keep(&[("cve", "cve-1")]), vec![1]);
    assert_eq!(keep(&[("watch", "w")]), vec![2, 3]);
    assert_eq!(keep(&[("watch", "w"), ("policy", "p")]), vec![2]);
    assert_eq!(keep(&[("component_name", "lodash")]), vec![1]);
    assert_eq!(
        keep(&[("expires_before", "2099-01-01T00:00:00Z")]),
        Vec::<u128>::new()
    );
    let mut all = rules.clone();
    let q = query(&[("num_of_rows", "2")]).unwrap();
    sort(&mut all, &q);
    let ids: Vec<u128> = page(&all, &q).iter().map(|r| r.id.as_u128()).collect();
    assert_eq!(ids, vec![3, 2]);
    let q = query(&[("num_of_rows", "2"), ("page_num", "2")]).unwrap();
    assert_eq!(page(&all, &q).len(), 1);
}
