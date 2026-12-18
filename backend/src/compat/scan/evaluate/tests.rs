use super::*;
use serde_json::json;

fn issue(id: &str, cve: &str, sev: &str, v3: Option<f64>, comps: &[&str]) -> IssueView {
    IssueView {
        issue_id: id.into(),
        issue_key: cve.into(),
        aliases: vec![format!("GHSA-{id}")],
        provider: "OSV".into(),
        issue_type: "security".into(),
        severity: sev.into(),
        summary: String::new(),
        description: String::new(),
        cvss_v2_vector: None,
        cvss_v2_score: None,
        cvss_v3_vector: None,
        cvss_v3_score: v3,
        cvss_v4_vector: None,
        cwe: vec![],
        published: None,
        created_at: Utc::now(),
        components: comps.iter().map(|s| s.to_string()).collect(),
        fixed_versions: vec![],
    }
}

fn comp(id: &str, licenses: &[&str]) -> ComponentView {
    ComponentView {
        component_id: id.into(),
        short_id: id.into(),
        pkg_type: "npm".into(),
        licenses: licenses.iter().map(|s| s.to_string()).collect(),
        is_root: true,
        path: None,
    }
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

fn crit(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn watch() -> WatchRef {
    WatchRef {
        id: Uuid::new_v4(),
        name: "w1".into(),
        resources: json!([{"type": "repository", "name": "npm-local"}]),
    }
}

fn artifact() -> ArtifactRef {
    ArtifactRef {
        id: Uuid::new_v4(),
        repo_key: "npm-local".into(),
        path: "lodash/-/lodash-4.17.15.tgz".into(),
    }
}

fn run(
    issues: &[IssueView],
    comps: &[ComponentView],
    policies: &[Policy],
    ignore: &[IgnoreRule],
) -> Vec<Violation> {
    let (w, a, risk) = (watch(), artifact(), HashMap::new());
    evaluate(&Input {
        artifact: &a,
        issues,
        components: comps,
        op_risk: &risk,
        watch: &w,
        policies,
        ignore_rules: ignore,
        now: Utc::now(),
    })
}

const LODASH: &str = "npm://lodash:4.17.15";

#[test]
fn min_severity_is_a_floor_and_case_insensitive() {
    let hi = issue("XRAY-1", "CVE-2020-8203", "High", Some(7.4), &[LODASH]);
    let lo = issue("XRAY-2", "CVE-2019-1", "Low", Some(3.0), &[LODASH]);
    assert!(security_matches(
        &crit(json!({"min_severity": "medium"})),
        &hi
    ));
    assert!(!security_matches(
        &crit(json!({"min_severity": "Medium"})),
        &lo
    ));
    assert!(security_matches(
        &crit(json!({"min_severity": "All Severities"})),
        &lo
    ));
    assert!(!security_matches(
        &crit(json!({"min_severity": "bogus"})),
        &hi
    ));
}

#[test]
fn cvss_range_reads_the_v3_score_only() {
    let hi = issue("XRAY-1", "CVE-1", "High", Some(7.4), &[LODASH]);
    let none = issue("XRAY-2", "CVE-2", "High", None, &[LODASH]);
    let c = crit(json!({"cvss_range": {"from": 7, "to": 10}}));
    assert!(security_matches(&c, &hi));
    assert!(!security_matches(&c, &none));
    assert!(!security_matches(
        &crit(json!({"cvss_range": {"from": 7.5, "to": 10}})),
        &hi
    ));
}

#[test]
fn vulnerability_ids_match_issue_cve_or_alias() {
    let i = issue("XRAY-1", "CVE-2020-8203", "High", None, &[LODASH]);
    assert!(security_matches(
        &crit(json!({"vulnerability_ids": ["cve-2020-8203"]})),
        &i
    ));
    assert!(security_matches(
        &crit(json!({"vulnerability_ids": ["XRAY-1"]})),
        &i
    ));
    assert!(security_matches(
        &crit(json!({"vulnerability_ids": ["GHSA-XRAY-1"]})),
        &i
    ));
    assert!(!security_matches(
        &crit(json!({"vulnerability_ids": ["CVE-1999-0001"]})),
        &i
    ));
}

#[test]
fn malicious_and_non_security_issues_match_nothing() {
    let mut i = issue("XRAY-1", "CVE-1", "Critical", Some(9.8), &[LODASH]);
    assert!(!security_matches(
        &crit(json!({"malicious_package": true})),
        &i
    ));
    i.issue_type = "Performance".into();
    assert!(!security_matches(&crit(json!({"min_severity": "Low"})), &i));
}

#[test]
fn fix_version_dependant_needs_a_fix() {
    let mut i = issue("XRAY-1", "CVE-1", "High", None, &[LODASH]);
    let c = crit(json!({"min_severity": "Low", "fix_version_dependant": true}));
    assert!(!security_matches(&c, &i));
    i.fixed_versions = vec!["4.17.19".into()];
    assert!(security_matches(&c, &i));
}

#[test]
fn licence_criteria() {
    let mit = vec!["MIT".to_string()];
    assert_eq!(
        license_violations(&crit(json!({"banned_licenses": ["mit"]})), &mit),
        vec!["MIT"]
    );
    assert!(license_violations(&crit(json!({"banned_licenses": ["GPL-3.0"]})), &mit).is_empty());
    assert!(license_violations(&crit(json!({"allowed_licenses": ["MIT"]})), &mit).is_empty());
    assert_eq!(
        license_violations(&crit(json!({"allowed_licenses": ["Apache-2.0"]})), &mit),
        vec!["MIT"]
    );
    // Unknown: allowed unless `allow_unknown:false`.
    assert!(license_violations(&crit(json!({"banned_licenses": ["MIT"]})), &[]).is_empty());
    assert_eq!(
        license_violations(
            &crit(json!({"banned_licenses": ["MIT"], "allow_unknown": false})),
            &["Unknown".to_string()]
        ),
        vec![UNKNOWN]
    );
    // Multi-licence: permissive passes when one licence is allowed.
    let dual = vec!["MIT".to_string(), "GPL-3.0".to_string()];
    let c = json!({"allowed_licenses": ["MIT"], "multi_license_permissive": true});
    assert!(license_violations(&crit(c), &dual).is_empty());
    assert_eq!(
        license_violations(&crit(json!({"allowed_licenses": ["MIT"]})), &dual),
        vec!["GPL-3.0"]
    );
}

#[test]
fn op_risk_criteria() {
    let r = OpRisk {
        risk: Some("Medium".into()),
        is_eol: Some(false),
        newer_versions: Some(12),
        ..Default::default()
    };
    assert!(op_risk_matches(
        &crit(json!({"op_risk_min_risk": "Low"})),
        &r
    ));
    assert!(op_risk_matches(
        &crit(json!({"op_risk_min_risk": "medium"})),
        &r
    ));
    assert!(!op_risk_matches(
        &crit(json!({"op_risk_min_risk": "High"})),
        &r
    ));
    let or = json!({"op_risk_custom": {"is_eol": true, "newer_versions_greater_than": 10}});
    assert!(op_risk_matches(&crit(or), &r));
    let and = json!({"op_risk_custom": {"use_and_condition": true, "is_eol": true,
        "newer_versions_greater_than": 10}});
    assert!(!op_risk_matches(&crit(and), &r));
    // Absent data never matches.
    let c = json!({"op_risk_custom": {"commits_less_than": 5}});
    assert!(!op_risk_matches(&crit(c), &r));
    assert!(!op_risk_matches(&crit(json!({"op_risk_custom": {}})), &r));
    assert!(!op_risk_matches(&crit(json!({})), &r));
}

#[test]
fn evaluate_security_and_licence_policies() {
    let issues = [
        issue("XRAY-1", "CVE-2020-8203", "High", Some(7.4), &[LODASH]),
        issue("XRAY-2", "CVE-2019-1", "Low", Some(3.0), &[LODASH]),
    ];
    let comps = [comp(LODASH, &["MIT"])];
    let sec = policy(
        "sec",
        "security",
        json!([
            {"name": "late", "priority": 2, "criteria": {"min_severity": "Low"}, "actions": {}},
            {"name": "first", "priority": 1, "criteria": {"min_severity": "High"},
             "actions": {"block_download": {"active": true}, "fail_build": true}},
        ]),
    );
    let lic = policy(
        "lic",
        "license",
        json!([{"name": "r", "priority": 1, "criteria": {"banned_licenses": ["MIT"]},
                "actions": {}}]),
    );
    let got = run(&issues, &comps, &[sec.clone(), lic.clone()], &[]);
    assert_eq!(got.len(), 3);
    let x1 = got.iter().find(|v| v.issue_id == "XRAY-1").unwrap();
    assert_eq!(
        (x1.rule_name.as_str(), x1.severity.as_str()),
        ("first", "High")
    );
    assert!(x1.is_blocking && x1.fail_build);
    let x2 = got.iter().find(|v| v.issue_id == "XRAY-2").unwrap();
    assert_eq!(x2.rule_name, "late");
    assert!(!x2.is_blocking);
    let m = got.iter().find(|v| v.kind == Kind::License).unwrap();
    assert_eq!(
        (m.issue_id.as_str(), m.severity.as_str(), m.policy_id),
        ("MIT", "High", lic.id)
    );
    assert_eq!(m.components, vec![LODASH]);
    assert!(got.iter().all(|v| v.ignore_rule_id.is_none()));
}

#[test]
fn custom_severity_overrides_and_unknown_types_are_skipped() {
    let comps = [comp(LODASH, &["MIT"])];
    let lic = policy(
        "lic",
        "license",
        json!([{"name": "r", "criteria": {"banned_licenses": ["MIT"]},
                "actions": {"custom_severity": "low"}}]),
    );
    let odd = policy("odd", "binary", json!([]));
    let got = run(&[], &comps, &[lic, odd], &[]);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].severity, "Low");
}

#[test]
fn ignore_rules_cover_by_and_across_kinds() {
    let issues = [issue(
        "XRAY-1",
        "CVE-2020-8203",
        "High",
        Some(7.4),
        &[LODASH],
    )];
    let sec = policy(
        "sec",
        "security",
        json!([{"name": "r", "criteria": {"min_severity": "Low"}, "actions": {}}]),
    );
    let rule = |filters: Value| IgnoreRule {
        id: Uuid::new_v4(),
        filters,
        expires_at: None,
    };
    let cases = [
        (
            json!({"cves": ["CVE-2020-8203"], "policies": ["sec"]}),
            true,
        ),
        (
            json!({"cves": ["CVE-2020-8203"], "policies": ["other"]}),
            false,
        ),
        (json!({"vulnerabilities": ["any"]}), true),
        (json!({"vulnerabilities": ["XRAY-9"]}), false),
        (json!({"licenses": ["any"]}), false),
        (json!({"watches": ["w1"]}), true),
        (
            json!({"components": [{"name": "lodash", "version": "4.17.15"}]}),
            true,
        ),
        (json!({"components": [{"name": "npm://lodash"}]}), true),
        (
            json!({"components": [{"name": "lodash", "version": "1.0.0"}]}),
            false,
        ),
        (
            json!({"artifacts": [{"name": "x", "path": "npm-local/lodash/-/"}]}),
            true,
        ),
        (json!({"artifacts": [{"name": "lodash-4.17.15.tgz"}]}), true),
        (
            json!({"artifacts": [{"name": "lodash", "version": "4.17.15", "path": "npm-local/lodash/-/"}]}),
            true,
        ),
        (
            json!({"artifacts": [{"name": "lodash", "version": "4.17.20", "path": "npm-local/lodash/-/"}]}),
            false,
        ),
        (
            json!({"artifacts": [{"name": "y", "path": "other/lodash/-/"}]}),
            false,
        ),
        (json!({"builds": [{"name": "b"}]}), false),
        (json!({"packages": ["lodash"]}), true),
        (json!({"packages": ["express"]}), false),
        (json!({}), false),
    ];
    for (filters, want) in cases {
        let r = rule(filters.clone());
        let got = run(
            &issues,
            &[],
            std::slice::from_ref(&sec),
            std::slice::from_ref(&r),
        );
        assert_eq!(got[0].ignore_rule_id.is_some(), want, "{filters}");
    }
    // An expired rule covers nothing.
    let mut r = rule(json!({"vulnerabilities": ["any"]}));
    r.expires_at = Some(Utc::now() - chrono::Duration::hours(1));
    let got = run(&issues, &[], &[sec], &[r]);
    assert!(got[0].ignore_rule_id.is_none());
}

#[test]
fn component_names_split_scheme_and_version() {
    assert_eq!(name_version(LODASH), ("lodash", "4.17.15"));
    assert_eq!(name_version("gav://org.x:a:1.0"), ("org.x:a", "1.0"));
    assert_eq!(name_version("plain"), ("plain", ""));
    assert_eq!(
        Kind::of_policy("operational_risk"),
        Some(Kind::OperationalRisk)
    );
    assert_eq!(Kind::License.as_str(), "license");
}

#[tokio::test]
async fn stores_and_reevaluates_violations() {
    let Some(db) = crate::testing::try_pool_with(2).await else {
        return;
    };
    let n = Uuid::new_v4().simple().to_string();
    let repo_key = format!("xev-{n}");
    let repo: Uuid = arsenal_store::query_scalar(
        "INSERT INTO repositories (key, name, format, repo_type, storage_backend, storage_path) \
         VALUES ($1, $1, 'npm'::repository_format, 'local', 'filesystem', '/tmp/none') RETURNING id",
    )
    .bind(&repo_key)
    .fetch_one(&db)
    .await
    .unwrap();
    let art: Uuid = arsenal_store::query_scalar(
        "INSERT INTO artifacts (repository_id, path, name, version, size_bytes, checksum_sha256, \
         content_type, storage_key) VALUES ($1, 'p/-/p-1.0.0.tgz', 'p', '1.0.0', 6, $2, \
         'application/octet-stream', 'p') RETURNING id",
    )
    .bind(repo)
    .bind("c".repeat(64))
    .fetch_one(&db)
    .await
    .unwrap();
    let comp_id = format!("npm://xev-{n}:1.0.0");
    arsenal_store::query(
        "INSERT INTO compat_xr_components (artifact_id, component_id, short_id, purl, pkg_type, \
         licenses, is_root) VALUES ($1, $2, $2, $2, 'npm', ARRAY['MIT'], true)",
    )
    .bind(art)
    .bind(&comp_id)
    .execute(&db)
    .await
    .unwrap();
    crate::compat::scan::state::mark_evaluated(&db, art, repo, None)
        .await
        .unwrap();
    let pname = format!("xev-pol-{n}");
    let pid: Uuid = arsenal_store::query_scalar(
        "INSERT INTO compat_xr_policies (name, type, rules, author, created_at, modified_at) \
         VALUES ($1, 'license', $2, 'admin', now(), now()) RETURNING id",
    )
    .bind(&pname)
    .bind(
        json!([{"name": "r", "priority": 1, "criteria": {"banned_licenses": ["MIT"]},
                  "actions": {"block_download": {"active": true}}}]),
    )
    .fetch_one(&db)
    .await
    .unwrap();
    let wid: Uuid = arsenal_store::query_scalar(
        "INSERT INTO compat_xr_watches (name, active, resources) VALUES ($1, true, $2) RETURNING id",
    )
    .bind(format!("xev-w-{n}"))
    .bind(json!([{"type": "repository", "name": repo_key}]))
    .fetch_one(&db)
    .await
    .unwrap();
    arsenal_store::query(
        "INSERT INTO compat_xr_watch_policies (watch_id, policy_id) VALUES ($1, $2)",
    )
    .bind(wid)
    .bind(pid)
    .execute(&db)
    .await
    .unwrap();

    let watches = active_watches(&db).await.unwrap();
    assert_eq!(evaluate_artifact(&db, art, &watches, &[]).await.unwrap(), 1);
    let first: (Uuid, String, bool, DateTime<Utc>) = arsenal_store::query_as(
        "SELECT id, issue_id, is_blocking, created_at FROM compat_xr_violations WHERE artifact_id = $1",
    )
    .bind(art)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((first.1.as_str(), first.2), ("MIT", true));
    // A re-evaluation keeps the row's id and creation time.
    assert_eq!(evaluate_artifact(&db, art, &watches, &[]).await.unwrap(), 1);
    let again: (Uuid, DateTime<Utc>) = arsenal_store::query_as(
        "SELECT id, created_at FROM compat_xr_violations WHERE artifact_id = $1",
    )
    .bind(art)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(again, (first.0, first.3));

    // A change mark is pending until applied; the policy change lifts the
    // violation on the re-evaluation.
    touch(&db).await;
    let mark = pending_change(&db).await.unwrap().expect("pending");
    arsenal_store::query("UPDATE compat_xr_policies SET rules = $2 WHERE id = $1")
        .bind(pid)
        .bind(json!([{"name": "r", "criteria": {"banned_licenses": ["GPL-3.0"]}, "actions": {}}]))
        .execute(&db)
        .await
        .unwrap();
    assert!(reevaluate_all(&db).await.unwrap() >= 1);
    applied(&db, mark).await.unwrap();
    let left: i64 = arsenal_store::query_scalar(
        "SELECT count(*) FROM compat_xr_violations WHERE artifact_id = $1",
    )
    .bind(art)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(left, 0);

    // An unwatched repository yields nothing; cleanup.
    arsenal_store::query("DELETE FROM compat_xr_watches WHERE id = $1")
        .bind(wid)
        .execute(&db)
        .await
        .unwrap();
    arsenal_store::query("DELETE FROM compat_xr_policies WHERE id = $1")
        .bind(pid)
        .execute(&db)
        .await
        .unwrap();
    arsenal_store::query("DELETE FROM repositories WHERE id = $1")
        .bind(repo)
        .execute(&db)
        .await
        .unwrap();
}

#[test]
fn only_op_risk_policies_need_registry_data() {
    let sec = ActiveWatch {
        watch: watch(),
        policies: vec![policy("s", "security", json!([]))],
    };
    let op = ActiveWatch {
        watch: watch(),
        policies: vec![policy("o", "operational_risk", json!([]))],
    };
    assert!(!needs_op_risk(&[&sec]));
    assert!(needs_op_risk(&[&sec, &op]));
    assert!(!needs_op_risk(&[]));
}

#[test]
fn versions_are_whole_tokens_of_the_file_name() {
    for (file, v, want) in [
        ("lodash-4.17.15.tgz", "4.17.15", true),
        ("x-1.0.jar", "1.0", true),
        ("x-1.0", "1.0", true),
        ("u-1.24.1-py2.py3-none-any.whl", "1.24.1", true),
        ("lodash-4.17.150.tgz", "4.17.15", false),
        ("lodash-14.17.15.tgz", "4.17.15", false),
        ("x-1.0.1.jar", "1.0", false),
        ("lodash-4.17.20.tgz", "4.17.15", false),
    ] {
        assert_eq!(names_version(file, v), want, "{file} {v}");
    }
}
