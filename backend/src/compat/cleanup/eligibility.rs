//! `POST $CU/repos/<repo>/validatePackages` (task 8.10, REQ-AF-CLEANUP-019):
//! the UI helper that tells which of the given packages of a repository
//! would qualify for cleanup by last-download age.
//!
//! The request is checked in the documented order: a body that does not
//! parse (also `packages` entries that are not objects) answers the parse
//! error, then a wildcard repository name, the property (`LAST_DOWNLOADED`,
//! any letter case), the threshold (a number `>= 0`, in days) and the
//! packages list (1 to 1000 entries). A valid request answers
//! `{"packages":[...]}` holding the entries that name an existing package
//! (and version, when given) whose last download (its creation when never
//! downloaded) is older than the threshold; unknown packages and
//! repositories give an empty list.

use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
    Json,
};
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Map, Value};

use super::model::CU;
use super::select::{candidates_of_repo, Candidate};
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;

/// The largest packages list accepted.
pub const MAX_PACKAGES: usize = 1000;

/// The only property the helper knows.
const LAST_DOWNLOADED: &str = "LAST_DOWNLOADED";

const PARSE_ERROR: &str = "An error has occurred while attempting to parse the sent JSON";

/// `$CU/repos/:repo/validatePackages`.
pub fn path() -> String {
    format!("{CU}/repos/{{repo}}/validatePackages")
}

/// A checked request: the threshold in days and the package entries.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub threshold_days: f64,
    pub packages: Vec<Map<String, Value>>,
}

/// Check a request body for repository `repo`; the error is the `400`
/// message.
pub fn check(repo: &str, body: &[u8]) -> Result<Request, String> {
    let doc: Value = serde_json::from_slice(body).map_err(|_| PARSE_ERROR.to_string())?;
    let doc = doc.as_object().ok_or_else(|| PARSE_ERROR.to_string())?;
    let packages = match doc.get("packages") {
        None | Some(Value::Null) => None,
        Some(Value::Array(list)) => Some(
            list.iter()
                .map(|e| {
                    e.as_object()
                        .cloned()
                        .ok_or_else(|| PARSE_ERROR.to_string())
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Some(_) => return Err(PARSE_ERROR.into()),
    };
    if repo.contains('*') || repo.contains('?') {
        return Err("Repository name cannot contain wildcards".into());
    }
    let property = match doc.get("property") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) => s.trim(),
        Some(_) => return Err(PARSE_ERROR.into()),
    };
    if property.is_empty() {
        return Err("Property is required".into());
    }
    if !property.eq_ignore_ascii_case(LAST_DOWNLOADED) {
        return Err(format!("Property '{property}' is not a valid property"));
    }
    let threshold_days = doc
        .get("propertyThreshold")
        .and_then(Value::as_f64)
        .filter(|t| *t >= 0.0)
        .ok_or_else(|| "Threshold must be a positive number".to_string())?;
    let packages = packages.ok_or_else(|| "Packages list is required".to_string())?;
    if packages.is_empty() {
        return Err("Packages list must not be empty".into());
    }
    if packages.len() > MAX_PACKAGES {
        return Err(format!("Packages list must not exceed {MAX_PACKAGES}"));
    }
    Ok(Request {
        threshold_days,
        packages,
    })
}

fn text<'a>(entry: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| entry.get(*k).and_then(Value::as_str))
}

/// Whether a package version was last downloaded (created, when never
/// downloaded) more than `days` ago.
fn stale(cand: &Candidate, days: f64, now: DateTime<Utc>) -> bool {
    let last = cand.last_downloaded.unwrap_or(cand.created);
    last < now - Duration::seconds((days * 86_400.0) as i64)
}

/// The entries naming an existing, stale package (and version, when the
/// entry gives one).
pub fn eligible(req: &Request, cands: &[Candidate], now: DateTime<Utc>) -> Vec<Value> {
    req.packages
        .iter()
        .filter(|entry| {
            let Some(name) = text(entry, &["name", "packageName", "package"]) else {
                return false;
            };
            let version = text(entry, &["version", "packageVersion"]);
            let mut versions = cands
                .iter()
                .filter(|c| c.package == name && version.is_none_or(|v| c.version == v))
                .peekable();
            versions.peek().is_some() && versions.all(|c| stale(c, req.threshold_days, now))
        })
        .map(|entry| Value::Object(entry.clone()))
        .collect()
}

/// `POST $CU/repos/<repo>/validatePackages`.
pub async fn validate_packages(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(repo): Path<String>,
    body: Bytes,
) -> Result<Response, ArtifactoryError> {
    let req = check(&repo, &body).map_err(ArtifactoryError::bad_request)?;
    // A repository the caller cannot read answers like one that does not
    // exist: nothing is eligible (finding 5 of the wave review).
    let readable =
        crate::compat::lifecycle::authz::readable_keys(&state, &user, std::slice::from_ref(&repo))
            .await?;
    let cands = if readable.contains(&repo) {
        candidates_of_repo(&state.db, &repo).await?
    } else {
        Vec::new()
    };
    Ok(Json(json!({ "packages": eligible(&req, &cands, Utc::now()) })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn err(repo: &str, body: &str) -> String {
        check(repo, body.as_bytes()).unwrap_err()
    }

    const P: &str = r#"[{"name":"a"}]"#;

    #[test]
    fn property_is_required_and_must_be_last_downloaded() {
        assert_eq!(err("r", "{}"), "Property is required");
        assert_eq!(
            err(
                "r",
                &format!(r#"{{"property":" ","propertyThreshold":1,"packages":{P}}}"#)
            ),
            "Property is required"
        );
        assert_eq!(
            err("r", r#"{"property":"CREATED","propertyThreshold":30}"#),
            "Property 'CREATED' is not a valid property"
        );
        let ok = check(
            "r",
            format!(r#"{{"property":"last_Downloaded","propertyThreshold":0,"packages":{P}}}"#)
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(ok.threshold_days, 0.0);
        assert_eq!(ok.packages.len(), 1);
    }

    #[test]
    fn threshold_must_be_a_non_negative_number() {
        for t in [
            "",
            r#","propertyThreshold":-1"#,
            r#","propertyThreshold":"x""#,
        ] {
            let body = format!(r#"{{"property":"LAST_DOWNLOADED"{t},"packages":{P}}}"#);
            assert_eq!(err("r", &body), "Threshold must be a positive number");
        }
    }

    #[test]
    fn packages_list_bounds() {
        let base = r#"{"property":"LAST_DOWNLOADED","propertyThreshold":30"#;
        assert_eq!(err("r", &format!("{base}}}")), "Packages list is required");
        assert_eq!(
            err("r", &format!(r#"{base},"packages":[]}}"#)),
            "Packages list must not be empty"
        );
        let list = |n: usize| {
            let v: Vec<Value> = (0..n).map(|i| json!({"name": format!("p{i}")})).collect();
            serde_json::to_string(&v).unwrap()
        };
        assert_eq!(
            err("r", &format!(r#"{base},"packages":{}}}"#, list(1001))),
            "Packages list must not exceed 1000"
        );
        assert!(check(
            "r",
            format!(r#"{base},"packages":{}}}"#, list(1000)).as_bytes()
        )
        .is_ok());
        assert_eq!(
            err("r", &format!(r#"{base},"packages":["a"]}}"#)),
            PARSE_ERROR
        );
        assert_eq!(err("r", "nope"), PARSE_ERROR);
    }

    #[test]
    fn wildcard_repository_is_refused() {
        let body =
            format!(r#"{{"property":"LAST_DOWNLOADED","propertyThreshold":30,"packages":{P}}}"#);
        assert_eq!(
            err("afc*", &body),
            "Repository name cannot contain wildcards"
        );
    }

    fn cand(pkg: &str, version: &str, age_days: i64, now: DateTime<Utc>) -> Candidate {
        Candidate {
            repo_key: "r".into(),
            package: pkg.into(),
            version: version.into(),
            lead_path: format!("{pkg}/{version}"),
            delete_paths: vec![],
            created: now - Duration::days(400),
            last_downloaded: Some(now - Duration::days(age_days)),
            properties: Default::default(),
            size: 1,
        }
    }

    #[test]
    fn eligible_lists_existing_stale_packages_only() {
        let now = Utc::now();
        let cands = vec![
            cand("old", "1", 90, now),
            cand("new", "1", 2, now),
            cand("mixed", "1", 90, now),
            cand("mixed", "2", 1, now),
        ];
        let req = Request {
            threshold_days: 30.0,
            packages: [
                json!({"name":"old"}),
                json!({"name":"new"}),
                json!({"name":"mixed"}),
                json!({"name":"mixed","version":"1"}),
                json!({"name":"missing"}),
                json!({"other":"x"}),
            ]
            .into_iter()
            .map(|v| v.as_object().unwrap().clone())
            .collect(),
        };
        let out = eligible(&req, &cands, now);
        assert_eq!(
            out,
            vec![json!({"name":"old"}), json!({"name":"mixed","version":"1"})]
        );
        assert!(eligible(&req, &[], now).is_empty());
    }
}
