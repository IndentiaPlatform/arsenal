use super::*;
use crate::compat::scan::findings::component_id;
use axum::response::IntoResponse;
use uuid::Uuid;

fn body(id: &str) -> Value {
    json!({
        "id": id, "type": "Security", "provider": "Custom", "package_type": "npm",
        "severity": "High", "summary": "s", "description": "d",
        "components": [{"id": "xd-pkg", "vulnerable_versions": ["[1.0.0]"]}],
        "cves": [{"cve": "CVE-2099-0001", "cvss_v3": "9.8"}],
        "sources": [{"source_id": id, "name": "conformance"}],
    })
}

fn parsed(v: &Value, path: Option<&str>) -> Result<CustomIssue, XrayError> {
    parse(v.to_string().as_bytes(), path)
}

#[test]
fn parse_reads_the_body_and_wire_shapes_it() {
    let i = parsed(&body("EP-1"), None).unwrap();
    assert_eq!(i.id, "EP-1");
    assert_eq!(i.severity, "High");
    assert_eq!(i.cve_ids(), vec!["CVE-2099-0001"]);
    assert_eq!(i.cvss_v3_score(), Some(9.8));
    let t = Utc::now();
    let w = wire(&i, &t, &t);
    assert_eq!(w["type"], "security");
    assert_eq!(w["provider"], "Custom");
    assert_eq!(w["package_type"], "npm");
    assert_eq!(w["components"][0]["id"], "xd-pkg");
    assert_eq!(w["components"][0]["vulnerable_versions"][0], "[1.0.0]");
    assert_eq!(
        w["components"][0]["vulnerable_ranges"],
        json!([{"vulnerable_versions": ["[1.0.0]"]}])
    );
    assert!(w["components"][0].get("fixed_versions").is_none());
    assert_eq!(w["cves"][0]["cvss_v3"], "9.8");
    assert_eq!(w["sources"][0]["name"], "conformance");
    assert!(w["created"].as_str().unwrap().ends_with('Z'));
}

#[test]
fn the_row_document_round_trips() {
    let i = parsed(&body("EP-2"), None).unwrap();
    let row = Row {
        issue_id: i.id.clone(),
        issue_type: i.issue_type.clone(),
        severity: i.severity.clone(),
        summary: i.summary.clone(),
        description: i.description.clone(),
        custom: i.document(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    assert_eq!(CustomIssue::from_row(&row), i);
}

#[test]
fn parse_rejects_bad_bodies() {
    let st = |r: Result<CustomIssue, XrayError>| r.unwrap_err().into_response().status();
    assert_eq!(st(parse(b"[1]", None)), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let mut b = body("X");
    b.as_object_mut().unwrap().remove("id");
    assert_eq!(st(parsed(&b, None)), StatusCode::BAD_REQUEST);
    // An update takes the id from the path.
    assert_eq!(parsed(&b, Some("P-1")).unwrap().id, "P-1");
    let mut b = body("X");
    b["severity"] = json!("Huge");
    assert_eq!(st(parsed(&b, None)), StatusCode::BAD_REQUEST);
    let mut b = body("X");
    b["components"] = json!([]);
    assert_eq!(st(parsed(&b, None)), StatusCode::BAD_REQUEST);
    let mut b = body("X");
    b["provider"] = json!("JFrog");
    assert_eq!(st(parsed(&b, None)), StatusCode::BAD_REQUEST);
    let mut b = body("X");
    b["severity"] = json!("critical");
    assert_eq!(parsed(&b, None).unwrap().severity, "Critical");
}

#[test]
fn ranges_follow_the_xray_syntax() {
    assert!(in_range("1.0.0", "[1.0.0]"));
    assert!(in_range("1.0", "[1.0.0]"));
    assert!(!in_range("1.0.1", "[1.0.0]"));
    assert!(in_range("4.17.15", "[3.7.0, 4.17.19)"));
    assert!(!in_range("4.17.19", "[3.7.0, 4.17.19)"));
    assert!(in_range("4.17.19", "[3.7.0, 4.17.19]"));
    assert!(!in_range("3.7.0", "(3.7.0, 4.17.19)"));
    assert!(in_range("0.1", "(,1.2.3)"));
    assert!(in_range("9.9", "[1.0,)"));
    assert!(!in_range("0.9", "[1.0,)"));
    assert!(in_range("1.10.0", "[1.9, 1.11)"));
    assert!(in_range("2.0.0", "2.0.0"));
    assert!(!in_range("2.0.0", ""));
}

#[test]
fn vulnerable_ranges_without_versions_come_from_the_fixes() {
    let c = Component {
        id: "a".into(),
        vulnerable_versions: vec![],
        fixed_versions: vec!["[2.0]".into()],
    };
    assert_eq!(
        vulnerable_ranges(&c),
        vec![json!({"vulnerable_versions": ["(,2.0)"], "fixed_versions": ["[2.0]"]})]
    );
    let c = Component {
        id: "a".into(),
        vulnerable_versions: vec!["(,2.0)".into(), "[3.0]".into()],
        fixed_versions: vec!["[3.1]".into()],
    };
    let r = vulnerable_ranges(&c);
    assert_eq!(r.len(), 2);
    assert_eq!(r[1]["fixed_versions"], json!(["[3.1]"]));
    assert!(r[0].get("fixed_versions").is_none());
}

#[test]
fn the_matcher_needs_type_name_and_version() {
    let mut i = parsed(&body("EP-3"), None).unwrap();
    let hit = component_id("npm", None, "xd-pkg", "1.0.0");
    let other_version = component_id("npm", None, "xd-pkg", "1.0.1");
    let other_name = component_id("npm", None, "xd-other", "1.0.0");
    let other_type = component_id("pypi", None, "xd-pkg", "1.0.0");
    assert!(matches(&i, &hit));
    assert!(!matches(&i, &other_version));
    assert!(!matches(&i, &other_name));
    assert!(!matches(&i, &other_type));
    let hits = hits_of(
        std::slice::from_ref(&i),
        &[&hit, &other_version, &other_name],
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].key, "custom:EP-3");
    assert_eq!(hits[0].component, "npm://xd-pkg:1.0.0");
    assert_eq!(hits[0].severity, "High");
    assert!(hits[0].aliases.contains("CVE-2099-0001"));
    // A scheme-qualified id, PyPI normalisation, Maven `g:a`, fixes only.
    i.package_type = "pypi".into();
    i.components[0].id = "pypi://Xd_Pkg".into();
    assert!(matches(&i, &other_type));
    i.package_type = "maven".into();
    i.components[0].id = "org.x:lib".into();
    i.components[0].vulnerable_versions = vec![];
    i.components[0].fixed_versions = vec!["[2.0]".into()];
    assert!(matches(
        &i,
        &component_id("maven", Some("org.x"), "lib", "1.5")
    ));
    assert!(!matches(
        &i,
        &component_id("maven", Some("org.x"), "lib", "2.0")
    ));
}

#[test]
fn patterns_escape_like_wildcards() {
    let mut i = parsed(&body("EP-4"), None).unwrap();
    i.components[0].id = "a_b%c".into();
    assert_eq!(component_patterns(&i), vec![r"npm://a\_b\%c:%"]);
}

/// Create, read, update and delete through the registry; an artifact holding
/// the package gets the finding on its next derivation and loses it with the
/// issue.
#[tokio::test]
async fn store_round_trip_and_findings() {
    let Some(db) = crate::testing::try_pool_with(2).await else {
        return;
    };
    let n = Uuid::new_v4().simple().to_string();
    let id = format!("EP-T-{}", &n[..12]).to_ascii_uppercase();
    let pkg = format!("xd-pkg-{}", &n[..12]);
    let mut b = body(&id);
    b["components"][0]["id"] = json!(pkg);
    let issue = parsed(&b, None).unwrap();
    assert!(!exists(&db, &id).await.unwrap());
    assert!(create(&db, &issue).await.unwrap());
    assert!(!create(&db, &issue).await.unwrap());
    let row = get(&db, &id).await.unwrap().unwrap();
    assert_eq!(CustomIssue::from_row(&row), issue);

    // An npm artifact `pkg@1.0.0` derives a finding of the custom issue.
    let repo: Uuid = arsenal_store::query_scalar(
        "INSERT INTO repositories (key, name, format, repo_type, storage_backend, storage_path) \
         VALUES ($1, $1, 'npm'::repository_format, 'local', 'filesystem', '/tmp/none') RETURNING id",
    )
    .bind(format!("xrc-{n}"))
    .fetch_one(&db)
    .await
    .unwrap();
    let art: Uuid = arsenal_store::query_scalar(
        "INSERT INTO artifacts (repository_id, path, name, version, size_bytes, checksum_sha256, \
         content_type, storage_key) VALUES ($1, $2, $3, '1.0.0', 6, $4, 'application/octet-stream', $2) \
         RETURNING id",
    )
    .bind(repo)
    .bind(format!("{pkg}/-/{pkg}-1.0.0.tgz"))
    .bind(&pkg)
    .bind("b".repeat(64))
    .fetch_one(&db)
    .await
    .unwrap();
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, 'npm', $2)",
    )
    .bind(art)
    .bind(json!({"name": pkg, "version": "1.0.0"}))
    .execute(&db)
    .await
    .unwrap();
    crate::compat::scan::findings::ingest(&db, None, art, false)
        .await
        .unwrap();
    let found: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT issue_id, severity FROM compat_xr_findings WHERE artifact_id = $1",
    )
    .bind(art)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(found, vec![(id.clone(), "High".to_string())]);

    // An update re-rates the finding and marks the artifact stale.
    let mut b2 = b.clone();
    b2["severity"] = json!("Critical");
    b2["summary"] = json!("s2");
    let upd = parsed(&b2, Some(&id)).unwrap();
    assert!(update(&db, &upd).await.unwrap());
    let row = get(&db, &id).await.unwrap().unwrap();
    assert_eq!(
        (row.severity.as_str(), row.summary.as_str()),
        ("Critical", "s2")
    );
    let (sev, stale): (String, bool) = arsenal_store::query_as(
        "SELECT f.severity, x.findings_at IS NULL FROM compat_xr_findings f \
         JOIN compat_xr_artifacts x USING (artifact_id) WHERE f.artifact_id = $1",
    )
    .bind(art)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((sev.as_str(), stale), ("Critical", true));

    assert!(delete(&db, &id).await.unwrap());
    assert!(!delete(&db, &id).await.unwrap());
    assert!(get(&db, &id).await.unwrap().is_none());
    let left: i64 = arsenal_store::query_scalar(
        "SELECT count(*) FROM compat_xr_findings WHERE artifact_id = $1",
    )
    .bind(art)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(left, 0);
    let mut upd2 = upd.clone();
    upd2.id = "EP-NOSUCH-X".into();
    assert!(!update(&db, &upd2).await.unwrap());
    arsenal_store::query("DELETE FROM repositories WHERE id = $1")
        .bind(repo)
        .execute(&db)
        .await
        .unwrap();
}
