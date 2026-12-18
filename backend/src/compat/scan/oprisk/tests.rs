use chrono::TimeZone;

use super::*;

fn t(y: i32, m: u32, d: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap()
}

fn packument() -> Value {
    json!({
        "dist-tags": { "latest": "4.17.21" },
        "versions": {
            "4.17.15": {},
            "4.17.19": {},
            "4.17.20": { "deprecated": "" },
            "4.17.21": {},
            "5.0.0-rc.1": {},
            "3.0.0": { "deprecated": "use 4" }
        },
        "time": {
            "created": "2012-04-23T16:37:11.912Z",
            "3.0.0": "2015-01-01T00:00:00.000Z",
            "4.17.15": "2019-07-19T02:28:46.584Z",
            "4.17.19": "2020-07-08T17:14:40.886Z",
            "4.17.20": "2020-08-13T16:53:54.152Z",
            "4.17.21": "2021-02-20T15:42:16.891Z",
            "5.0.0-rc.1": "2021-03-01T00:00:00.000Z"
        }
    })
}

#[test]
fn npm_packuments_parse_in_publication_order() {
    let m = parse_npm(&packument());
    assert_eq!(m.latest.as_deref(), Some("4.17.21"));
    let order: Vec<&str> = m.versions.iter().map(|r| r.version.as_str()).collect();
    assert_eq!(
        order,
        vec![
            "3.0.0",
            "4.17.15",
            "4.17.19",
            "4.17.20",
            "4.17.21",
            "5.0.0-rc.1"
        ]
    );
    assert!(m.versions[0].deprecated);
    // an empty deprecation message un-deprecates
    assert!(!m.versions[3].deprecated);
    assert_eq!(
        m.versions[1].released,
        Some(t(2019, 7, 19) + chrono::Duration::milliseconds(8_926_584))
    );
    assert_eq!(parse_npm(&json!({})), PkgMeta::default());
}

#[test]
fn pypi_projects_parse() {
    let m = parse_pypi(&json!({
        "info": { "version": "2.0" },
        "releases": {
            "1.0": [{ "upload_time_iso_8601": "2020-01-02T00:00:00Z", "yanked": false },
                    { "upload_time_iso_8601": "2020-01-01T00:00:00Z", "yanked": false }],
            "1.1": [{ "upload_time_iso_8601": "2021-01-01T00:00:00Z", "yanked": true }],
            "2.0": [{ "upload_time_iso_8601": "2022-01-01T00:00:00Z" }],
            "0.1": []
        }
    }));
    assert_eq!(m.latest.as_deref(), Some("2.0"));
    let one = m.versions.iter().find(|r| r.version == "1.0").unwrap();
    assert_eq!(one.released, Some(t(2020, 1, 1)));
    assert!(
        m.versions
            .iter()
            .find(|r| r.version == "1.1")
            .unwrap()
            .deprecated
    );
    assert!(
        !m.versions
            .iter()
            .find(|r| r.version == "0.1")
            .unwrap()
            .deprecated
    );
}

#[test]
fn prereleases() {
    for v in [
        "5.0.0-rc.1",
        "1.0a1",
        "1.0b2",
        "1.0rc1",
        "1.0.dev3",
        "2.0alpha",
    ] {
        assert!(is_prerelease(v), "{v}");
    }
    for v in ["4.17.15", "1.0.post1", "v1.2", "2.0"] {
        assert!(!is_prerelease(v), "{v}");
    }
}

#[test]
fn lodash_is_an_old_superseded_version() {
    let m = parse_npm(&packument());
    let a = assess(&m, "4.17.15", t(2026, 12, 16)).unwrap();
    assert_eq!(a.version, "4.17.15");
    assert_eq!(a.latest_version, "4.17.21");
    // 4.17.19/20/21 are newer; the pre-release is not counted
    assert_eq!(a.newer_versions, 3);
    assert!(!a.is_eol);
    // 89 months old (2 points) and 3 newer versions (1 point)
    assert_eq!(a.risk, "High");
    assert!(
        a.risk_reason.contains("released 88 months ago")
            || a.risk_reason.contains("released 89 months ago"),
        "{}",
        a.risk_reason
    );
    assert!(a.risk_reason.contains("3 newer versions"));
    assert!(a.cadence > 0.0);
    let f = a.fields();
    assert_eq!(f["released"], json!("2019-07-19T02:28:46Z"));
    assert_eq!(f["risk"], json!("High"));
    assert_eq!(f["latest_version"], json!("4.17.21"));
    for k in [
        "risk_reason",
        "version",
        "newer_versions",
        "cadence",
        "is_eol",
    ] {
        assert!(f.contains_key(k), "{k}");
    }
    let r = a.op_risk();
    assert_eq!(r.risk.as_deref(), Some("High"));
    assert_eq!(r.newer_versions, Some(3));
    assert_eq!(r.is_eol, Some(false));
    assert!(r.released_months.unwrap() > 80.0);
    assert!(assess(&m, "9.9.9", t(2026, 1, 1)).is_none());
}

#[test]
fn risk_levels() {
    // monthly releases 1.0.0 .. 1.12.0 through 2020
    let monthly = PkgMeta {
        latest: Some("1.12.0".into()),
        versions: (0..13)
            .map(|i| Release {
                version: format!("1.{i}.0"),
                released: Some(t(2020 + i / 12, (i % 12) as u32 + 1, 1)),
                deprecated: false,
            })
            .collect(),
    };
    // the latest version, fresh: no points
    let fresh = assess(&monthly, "1.12.0", t(2021, 2, 1)).unwrap();
    assert_eq!(fresh.risk, "None");
    assert_eq!(fresh.risk_reason, "");
    assert_eq!(fresh.op_risk().risk, None);
    // 30 months old: one point
    assert_eq!(
        assess(&monthly, "1.12.0", t(2023, 7, 1)).unwrap().risk,
        "Low"
    );
    // 60+ months: two points
    assert_eq!(
        assess(&monthly, "1.12.0", t(2026, 3, 1)).unwrap().risk,
        "Medium"
    );
    // deprecated: High at once
    let m = parse_npm(&packument());
    let eol = assess(&m, "3.0.0", t(2015, 2, 1)).unwrap();
    assert!(eol.is_eol);
    assert_eq!(eol.risk, "High");
    // a single release: the cadence is the release count
    let one = PkgMeta {
        latest: None,
        versions: vec![Release {
            version: "1.0.0".into(),
            released: None,
            deprecated: false,
        }],
    };
    let a = assess(&one, "1.0.0", t(2020, 1, 1)).unwrap();
    assert_eq!(a.cadence, 1.0);
    assert_eq!(a.latest_version, "1.0.0");
    assert_eq!(a.newer_versions, 0);
    assert_eq!(a.fields()["released"], json!(""));
}

#[test]
fn slow_packages_are_flagged() {
    let m = PkgMeta {
        latest: Some("2.0.0".into()),
        versions: vec![
            Release {
                version: "1.0.0".into(),
                released: Some(t(2010, 1, 1)),
                deprecated: false,
            },
            Release {
                version: "2.0.0".into(),
                released: Some(t(2020, 1, 1)),
                deprecated: false,
            },
        ],
    };
    let a = assess(&m, "2.0.0", t(2020, 2, 1)).unwrap();
    assert_eq!(a.cadence, 0.2);
    assert_eq!(a.risk, "Low");
    assert!(a.risk_reason.contains("less than once a year"));
}

#[test]
fn coordinates_of_components() {
    assert_eq!(
        coordinates("npm://lodash:4.17.15"),
        Some(("npm", "lodash".to_string(), "4.17.15".to_string()))
    );
    assert_eq!(
        coordinates("npm://@scope/pkg:1.0.0"),
        Some(("npm", "@scope/pkg".to_string(), "1.0.0".to_string()))
    );
    assert_eq!(
        coordinates("pypi://requests:2.0"),
        Some(("pypi", "requests".to_string(), "2.0".to_string()))
    );
    assert_eq!(coordinates("gav://g:a:1"), None);
    assert_eq!(coordinates("npm://lodash"), None);
    assert_eq!(coordinates("lodash"), None);
}

#[test]
fn registry_urls() {
    let r = Registries::new("http://npm/".into(), "http://pypi".into());
    assert_eq!(r.url("npm", "@s/p").as_deref(), Some("http://npm/@s%2Fp"));
    assert_eq!(
        r.url("pypi", "requests").as_deref(),
        Some("http://pypi/requests/json")
    );
    assert_eq!(r.url("maven", "x"), None);
    let off = Registries::new(String::new(), String::new());
    assert_eq!(off.url("npm", "lodash"), None);
}

/// The registry is asked once, then the cache answers; an unknown package is
/// cached as unknown; a failing registry falls back to the stale cache.
#[tokio::test]
async fn metadata_is_fetched_once_and_cached() {
    let Some(db) = crate::testing::try_pool_with(2).await else {
        return;
    };
    let n = uuid::Uuid::new_v4().simple().to_string();
    let name = format!("ep-oprisk-{n}");
    let missing = format!("ep-missing-{n}");
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path(format!("/{name}")))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(packument()))
        .expect(1)
        .mount(&server)
        .await;
    wiremock::Mock::given(wiremock::matchers::path(format!("/{missing}")))
        .respond_with(wiremock::ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let regs = Registries::new(server.uri(), String::new());
    let comps = vec![
        ComponentView {
            component_id: format!("npm://{name}:4.17.15"),
            short_id: String::new(),
            pkg_type: "npm".into(),
            licenses: vec![],
            is_root: true,
            path: None,
        },
        ComponentView {
            component_id: format!("npm://{missing}:1.0.0"),
            short_id: String::new(),
            pkg_type: "npm".into(),
            licenses: vec![],
            is_root: false,
            path: None,
        },
        ComponentView {
            component_id: "gav://g:a:1".into(),
            short_id: String::new(),
            pkg_type: "maven".into(),
            licenses: vec![],
            is_root: false,
            path: None,
        },
    ];
    let first = assessments_with(&db, &regs, &comps).await.unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[&comps[0].component_id].latest_version, "4.17.21");
    // second read: from the cache (the mock expects one call)
    let second = assessments_with(&db, &regs, &comps).await.unwrap();
    assert_eq!(first, second);
    let unknown: Option<Option<Value>> = arsenal_store::query_scalar(
        "SELECT doc FROM compat_xr_pkg_meta WHERE pkg_type = 'npm' AND name = $1",
    )
    .bind(&missing)
    .fetch_optional(&db)
    .await
    .unwrap();
    assert_eq!(unknown, Some(None));

    // stale cache + unreachable registry: the stale facts are used
    arsenal_store::query(
        "UPDATE compat_xr_pkg_meta SET fetched_at = now() - interval '2 days' WHERE name = $1",
    )
    .bind(&name)
    .execute(&db)
    .await
    .unwrap();
    let down = Registries::new("http://127.0.0.1:9".into(), String::new());
    let stale = meta(&db, &down, "npm", &name).await.unwrap().unwrap();
    assert_eq!(stale.latest.as_deref(), Some("4.17.21"));
    // unsupported registry and nothing cached: none
    assert!(meta(&db, &down, "npm", &format!("ep-never-{n}"))
        .await
        .unwrap()
        .is_none());

    arsenal_store::query("DELETE FROM compat_xr_pkg_meta WHERE name = ANY($1)")
        .bind(vec![name, missing])
        .execute(&db)
        .await
        .unwrap();
}
