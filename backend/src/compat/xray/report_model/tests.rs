use super::*;
use chrono::TimeZone;

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}

fn err_text(e: XrayError) -> (StatusCode, String) {
    (e.status, e.message)
}

fn repo_req(extra: Value) -> Map<String, Value> {
    let mut m = obj(json!({"name":"r1","resources":{"repositories":[{"name":"npm-local"}]}}));
    for (k, v) in obj(extra) {
        m.insert(k, v);
    }
    m
}

#[test]
fn kinds_round_trip_their_segments() {
    for k in Kind::ALL {
        assert_eq!(Kind::from_segment(k.segment()), Some(k));
    }
    assert_eq!(Kind::from_segment("abort"), None);
    assert_eq!(Kind::Violations.report_type(), "violation");
    assert_eq!(Kind::OperationalRisks.report_type(), "operational_risk");
}

#[test]
fn names_are_checked_first_after_notify() {
    for n in ["bad name!", ""] {
        let e = validate(
            Kind::Vulnerabilities,
            obj(json!({"name":n,"resources":{"repositories":[{"name":"x"}]}})),
        )
        .unwrap_err();
        assert_eq!(
            err_text(e),
            (
                StatusCode::BAD_REQUEST,
                format!("Request payload is invalid as report name {n} is invalid, only alphanumeric characters, hyphens, underscores and dots are allowed")
            )
        );
    }
    let e = validate(Kind::Vulnerabilities, repo_req(json!({"notify":"x"}))).unwrap_err();
    assert_eq!(
        err_text(e),
        (StatusCode::BAD_REQUEST, "Failed to parse request".into())
    );
    assert!(valid_name("a-b_c.1"));
}

#[test]
fn resources_must_name_exactly_one_kind() {
    let e = validate(Kind::Violations, obj(json!({"name":"x","filters":{}}))).unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as resources cannot be empty"
    );
    let e = validate(
        Kind::Vulnerabilities,
        obj(json!({"name":"x","resources":{"repositories":[]}})),
    )
    .unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as resources cannot be empty"
    );
    let e = validate(
        Kind::Vulnerabilities,
        obj(json!({"name":"x","resources":{"builds":{"names":["b"]},"release_bundles_v2":{"names":["b"]}}})),
    )
    .unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as only one resource per report is allowed"
    );
}

#[test]
fn build_scopes_take_names_xor_patterns_and_normalise_items() {
    let e = validate(
        Kind::Vulnerabilities,
        obj(json!({"name":"x","resources":{"builds":{"names":["b"],"include_patterns":["x*"]}}})),
    )
    .unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as cannot use build name and patterns, must to choose only one"
    );
    let e = validate(
        Kind::Vulnerabilities,
        obj(json!({"name":"x","resources":{"builds":{"builds_with_repos":[{"build":"b","repo":"r"}]}}})),
    )
    .unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as num of last version must be higher than 1"
    );
    let ok = validate(
        Kind::Vulnerabilities,
        obj(json!({"name":"x","resources":{"builds":{"builds_with_repos":[{"name":"b","repo":"r","versions":["1"]}],"number_of_latest_versions":2}}})),
    )
    .unwrap();
    assert_eq!(
        ok["resources"]["builds"]["builds_with_repos"],
        json!([{"build":"","repo":"r","project":""}])
    );
    let req = obj(
        json!({"resources":{"builds":{"builds_with_repos":[{"build":"b","versions":["1","2"]},{"build":"c"}]}}}),
    );
    assert_eq!(
        listed_versions(&req),
        vec![("b".to_string(), vec!["1".to_string(), "2".to_string()])]
    );
    assert_eq!(
        err_text(versions_not_found("b", &["1".into()])),
        (
            StatusCode::NOT_FOUND,
            "Version(s) 1 not found for build b in repo builds".into()
        )
    );
}

#[test]
fn project_scopes_need_keys_or_patterns() {
    let e = validate(
        Kind::Vulnerabilities,
        obj(json!({"name":"x","resources":{"projects":{"number_of_latest_versions":1}}})),
    )
    .unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as must fill project keys or key patterns"
    );
    assert!(validate(
        Kind::Vulnerabilities,
        obj(json!({"name":"x","resources":{"projects":{"include_key_patterns":["*"],"number_of_latest_versions":1}}})),
    )
    .is_ok());
}

#[test]
fn violation_filters_are_validated() {
    let e = validate(
        Kind::Violations,
        repo_req(json!({"filters":{"type":"bogus"}})),
    )
    .unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as type bogus is invalid"
    );
    let e = validate(
        Kind::Violations,
        repo_req(json!({"filters":{"type":"security","violation_status":"All"}})),
    )
    .unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as violation_status is invalid, options are active/ignored"
    );
    for s in ["active", "ignored"] {
        assert!(validate(
            Kind::Violations,
            repo_req(json!({"filters":{"violation_status":s}}))
        )
        .is_ok());
    }
    // Other kinds do not read `type`.
    assert!(validate(
        Kind::Vulnerabilities,
        repo_req(json!({"filters":{"type":"bogus"}}))
    )
    .is_ok());
}

#[test]
fn cve_search_needs_resources_then_a_cve() {
    let e = validate(
        Kind::CveSearch,
        obj(json!({"name":"x","cve":"CVE-2020-8203"})),
    )
    .unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as resources cannot be empty"
    );
    let e = validate(Kind::CveSearch, repo_req(json!({"cve":"CVE-XX"}))).unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as cve ID does not match required pattern"
    );
    assert!(validate(Kind::CveSearch, repo_req(json!({"cve":"CVE-2020-8203"}))).is_ok());
    assert!(valid_cve("CVE-2021-123456"));
    assert!(!valid_cve("CVE-21-1234"));
    assert!(!valid_cve("CVE-2021-12a4"));
}

#[test]
fn schedules_firing_twice_a_day_are_refused() {
    let from = Utc.with_ymd_and_hms(2026, 12, 16, 10, 0, 0).unwrap();
    let e = schedule_check("0 * * * *", from).unwrap_err();
    assert_eq!(
        err_text(e).1,
        "Request payload is invalid as schedule 0 * * * * runs more than once in a 24-hour period"
    );
    assert!(schedule_check("0 3 * * *", from).is_ok());
    assert!(schedule_check("0 0 * * 1", from).is_ok());
    assert!(schedule_check("0 1,23 * * *", from).is_err());
    assert_eq!(
        err_text(schedule_check("nope", from).unwrap_err()).1,
        "Request payload is invalid as schedule nope is invalid"
    );
    let r = validate(
        Kind::Violations,
        repo_req(json!({"cron_schedule":"0 3 * * *","cron_schedule_timezone":"Europe/Amsterdam"})),
    )
    .unwrap();
    assert_eq!(r["cron_schedule_timezone"], "Europe/Amsterdam");
}

fn report(status: &str) -> Report {
    Report {
        id: 7,
        kind: Kind::Vulnerabilities,
        name: "r".into(),
        request: json!({"name":"r","resources":{"repositories":[{"name":"x"}]},"cron_schedule":"0 0 * * *","notify":{"emails":["a@b"]}}),
        status: status.into(),
        total_artifacts: 4,
        processed_artifacts: 1,
        number_of_rows: 0,
        author: "admin".into(),
        aborting_user: Some("admin".into()),
        error: Some("boom".into()),
        start_time: Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap(),
        end_time: None,
    }
}

#[test]
fn details_carry_the_metadata_and_state_extras() {
    let d = details_doc(&report("running"));
    assert_eq!(d["progress"], 25);
    assert_eq!(d["report_type"], "vulnerability");
    assert_eq!(d["start_time"], "2026-01-02T03:04:05Z");
    assert_eq!(d["end_time"], "");
    assert_eq!(d["cron_schedule"], "0 0 * * *");
    assert_eq!(d["pdf_export_limit"], PDF_EXPORT_LIMIT);
    assert!(d.get("aborting_user").is_none() && d.get("error").is_none());
    assert_eq!(details_doc(&report("completed"))["progress"], 100);
    assert_eq!(details_doc(&report("aborted"))["aborting_user"], "admin");
    assert_eq!(details_doc(&report("failed"))["error"], "boom");
    let mut cve = report("pending");
    cve.kind = Kind::CveSearch;
    cve.total_artifacts = 0;
    assert_eq!(details_doc(&cve)["progress"], 0);
    assert_eq!(details_doc(&cve)["cve"], "");
}

#[test]
fn spec_echoes_the_request_with_notify_reduced() {
    let s = spec_doc(&report("completed").request);
    assert_eq!(s["notify"], json!({"emails":["a@b"]}));
    assert_eq!(s["api_version"], 2);
    assert_eq!(s["applicability_enabled"], false);
    assert!(s.get("cron_schedule_timezone").is_none());
    let s = spec_doc(&json!({"name":"x","notify":{}}));
    assert_eq!(s["notify"], json!({"emails":null}));
}

#[test]
fn reports_sort_by_field_and_direction() {
    let mut v = vec![
        json!({"id":1,"name":"b"}),
        json!({"id":2,"name":"a"}),
        json!({"id":3,"name":"c"}),
    ];
    sort_reports(&mut v, "name", false);
    assert_eq!(
        v.iter()
            .map(|e| e["id"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [2, 1, 3]
    );
    sort_reports(&mut v, "bogus", true);
    assert_eq!(
        v.iter()
            .map(|e| e["id"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [3, 2, 1]
    );
}

fn issue() -> IssueView {
    IssueView {
        issue_id: "XRAY-100001".into(),
        issue_key: "CVE-2020-8203".into(),
        aliases: vec!["GHSA-p6mc-m468-83gw".into()],
        provider: "OSV".into(),
        issue_type: "security".into(),
        severity: "High".into(),
        summary: "Prototype Pollution".into(),
        description: "d".into(),
        cvss_v2_vector: None,
        cvss_v2_score: None,
        cvss_v3_vector: Some("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H".into()),
        cvss_v3_score: Some(7.4),
        cvss_v4_vector: None,
        cwe: vec!["CWE-770".into()],
        published: None,
        created_at: Utc::now(),
        components: vec!["npm://lodash:4.17.15".into()],
        fixed_versions: vec!["4.17.19".into()],
    }
}

fn comps() -> Vec<ComponentView> {
    vec![ComponentView {
        component_id: "npm://lodash:4.17.15".into(),
        short_id: "lodash:4.17.15".into(),
        pkg_type: "Npm".into(),
        licenses: vec!["MIT".into(), "CC0-1.0".into()],
        is_root: true,
        path: None,
    }]
}

fn ctx() -> ArtifactCtx {
    ArtifactCtx {
        repo_key: "npm-local".into(),
        path: "lodash/-/lodash-4.17.15.tgz".into(),
        scanned_at: Some(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap()),
        project_keys: vec![],
    }
}

#[test]
fn vulnerability_rows_locate_and_score_the_finding() {
    let rows = vuln_rows(&ctx(), &[issue()], &comps());
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!(r["vulnerable_component"], "npm://lodash:4.17.15");
    assert_eq!(r["impacted_artifact"], "npm://lodash:4.17.15");
    assert_eq!(r["path"], "npm-local/lodash/-/lodash-4.17.15.tgz");
    assert_eq!(r["package_type"], "npm");
    assert_eq!(r["cves"][0]["cve"], "CVE-2020-8203");
    assert_eq!(r["cves"][0]["cvss_v3_score"], 7.4);
    assert!(r.get("cvss2_max_score").is_none());
    assert_eq!(r["artifact_scan_time"], "2026-01-01T00:00:00Z");
    let v1 = vuln_v1(r);
    assert!(v1.get("cwe").is_none() && v1.get("summary").is_some());
    let v2 = vuln_v2(r);
    assert_eq!(
        v2["paths"],
        json!(["npm-local/lodash/-/lodash-4.17.15.tgz"])
    );
    assert!(v2.get("path").is_none() && v2.get("summary").is_none());
    assert_eq!(v2["cwe"], json!(["CWE-770"]));
    // A non-CVE issue still has one scores entry.
    let mut i = issue();
    i.issue_key = "GHSA-x".into();
    i.aliases.clear();
    assert_eq!(row_cves(&i)[0]["cve"], "");
}

#[test]
fn licence_and_cve_rows() {
    let rows = license_rows(&ctx(), &comps());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["license_key"], "MIT");
    assert_eq!(rows[0]["unknown"], false);
    assert!(rows[0].get("project_keys").is_none());
    let rows = cve_rows(&ctx(), &[issue()], &comps(), "cve-2020-8203");
    assert_eq!(rows.len(), 1);
    for f in CVE_ROW_FIELDS {
        assert!(rows[0].get(f).is_some(), "{f}");
    }
    assert!(cve_rows(&ctx(), &[issue()], &comps(), "CVE-2021-1").is_empty());
}

#[test]
fn violation_rows_follow_the_report_filters() {
    let row = json!({"type":"security","severity":"High","status":"active","watch_name":"xp-w","policy_names":["p"],"license_key":"",
        "vulnerable_component":"npm://lodash:4.17.15","impacted_artifact":"npm://lodash:4.17.15","issue_id":"XRAY-1","cve_ids":["CVE-2020-8203"]});
    assert!(violation_matches(&row, &json!({})));
    assert!(violation_matches(
        &row,
        &json!({"type":"security","severities":["high"],"watch_patterns":["xp*"],"component":"*lodash*"})
    ));
    assert!(!violation_matches(
        &row,
        &json!({"violation_status":"ignored"})
    ));
    assert!(!violation_matches(&row, &json!({"type":"license"})));
    assert!(!violation_matches(&row, &json!({"policy_names":["other"]})));
    assert!(!violation_matches(&row, &json!({"watch_names":["other"]})));
    assert!(!violation_matches(&row, &json!({"artifact":"*nope*"})));
    assert!(!violation_matches(
        &row,
        &json!({"security_filters":{"cve":"CVE-1999-0001"}})
    ));
    assert!(!violation_matches(
        &row,
        &json!({"security_filters":{"issue_id":"XRAY-2"}})
    ));
    assert!(violation_matches(
        &row,
        &json!({"policy_names":["p"],"violation_status":"active"})
    ));
    assert!(!violation_matches(
        &row,
        &json!({"license_filters":{"license_names":["MIT"]}})
    ));
    let mut lic = row.clone();
    lic["license_key"] = json!("MIT");
    lic["status"] = json!("ignored");
    assert!(violation_matches(
        &lic,
        &json!({"license_filters":{"license_names":["mit"]}})
    ));
    // without violation_status both active and ignored rows pass
    assert!(violation_matches(&lic, &json!({})));
}

#[test]
fn content_filters_and_row_order() {
    let rows = vec![
        json!({"issue_id":"XRAY-1","impacted_artifact":"npm://a:1","severity":"Low"}),
        json!({"issue_id":"XRAY-2","impacted_artifact":"npm://b:1","severity":"Critical"}),
    ];
    let mut sorted = rows.clone();
    sort_rows(&mut sorted, "severity", false);
    assert_eq!(sorted[0]["issue_id"], "XRAY-2");
    sort_rows(&mut sorted, "issue_id", true);
    assert_eq!(sorted[0]["issue_id"], "XRAY-2");
    let fc = filters_count(&rows);
    assert_eq!(fc[0]["field_name"], "severity");
    assert_eq!(fc[0]["counts"].as_array().unwrap().len(), 2);
}

#[test]
fn exports_zip_one_file_per_format() {
    let rows = vec![json!({"a":"x,y","b":["1","2"],"c":null})];
    assert_eq!(to_csv(&rows), "a,b,c\r\n\"x,y\",1;2,\r\n");
    for f in ["json", "csv", "pdf"] {
        assert_eq!(export_format(&f.to_uppercase()), Some(f));
        let zip = export_zip("r", &rows, f, "epx").unwrap();
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(
            a.by_index(0).unwrap().name().unwrap().to_string(),
            format!("epx.{f}")
        );
    }
    assert_eq!(export_format("xls"), None);
    let pdf = to_pdf(
        "t",
        &(0..120)
            .map(|i| format!("line (\\{i})"))
            .collect::<Vec<_>>(),
    );
    assert!(pdf.starts_with(b"%PDF-"));
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Count 3"));
    assert!(text.contains("line \\(\\\\0\\)"));
    assert!(text.trim_end().ends_with("%%EOF"));
}
