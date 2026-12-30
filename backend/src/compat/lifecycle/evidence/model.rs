//! Pure parts of the evidence API (task 5.2): path and selector parsing,
//! the promotion statement and the JSON shape of an evidence entry.

use serde_json::{json, Value};

use crate::compat::lifecycle::bundles::{create::iso, sign};

/// `predicateType` of the system evidence a promotion attaches.
pub const PROMOTION_PREDICATE_TYPE: &str = "https://jfrog.com/evidence/promotion/v1";
/// Folder of a repository that holds its evidence files.
pub const EVIDENCE_FOLDER: &str = ".evidence";

/// `<repo>/<path>` split at the first segment; both parts non-empty.
pub fn split_repo_path(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim_matches('/');
    let (repo, path) = raw.split_once('/')?;
    let path = path.trim_matches('/');
    (!repo.is_empty() && !path.is_empty()).then(|| (repo.to_string(), path.to_string()))
}

/// A delete selector `<repo>/<path>/<name>`: `(repo, subject path, name)`.
pub fn parse_selector(raw: &str) -> Option<(String, String, String)> {
    let (repo, rest) = split_repo_path(raw)?;
    let (path, name) = rest.rsplit_once('/')?;
    (!path.is_empty() && !name.is_empty()).then(|| (repo, path.to_string(), name.to_string()))
}

/// How a search narrows the subject path of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubjectFilter {
    /// `path/name` (or `name` alone) exactly.
    Exact(String),
    /// Everything under `path/` (a `LIKE` pattern, escaped).
    Under(String),
    /// Every subject of the repository.
    All,
}

fn non_empty(v: Option<&str>) -> Option<&str> {
    v.map(|s| s.trim_matches('/')).filter(|s| !s.is_empty())
}

/// The filter of `evidence-search?path=&name=`.
pub fn subject_filter(path: Option<&str>, name: Option<&str>) -> SubjectFilter {
    match (non_empty(path), non_empty(name)) {
        (Some(p), Some(n)) => SubjectFilter::Exact(format!("{p}/{n}")),
        (None, Some(n)) => SubjectFilter::Exact(n.to_string()),
        (Some(p), None) => SubjectFilter::Under(format!(
            "{}/%",
            crate::api::handlers::escape_like_literal(p)
        )),
        (None, None) => SubjectFilter::All,
    }
}

/// Where the evidence file of a subject lives inside its repository. The
/// creation evidence of a bundle version is its manifest (the subject
/// itself); every other evidence file sits under [`EVIDENCE_FOLDER`].
pub fn evidence_path(subject_path: &str, name: &str, selector: Option<&str>) -> String {
    if selector == Some(sign::EVIDENCE_SELECTOR) {
        subject_path.to_string()
    } else {
        format!("{EVIDENCE_FOLDER}/{subject_path}/{name}")
    }
}

/// `promotion-<millis>.json`.
pub fn promotion_name(millis: i64) -> String {
    format!("promotion-{millis}.json")
}

/// The facts of one promotion that its evidence records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromotionFacts<'a> {
    pub repository_key: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub stage: &'a str,
    pub source_environment: Option<&'a str>,
    pub operation: &'a str,
    pub included: &'a [String],
    pub excluded: &'a [String],
    pub created_by: &'a str,
    pub millis: i64,
}

/// The predicate of a promotion's evidence.
pub fn promotion_predicate(f: &PromotionFacts<'_>) -> Value {
    json!({
        "repository_key": f.repository_key,
        "release_bundle_name": f.name,
        "release_bundle_version": f.version,
        "environment": f.stage,
        "stage": f.stage,
        "source_environment": f.source_environment,
        "operation": f.operation,
        "included_repository_keys": f.included,
        "excluded_repository_keys": f.excluded,
        "promoted_by": f.created_by,
        "promoted_at": iso(f.millis),
        "created_millis": f.millis,
    })
}

/// An in-toto statement with a single subject `repo/path` of `sha256`.
pub fn single_subject_statement(
    repo: &str,
    path: &str,
    sha256: &str,
    predicate_type: &str,
    predicate: &Value,
    created_by: &str,
    created_at: &str,
) -> Value {
    let name = path.rsplit('/').next().unwrap_or(path);
    json!({
        "_type": sign::STATEMENT_TYPE,
        "subject": [{
            "name": name,
            "uri": format!("{repo}/{path}"),
            "digest": {"sha256": sha256},
        }],
        "predicateType": predicate_type,
        "predicate": predicate,
        "createdBy": created_by,
        "createdAt": created_at,
    })
}

/// A parsed `POST evidence/prepare` body (task 5.3, REQ-LIFECYCLE-030).
#[derive(Debug, Clone, PartialEq)]
pub struct PrepareRequest {
    pub repo: String,
    pub path: String,
    pub predicate_type: String,
    pub predicate: Value,
    pub markdown: Option<String>,
}

/// Parse a prepare body: `subject{subject_type, repo_path}`,
/// `predicate_type`, `predicate` (an object) and optional `markdown`. The
/// error is the `400` message.
pub fn parse_prepare(body: &Value) -> std::result::Result<PrepareRequest, String> {
    let subject = body
        .get("subject")
        .filter(|s| s.is_object())
        .ok_or("subject is required")?;
    if let Some(t) = subject.get("subject_type").and_then(Value::as_str) {
        if !t.eq_ignore_ascii_case("artifact") {
            return Err(format!("Unsupported subject_type '{t}'"));
        }
    }
    let repo_path = subject
        .get("repo_path")
        .and_then(Value::as_str)
        .ok_or("subject.repo_path is required")?;
    let (repo, path) = split_repo_path(repo_path)
        .ok_or_else(|| format!("Invalid repo_path '{repo_path}', expected <repository>/<path>"))?;
    let predicate_type = body
        .get("predicate_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("predicate_type is required")?
        .to_string();
    let predicate = body
        .get("predicate")
        .filter(|p| p.is_object())
        .cloned()
        .ok_or("predicate must be a JSON object")?;
    let markdown = match body.get("markdown") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) => Some(m.clone()),
        Some(_) => return Err("markdown must be a string".into()),
    };
    Ok(PrepareRequest {
        repo,
        path,
        predicate_type,
        predicate,
        markdown,
    })
}

/// The unsigned in-toto statement `prepare` answers for `req` over a file of
/// `sha256`, base64-encoded in `dsse_payload`.
pub fn prepare_body(
    req: &PrepareRequest,
    sha256: &str,
    created_by: &str,
    created_at: &str,
) -> Value {
    use base64::Engine as _;
    let mut statement = single_subject_statement(
        &req.repo,
        &req.path,
        sha256,
        &req.predicate_type,
        &req.predicate,
        created_by,
        created_at,
    );
    if let Some(m) = &req.markdown {
        statement["markdown"] = Value::String(m.clone());
    }
    let payload = serde_json::to_vec(&statement).unwrap_or_default();
    json!({
        "post_url": format!("/evidence/api/v1/subject/{}/{}", req.repo, req.path),
        "dsse_payload_type": sign::PAYLOAD_TYPE,
        "dsse_payload": base64::engine::general_purpose::STANDARD.encode(payload),
    })
}

/// One stored evidence entry, joined with the bundle version it belongs to.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct EvidenceRow {
    pub id: String,
    pub subject_repository_key: String,
    pub subject_path: String,
    pub subject_sha256: Option<String>,
    pub name: String,
    pub predicate_type: String,
    pub selector: Option<String>,
    pub created_by: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub bundle_name: Option<String>,
    pub bundle_version: Option<String>,
}

/// The last segment of a `/`-path.
fn last_segment(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The `predicate_slug` of a predicate type: its path without the version.
pub fn predicate_slug(predicate_type: &str) -> String {
    let path = predicate_type
        .split_once("://")
        .map_or(predicate_type, |(_, rest)| {
            rest.split_once('/').map_or("", |(_, p)| p)
        });
    let mut parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if parts
        .last()
        .is_some_and(|v| v.starts_with('v') && v[1..].chars().all(|c| c.is_ascii_digit()))
    {
        parts.pop();
    }
    parts.last().copied().unwrap_or_default().to_string()
}

impl EvidenceRow {
    /// The entry as listed by subject or search. Evidence ids are the sha256
    /// of the evidence file.
    pub fn entry(&self) -> Value {
        let path = evidence_path(&self.subject_path, &self.name, self.selector.as_deref());
        json!({
            "id": self.id,
            "name": self.name,
            "path": path,
            "repository": self.subject_repository_key,
            "uri": format!("{}/{}", self.subject_repository_key, path),
            "sha256": self.id,
            "predicate_type": self.predicate_type,
            "predicate_slug": predicate_slug(&self.predicate_type),
            "created_by": self.created_by,
            "created_at": self.created_at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
            "verified": true,
            "signing_key": {"alias": sign::DEFAULT_KEY},
            "subject": self.subject(),
        })
    }

    /// The subject: a bundle version's `name`/`version`, else the file's name.
    pub fn subject(&self) -> Value {
        let name = self
            .bundle_name
            .clone()
            .unwrap_or_else(|| last_segment(&self.subject_path).to_string());
        json!({
            "repository_key": self.subject_repository_key,
            "path": self.subject_path,
            "uri": format!("{}/{}", self.subject_repository_key, self.subject_path),
            "sha256": self.subject_sha256,
            "name": name,
            "version": self.bundle_version,
        })
    }
}

/// `{"evidence":[..]}` of `rows`.
pub fn list_body(rows: &[EvidenceRow]) -> Value {
    json!({ "evidence": rows.iter().map(EvidenceRow::entry).collect::<Vec<_>>() })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_paths_need_a_repo_and_a_path() {
        assert_eq!(
            split_repo_path("/r/a/b.txt"),
            Some(("r".into(), "a/b.txt".into()))
        );
        assert_eq!(split_repo_path("r"), None);
        assert_eq!(split_repo_path("r/"), None);
        assert_eq!(split_repo_path("/x"), None);
    }

    #[test]
    fn selectors_have_repo_path_and_name() {
        assert_eq!(
            parse_selector("r/a/b.txt/promotion-1.json"),
            Some(("r".into(), "a/b.txt".into(), "promotion-1.json".into()))
        );
        assert_eq!(parse_selector("x"), None);
        assert_eq!(parse_selector("r/a"), None);
        assert_eq!(parse_selector("r//n"), None);
    }

    #[test]
    fn search_filters() {
        assert_eq!(
            subject_filter(Some("rb/1"), Some("release-bundle.json.evd")),
            SubjectFilter::Exact("rb/1/release-bundle.json.evd".into())
        );
        assert_eq!(
            subject_filter(None, Some("f.txt")),
            SubjectFilter::Exact("f.txt".into())
        );
        assert_eq!(
            subject_filter(Some("/a_b/"), Some("")),
            SubjectFilter::Under("a\\_b/%".into())
        );
        assert_eq!(subject_filter(None, None), SubjectFilter::All);
        assert_eq!(
            crate::api::handlers::escape_like_literal("50%\\_"),
            "50\\%\\\\\\_"
        );
    }

    #[test]
    fn evidence_files_live_under_the_evidence_folder() {
        assert_eq!(
            evidence_path("rb/1/release-bundle.json.evd", "promotion-5.json", None),
            ".evidence/rb/1/release-bundle.json.evd/promotion-5.json"
        );
        assert_eq!(
            evidence_path(
                "rb/1/release-bundle.json.evd",
                "release-bundle.json.evd",
                Some(sign::EVIDENCE_SELECTOR)
            ),
            "rb/1/release-bundle.json.evd"
        );
        assert_eq!(promotion_name(42), "promotion-42.json");
    }

    #[test]
    fn slugs_drop_host_and_version() {
        assert_eq!(predicate_slug(PROMOTION_PREDICATE_TYPE), "promotion");
        assert_eq!(predicate_slug(sign::PREDICATE_TYPE), "release-bundle");
        assert_eq!(predicate_slug("https://x.io/a/build"), "build");
        assert_eq!(predicate_slug("plain"), "plain");
        assert_eq!(predicate_slug("https://x.io"), "");
    }

    fn facts<'a>(included: &'a [String], excluded: &'a [String]) -> PromotionFacts<'a> {
        PromotionFacts {
            repository_key: "release-bundles-v2",
            name: "rb",
            version: "1",
            stage: "PROD",
            source_environment: Some("DEV"),
            operation: "copy",
            included,
            excluded,
            created_by: "admin",
            millis: 0,
        }
    }

    #[test]
    fn promotion_statement_names_the_manifest() {
        let inc = vec!["t".to_string()];
        let p = promotion_predicate(&facts(&inc, &[]));
        assert_eq!(p["stage"], "PROD");
        assert_eq!(p["source_environment"], "DEV");
        assert_eq!(p["included_repository_keys"][0], "t");
        assert_eq!(p["promoted_at"], "1970-01-01T00:00:00.000Z");
        let s = single_subject_statement(
            "release-bundles-v2",
            "rb/1/release-bundle.json.evd",
            "ab",
            PROMOTION_PREDICATE_TYPE,
            &p,
            "admin",
            "now",
        );
        assert_eq!(s["_type"], sign::STATEMENT_TYPE);
        assert_eq!(s["subject"][0]["name"], "release-bundle.json.evd");
        assert_eq!(
            s["subject"][0]["uri"],
            "release-bundles-v2/rb/1/release-bundle.json.evd"
        );
        assert_eq!(s["subject"][0]["digest"]["sha256"], "ab");
        assert_eq!(s["predicateType"], PROMOTION_PREDICATE_TYPE);
        assert_eq!(s["createdBy"], "admin");
    }

    fn row(selector: Option<&str>, bundle: bool) -> EvidenceRow {
        EvidenceRow {
            id: "e".repeat(64),
            subject_repository_key: "release-bundles-v2".into(),
            subject_path: "rb/1/release-bundle.json.evd".into(),
            subject_sha256: Some("ab".into()),
            name: "promotion-7.json".into(),
            predicate_type: PROMOTION_PREDICATE_TYPE.into(),
            selector: selector.map(str::to_string),
            created_by: "admin".into(),
            created_at: chrono::DateTime::from_timestamp_millis(7).unwrap(),
            bundle_name: bundle.then(|| "rb".to_string()),
            bundle_version: bundle.then(|| "1".to_string()),
        }
    }

    #[test]
    fn entries_carry_uri_sha_and_subject() {
        let e = row(Some("promotion-7"), true).entry();
        assert_eq!(e["repository"], "release-bundles-v2");
        assert_eq!(
            e["uri"],
            "release-bundles-v2/.evidence/rb/1/release-bundle.json.evd/promotion-7.json"
        );
        assert_eq!(e["sha256"], "e".repeat(64));
        assert_eq!(e["created_at"], "1970-01-01T00:00:00.007Z");
        assert_eq!(e["subject"]["name"], "rb");
        assert_eq!(e["subject"]["version"], "1");
        let plain = row(None, false).subject();
        assert_eq!(plain["name"], "release-bundle.json.evd");
        assert!(plain["version"].is_null());
        let body = list_body(&[row(None, false)]);
        assert_eq!(body["evidence"].as_array().unwrap().len(), 1);
        assert_eq!(list_body(&[]), json!({"evidence": []}));
    }

    fn prepare_req() -> Value {
        json!({
            "subject": {"subject_type": "artifact", "repo_path": "r/a/pe.txt"},
            "predicate_type": "https://example.com/ep/v1",
            "predicate": {"ok": true},
            "markdown": "# ok",
        })
    }

    #[test]
    fn prepare_parses_a_full_body() {
        let r = parse_prepare(&prepare_req()).unwrap();
        assert_eq!((r.repo.as_str(), r.path.as_str()), ("r", "a/pe.txt"));
        assert_eq!(r.predicate_type, "https://example.com/ep/v1");
        assert_eq!(r.markdown.as_deref(), Some("# ok"));
    }

    #[test]
    fn prepare_refuses_incomplete_bodies() {
        let mut b = prepare_req();
        b["subject"].as_object_mut().unwrap().remove("repo_path");
        assert!(parse_prepare(&b).unwrap_err().contains("repo_path"));
        let mut b = prepare_req();
        b["subject"]["repo_path"] = json!("onlyrepo");
        assert!(parse_prepare(&b).is_err());
        let mut b = prepare_req();
        b["subject"]["subject_type"] = json!("build");
        assert!(parse_prepare(&b).is_err());
        for (k, v) in [
            ("predicate_type", json!("")),
            ("predicate", json!([1])),
            ("markdown", json!(3)),
        ] {
            let mut b = prepare_req();
            b[k] = v;
            assert!(parse_prepare(&b).is_err(), "{k}");
        }
        assert!(parse_prepare(&json!({})).is_err());
        let mut b = prepare_req();
        b.as_object_mut().unwrap().remove("markdown");
        assert_eq!(parse_prepare(&b).unwrap().markdown, None);
    }

    #[test]
    fn prepare_body_carries_an_unsigned_statement() {
        use base64::Engine as _;
        let r = parse_prepare(&prepare_req()).unwrap();
        let body = prepare_body(&r, "abc", "admin", "2026-01-01T00:00:00.000Z");
        assert_eq!(body["post_url"], "/evidence/api/v1/subject/r/a/pe.txt");
        assert_eq!(body["dsse_payload_type"], "application/vnd.in-toto+json");
        let raw = base64::engine::general_purpose::STANDARD
            .decode(body["dsse_payload"].as_str().unwrap())
            .unwrap();
        let st: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(st["_type"], "https://in-toto.io/Statement/v1");
        assert_eq!(st["subject"][0]["digest"]["sha256"], "abc");
        assert_eq!(st["predicateType"], "https://example.com/ep/v1");
        assert_eq!(st["predicate"]["ok"], true);
        assert_eq!(st["markdown"], "# ok");
        assert_eq!(st["createdBy"], "admin");
        assert!(!st["createdAt"].as_str().unwrap().is_empty());
    }
}
