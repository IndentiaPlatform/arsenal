//! `GET $RB/search-by-artifact?sha256=|artifact_path=` (task 4.3,
//! REQ-LIFECYCLE-017 and the search part of 047): the live versions holding a
//! file, with their `current_stage` and `release_status`.

use axum::{extract::State, http::Uri, response::IntoResponse, response::Response, Json};
use serde_json::{json, Value};

use super::query::{self, VersionRow};
use super::read::{version_entry, ReadQuery, DEFAULT_LIMIT};
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::authz;
use crate::compat::lifecycle::repo::bundle_repo_key;

/// What a search names: a sha256 and/or a path inside the bundle.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub sha256: Option<String>,
    pub artifact_path: Option<String>,
}

pub const MISSING_PARAMETER: &str = "Either artifact_path or sha256 must be provided";

/// Read `sha256` (lowercased) and `artifact_path` (without a leading `/`);
/// `400` when neither is given.
pub fn parse_search(query: Option<&str>) -> Result<SearchQuery, ArtifactoryError> {
    let mut q = SearchQuery::default();
    for (k, v) in url::form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
        let v = v.trim();
        match k.as_ref() {
            "sha256" if !v.is_empty() => q.sha256 = Some(v.to_ascii_lowercase()),
            "artifact_path" => {
                let p = v.trim_start_matches('/');
                if !p.is_empty() {
                    q.artifact_path = Some(p.to_string());
                }
            }
            _ => {}
        }
    }
    if q.sha256.is_none() && q.artifact_path.is_none() {
        return Err(ArtifactoryError::bad_request(MISSING_PARAMETER));
    }
    Ok(q)
}

/// The answer: one page of matching versions.
pub fn search_body(rows: &[VersionRow], offset: usize, limit: usize) -> Value {
    let list: Vec<Value> = rows
        .iter()
        .skip(offset)
        .take(limit)
        .map(|r| {
            let mut v = version_entry(r);
            v["origin"] = json!("local");
            v
        })
        .collect();
    json!({ "release_bundles": list, "total": rows.len(), "offset": offset, "limit": limit })
}

/// The rows of `rows` whose bundle repository is in `readable`.
pub fn readable_rows(
    rows: Vec<VersionRow>,
    readable: &std::collections::BTreeSet<String>,
) -> Vec<VersionRow> {
    rows.into_iter()
        .filter(|r| readable.contains(&r.repository_key))
        .collect()
}

/// `GET $RB/search-by-artifact[?project=&limit=&offset=]`.
pub async fn search(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    uri: Uri,
) -> Response {
    let s = match parse_search(uri.query()) {
        Ok(s) => s,
        Err(e) => return e.into_response(),
    };
    let q = ReadQuery::parse(uri.query());
    let repo = q.project.as_deref().map(|p| bundle_repo_key(Some(p)));
    match query::versions_with_file(
        &state.db,
        s.sha256.as_deref(),
        s.artifact_path.as_deref(),
        repo.as_deref(),
    )
    .await
    {
        Ok(rows) => {
            // Only versions of bundle repositories the caller may read
            // (finding 5 of the wave review).
            let keys: Vec<String> = rows.iter().map(|r| r.repository_key.clone()).collect();
            let readable = match authz::readable_keys(&state, &user, &keys).await {
                Ok(r) => r,
                Err(e) => return e.into_response(),
            };
            let rows = readable_rows(rows, &readable);
            Json(search_body(&rows, q.offset, q.limit_or(DEFAULT_LIMIT))).into_response()
        }
        Err(e) => ArtifactoryError::from(e).into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_readable_bundle_repositories_are_listed() {
        let row = |key: &str| VersionRow {
            id: uuid::Uuid::nil(),
            repository_key: key.into(),
            project_key: None,
            name: "n".into(),
            version: "1".into(),
            status: "COMPLETED".into(),
            release_status: "PRE_RELEASE".into(),
            current_stage: None,
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: 0,
        };
        let readable = ["a".to_string()].into_iter().collect();
        let kept = readable_rows(vec![row("a"), row("b"), row("a")], &readable);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|r| r.repository_key == "a"));
    }

    #[test]
    fn search_needs_a_sha256_or_a_path() {
        for bad in [
            None,
            Some(""),
            Some("sha256=&artifact_path=/"),
            Some("limit=3"),
        ] {
            let e = parse_search(bad).unwrap_err();
            assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
            assert_eq!(e.body()["errors"][0]["message"], MISSING_PARAMETER);
        }
        let q = parse_search(Some("sha256=ABC")).unwrap();
        assert_eq!(q.sha256.as_deref(), Some("abc"));
        let q = parse_search(Some("artifact_path=%2Fbin%2Fapp.txt")).unwrap();
        assert_eq!(q.artifact_path.as_deref(), Some("bin/app.txt"));
        assert!(q.sha256.is_none());
    }

    #[test]
    fn search_body_pages_and_shows_the_stage() {
        let row = |v: &str, stage: Option<&str>| VersionRow {
            id: uuid::Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "n".into(),
            version: v.into(),
            status: "COMPLETED".into(),
            release_status: "RELEASED".into(),
            current_stage: stage.map(Into::into),
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: 0,
        };
        let rows = vec![row("2", Some("PROD")), row("1", None)];
        let b = search_body(&rows, 0, 10);
        assert_eq!(b["total"], 2);
        assert_eq!(b["release_bundles"][0]["current_stage"], "PROD");
        assert_eq!(b["release_bundles"][0]["release_status"], "RELEASED");
        assert_eq!(b["release_bundles"][0]["origin"], "local");
        let b = search_body(&rows, 1, 10);
        assert_eq!(b["release_bundles"][0]["release_bundle_version"], "1");
        assert_eq!(b["offset"], 1);
    }
}
