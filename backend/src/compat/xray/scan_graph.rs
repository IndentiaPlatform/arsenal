//! Graph scans over HTTP (plan task 5.1; REQ-SCAN-060/061/062,
//! REQ-XRAY-DATA-070-073).
//!
//! - `POST /xray/api/v1/scan/graph` (query `scan_type`, repeatable `watch`,
//!   `repo_path`, `project`) with a dependency tree answers
//!   `201 {"scan_id"}` and scans in the background
//!   ([`crate::compat::scan::graph`]); a body that is not a JSON object gives
//!   `400 unable to parse the body`.
//! - `GET /xray/api/v1/scan/graph/<id>` (query `include_vulnerabilities`,
//!   `include_licenses`) answers `202` while pending, then `200` with the
//!   result; with `watch`/`repo_path` the result carries `violations`
//!   instead of `vulnerabilities`. An unknown or expired id gives
//!   `404 scan id <id> is not found in system`.
//! - `GET /xray/api/v1/scan/sbom/<id>?format=cdx|spdx&output_file=...`
//!   (plan task 5.3; REQ-XRAY-DATA-117/118) checks `format` and
//!   `output_file` before the id ([`sbom::select`]), answers `202` with the
//!   progress body while the scan is pending, then the selected document
//!   written by [`crate::compat::scan::sbom`].
//! - `POST /xray/api/v1/scan/import[_xml]?file_name=<f>` (plan task 5.6;
//!   REQ-XRAY-DATA-102, what `jf sbom-enrich` sends) takes a CycloneDX JSON
//!   or XML document, scans its components as a graph scan
//!   ([`bom_import`]) and answers `201 {"scan_id"}`; the CLI then reads
//!   `GET scan/graph/<id>`. A body that is not CycloneDX gives the `400`.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::scan::bom_import;
use crate::compat::scan::evaluate;
use crate::compat::scan::graph::{self, IssueRow, Outcome, Rendering};
use crate::compat::scan::sbom;
use crate::compat::xray::summary::internal;

/// The `400` of a body that does not parse.
pub const UNPARSABLE: &str = "unable to parse the body";

type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/scan/graph", post(create))
        .route("/xray/api/v1/scan/graph/{id}", get(read))
        .route("/xray/api/v1/scan/sbom/{id}", get(read_sbom))
        .route("/xray/api/v1/scan/import", post(import_json))
        .route("/xray/api/v1/scan/import_xml", post(import_xml))
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// The decoded `key=value` pairs of a query string, in order.
pub fn query_pairs(raw: Option<&str>) -> Vec<(String, String)> {
    url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

/// Every non-empty value of `key`, de-duplicated (comma lists split).
pub fn values(pairs: &[(String, String)], key: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, v) in pairs.iter().filter(|(k, _)| k == key) {
        for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            if !out.iter().any(|o| o == part) {
                out.push(part.to_string());
            }
        }
    }
    out
}

/// Whether boolean query flag `key` is `true`.
pub fn flag(pairs: &[(String, String)], key: &str) -> bool {
    pairs
        .iter()
        .any(|(k, v)| k == key && v.trim().eq_ignore_ascii_case("true"))
}

/// The dependency tree of a POST body.
pub fn parse_tree(body: &[u8]) -> XResult<Value> {
    match serde_json::from_slice::<Value>(body) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err(XrayError::new(StatusCode::BAD_REQUEST, UNPARSABLE)),
    }
}

/// The `404` text of an unknown scan.
pub fn not_found(id: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("scan id {id} is not found in system"),
    )
}

/// The `202` body of a running scan.
pub fn pending_doc(id: Uuid) -> Value {
    json!({ "scan_id": id.to_string(), "status": "pending", "progress_percentage": 0 })
}

/// The body of a scan that could not finish.
pub fn failed_doc(id: Uuid, error: &str) -> Value {
    json!({
        "scan_id": id.to_string(),
        "status": "failed",
        "progress_percentage": 100,
        "error": error,
    })
}

/// The value of the first `key`, if any.
pub fn first<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// The id an SBOM vulnerability is listed under: its CVE when it has one.
pub fn sbom_vuln_id(row: Option<&IssueRow>, issue_id: &str) -> String {
    row.and_then(|r| {
        std::iter::once(&r.issue_key)
            .chain(r.aliases.iter())
            .find(|a| a.starts_with("CVE-"))
            .cloned()
    })
    .unwrap_or_else(|| issue_id.to_string())
}

/// The SBOM of a finished graph scan.
pub fn sbom_of(
    id: Uuid,
    created: chrono::DateTime<chrono::Utc>,
    root: &str,
    outcome: &Outcome,
    rows: &[IssueRow],
) -> sbom::Sbom {
    let comp = |c: &graph::Comp| sbom::Component {
        id: c.id.clone(),
        licenses: c.licenses.clone(),
    };
    let root_comp = outcome
        .components
        .iter()
        .find(|c| c.id == root)
        .map(comp)
        .unwrap_or_else(|| sbom::Component {
            id: root.to_string(),
            licenses: Vec::new(),
        });
    let by_id: HashMap<&str, &IssueRow> = rows.iter().map(|r| (r.issue_id.as_str(), r)).collect();
    sbom::Sbom {
        serial: id,
        created,
        root: root_comp,
        components: outcome
            .components
            .iter()
            .filter(|c| c.id != root)
            .map(comp)
            .collect(),
        vulnerabilities: outcome
            .hits
            .iter()
            .map(|h| sbom::Vulnerability {
                id: sbom_vuln_id(by_id.get(h.issue_id.as_str()).copied(), &h.issue_id),
                component: h.component.clone(),
                severity: h.severity.clone(),
                fixed_versions: h.fixed_versions.clone(),
            })
            .collect(),
    }
}

/// The `500` the original answers when it cannot produce the SBOM.
pub fn sbom_failed() -> XrayError {
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn create(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    let run = async {
        let tree = parse_tree(&body)?;
        let pairs = query_pairs(query.as_deref());
        let watches = values(&pairs, "watch");
        let repo_path = values(&pairs, "repo_path").into_iter().next();
        let id = graph::create(
            &state.db,
            &tree,
            &watches,
            repo_path.as_deref(),
            &auth.username,
        )
        .await
        .map_err(internal)?;
        Ok::<_, XrayError>(
            (
                StatusCode::CREATED,
                Json(json!({ "scan_id": id.to_string() })),
            )
                .into_response(),
        )
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// The graph-scan request of an imported CycloneDX body.
pub fn import_tree(body: &[u8], xml: bool, file_name: &str) -> XResult<Value> {
    let bom = if xml {
        bom_import::parse_xml(body)
    } else {
        bom_import::parse_json(body)
    };
    bom.map(|b| bom_import::tree(&b, file_name))
        .ok_or_else(|| XrayError::new(StatusCode::BAD_REQUEST, UNPARSABLE))
}

async fn import(
    state: SharedState,
    user: String,
    query: Option<String>,
    body: Bytes,
    xml: bool,
) -> Response {
    let run = async {
        let pairs = query_pairs(query.as_deref());
        let tree = import_tree(&body, xml, first(&pairs, "file_name").unwrap_or("sbom"))?;
        let id = graph::create(&state.db, &tree, &[], None, &user)
            .await
            .map_err(internal)?;
        Ok::<_, XrayError>(
            (
                StatusCode::CREATED,
                Json(json!({ "scan_id": id.to_string() })),
            )
                .into_response(),
        )
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn import_json(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    import(state, auth.username, query, body, false).await
}

async fn import_xml(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    import(state, auth.username, query, body, true).await
}

async fn read(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    Path(raw_id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let run = async {
        let id = Uuid::parse_str(raw_id.trim()).map_err(|_| not_found(&raw_id))?;
        let row = graph::get(&state.db, id)
            .await
            .map_err(internal)?
            .ok_or_else(|| not_found(&raw_id))?;
        match row.status.as_str() {
            "pending" => {
                if row.stale {
                    graph::restart(&state.db, id).await.map_err(internal)?;
                }
                return Ok((StatusCode::ACCEPTED, Json(pending_doc(id))).into_response());
            }
            "failed" => {
                let e = row.error.as_deref().unwrap_or("failed to scan the graph");
                return Ok((StatusCode::OK, Json(failed_doc(id, e))).into_response());
            }
            _ => {}
        }
        let pairs = query_pairs(query.as_deref());
        let outcome: Outcome = row
            .outcome
            .clone()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let ids: Vec<String> = outcome.hits.iter().map(|h| h.issue_id.clone()).collect();
        let rows = graph::issue_rows(&state.db, &ids).await.map_err(internal)?;
        let issues = graph::issue_views(&outcome, &rows);
        let extra = graph::extras(&rows);

        let watch_mode = !row.watches.is_empty() || row.repo_path.is_some();
        let mut found = Vec::new();
        let mut names: graph::WatchNames = HashMap::new();
        if watch_mode {
            let watches = graph::watches_of(&state.db, &row.watches, row.repo_path.as_deref())
                .await
                .map_err(internal)?;
            let ignore = evaluate::ignore_rules(&state.db).await.map_err(internal)?;
            found = graph::violations(
                &outcome,
                &row.root,
                row.repo_path.as_deref(),
                &issues,
                &watches,
                &ignore,
            );
            for w in &watches {
                let policies = w.policies.iter().map(|p| (p.id, p.name.clone())).collect();
                names.insert(w.watch.id, (w.watch.name.clone(), policies));
            }
        }
        let doc = graph::render(&Rendering {
            scan_id: id,
            root: &row.root,
            outcome: &outcome,
            issues: &issues,
            extra: &extra,
            include_vulnerabilities: flag(&pairs, "include_vulnerabilities"),
            include_licenses: flag(&pairs, "include_licenses"),
            violations: watch_mode.then_some((found.as_slice(), &names)),
        });
        Ok::<_, XrayError>((StatusCode::OK, Json(doc)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn read_sbom(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    Path(raw_id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let run = async {
        let pairs = query_pairs(query.as_deref());
        let kind = sbom::select(first(&pairs, "format"), first(&pairs, "output_file"))
            .map_err(|e| XrayError::new(StatusCode::BAD_REQUEST, e))?;
        let id = Uuid::parse_str(raw_id.trim()).map_err(|_| not_found(&raw_id))?;
        let row = graph::get(&state.db, id)
            .await
            .map_err(internal)?
            .ok_or_else(|| not_found(&raw_id))?;
        match row.status.as_str() {
            "pending" => {
                if row.stale {
                    graph::restart(&state.db, id).await.map_err(internal)?;
                }
                return Ok((StatusCode::ACCEPTED, Json(pending_doc(id))).into_response());
            }
            "failed" => return Err(sbom_failed()),
            _ => {}
        }
        let outcome: Outcome = row
            .outcome
            .clone()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let ids: Vec<String> = outcome.hits.iter().map(|h| h.issue_id.clone()).collect();
        let rows = graph::issue_rows(&state.db, &ids).await.map_err(internal)?;
        let doc = sbom::write(
            kind,
            &sbom_of(id, row.created_at, &row.root, &outcome, &rows),
        )
        .map_err(|_| sbom_failed())?;
        let disposition = format!("attachment; filename=\"sbom-{id}.{}\"", doc.extension);
        Ok::<_, XrayError>(
            (
                StatusCode::OK,
                [
                    (
                        axum::http::header::CONTENT_TYPE,
                        doc.content_type.to_string(),
                    ),
                    (axum::http::header::CONTENT_DISPOSITION, disposition),
                ],
                doc.bytes,
            )
                .into_response(),
        )
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_repeat_and_split() {
        let p = query_pairs(Some("watch=a&watch=b%20c&watch=a,d&repo_path=r%2Fx"));
        assert_eq!(values(&p, "watch"), vec!["a", "b c", "d"]);
        assert_eq!(values(&p, "repo_path"), vec!["r/x"]);
        assert!(values(&p, "project").is_empty());
        assert!(query_pairs(None).is_empty());
    }

    #[test]
    fn imports_parse_by_kind_and_refuse_the_rest() {
        let j = br#"{"bomFormat":"CycloneDX","components":[{"purl":"pkg:npm/lodash@4.17.15"}]}"#;
        let t = import_tree(j, false, "in.cdx.json").unwrap();
        assert_eq!(t["nodes"][0]["component_id"], "npm://lodash:4.17.15");
        assert_eq!(
            import_tree(j, true, "x").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        let x = br#"<bom><components><component><purl>pkg:pypi/a@1</purl></component></components></bom>"#;
        let t = import_tree(x, true, "in.xml").unwrap();
        assert_eq!(t["nodes"][0]["component_id"], "pypi://a:1");
        assert_eq!(t["component_id"], "sbom://in.xml");
    }

    #[test]
    fn flags_are_true_only_when_true() {
        let p = query_pairs(Some("include_licenses=TRUE&include_vulnerabilities=1"));
        assert!(flag(&p, "include_licenses"));
        assert!(!flag(&p, "include_vulnerabilities"));
        assert!(!flag(&p, "other"));
    }

    #[test]
    fn only_a_json_object_parses() {
        assert!(parse_tree(br#"{"component_id":"npm://a:1"}"#).is_ok());
        for bad in [&b"zz"[..], b"[]", b"", b"\"x\""] {
            let e = parse_tree(bad).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
            assert_eq!(e.message, UNPARSABLE);
        }
    }

    #[test]
    fn unknown_scans_name_the_id() {
        let e = not_found("abc");
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(e.message, "scan id abc is not found in system");
    }

    #[test]
    fn pending_and_failed_bodies() {
        let id = Uuid::nil();
        let p = pending_doc(id);
        assert_eq!(p["status"], "pending");
        assert_eq!(p["progress_percentage"], 0);
        let f = failed_doc(id, "x");
        assert_eq!(f["status"], "failed");
        assert_eq!(f["error"], "x");
    }

    fn issue(id: &str, key: &str, aliases: &[&str]) -> IssueRow {
        IssueRow {
            issue_id: id.into(),
            issue_key: key.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            provider: "Arsenal".into(),
            issue_type: "security".into(),
            summary: String::new(),
            description: String::new(),
            cvss_v2_vector: None,
            cvss_v2_score: None,
            cvss_v3_vector: None,
            cvss_v3_score: None,
            cvss_v4_vector: None,
            cwe: vec![],
            published: None,
            created_at: chrono::Utc::now(),
            refs: json!([]),
            osv_affected: None,
        }
    }

    #[test]
    fn sbom_vulnerabilities_prefer_the_cve() {
        let a = issue("XRAY-1", "GHSA-x", &["CVE-2020-8203"]);
        let b = issue("XRAY-2", "CVE-2021-1", &[]);
        let c = issue("XRAY-3", "GHSA-y", &[]);
        assert_eq!(sbom_vuln_id(Some(&a), "XRAY-1"), "CVE-2020-8203");
        assert_eq!(sbom_vuln_id(Some(&b), "XRAY-2"), "CVE-2021-1");
        assert_eq!(sbom_vuln_id(Some(&c), "XRAY-3"), "XRAY-3");
        assert_eq!(sbom_vuln_id(None, "XRAY-4"), "XRAY-4");
    }

    #[test]
    fn the_sbom_of_a_scan_splits_root_and_dependencies() {
        let outcome = Outcome {
            components: vec![
                graph::Comp {
                    id: "npm://lodash:4.17.15".into(),
                    paths: vec![],
                    licenses: vec!["MIT".into()],
                },
                graph::Comp {
                    id: "npm://dep:1".into(),
                    paths: vec![],
                    licenses: vec![],
                },
            ],
            hits: vec![graph::StoredHit {
                issue_id: "XRAY-1".into(),
                component: "npm://lodash:4.17.15".into(),
                severity: "High".into(),
                fixed_versions: vec![],
            }],
            package_type: None,
        };
        let rows = vec![issue("XRAY-1", "GHSA-x", &["CVE-2020-8203"])];
        let s = sbom_of(
            Uuid::nil(),
            chrono::Utc::now(),
            "npm://lodash:4.17.15",
            &outcome,
            &rows,
        );
        assert_eq!(s.root.licenses, vec!["MIT"]);
        assert_eq!(s.components.len(), 1);
        assert_eq!(s.vulnerabilities[0].id, "CVE-2020-8203");
        let missing = sbom_of(
            Uuid::nil(),
            chrono::Utc::now(),
            "npm://x:1",
            &Outcome::default(),
            &[],
        );
        assert_eq!(missing.root.id, "npm://x:1");
        assert!(missing.components.is_empty());
    }

    #[test]
    fn sbom_query_reads_the_first_value_and_fails_as_the_original() {
        let p = query_pairs(Some("format=cdx&format=spdx&output_file=json"));
        assert_eq!(first(&p, "format"), Some("cdx"));
        assert_eq!(first(&p, "nope"), None);
        let e = sbom_failed();
        assert_eq!(e.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(e.message, "Internal Server Error");
    }
}
