//! Release bundle version tags (task 3.7; REQ-LIFECYCLE-014, 041).
//!
//! A version carries at most one tag, set at creation (`tag` in the create
//! body, see [`super::model`]) or by `PUT records/<n>/<v>/tag {"tag":...}`
//! (`200`, echoing the tag) and removed by `DELETE records/<n>/<v>/tag`
//! (`204`). `GET records/<n>?tag=` filters by it ([`super::read`]).
//! `?project=<key>` selects the project's bundle repository.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};

use super::create::CreateQuery;
use super::drafts::{live_version, respond, Answer};
use super::model::{decode_segment, validate_tag};
use super::query::VersionRow;
use super::store;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::authz;
use crate::compat::lifecycle::repo;

/// The tag of a `PUT .../tag` body: a non-empty string that passes
/// [`validate_tag`], else `400`.
pub fn parse_tag(body: &[u8]) -> Result<String, ArtifactoryError> {
    let bad = |m: &str| ArtifactoryError::bad_request(m.to_string());
    let v: Value = serde_json::from_slice(body).map_err(|_| bad("Invalid JSON body"))?;
    let tag = match v.get("tag") {
        Some(Value::String(t)) if !t.is_empty() => t.clone(),
        _ => return Err(bad("A non-empty 'tag' string is required")),
    };
    validate_tag(&tag)?;
    Ok(tag)
}

/// The `200` answer of a tag assignment.
pub fn tagged_body(row: &VersionRow, tag: &str) -> Value {
    json!({
        "repository_key": row.repository_key,
        "release_bundle_name": row.name,
        "release_bundle_version": row.version,
        "tag": tag,
    })
}

async fn change(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    name: &str,
    version: &str,
    uri: &Uri,
    tag: Option<&str>,
) -> Result<VersionRow, ArtifactoryError> {
    let q = CreateQuery::parse(uri.query());
    let repo_key = repo::bundle_repo_key(q.project.as_deref());
    authz::require_bundles(state, user, q.project.as_deref(), "write").await?;
    let row = live_version(state, &repo_key, name, version).await?;
    if !store::set_tag(&state.db, row.id, tag).await? {
        return Err(ArtifactoryError::not_found(format!(
            "Release bundle {name}/{version} not found in {repo_key}"
        )));
    }
    Ok(row)
}

async fn do_put(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    name: &str,
    version: &str,
    uri: &Uri,
    body: &[u8],
) -> Answer {
    let tag = parse_tag(body)?;
    let row = change(state, user, name, &decode_segment(version), uri, Some(&tag)).await?;
    Ok((StatusCode::OK, tagged_body(&row, &tag)))
}

/// `PUT records/<n>/<v>/tag[?project=]`.
pub async fn put(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
    body: Bytes,
) -> Response {
    respond(do_put(&state, &user, &name, &version, &uri, &body).await)
}

/// `DELETE records/<n>/<v>/tag[?project=]`: `204`.
pub async fn delete(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    match change(&state, &user, &name, &decode_segment(&version), &uri, None).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn parse_tag_accepts_valid_and_refuses_the_rest() {
        assert_eq!(parse_tag(br#"{"tag":"blue_2.0-x"}"#).unwrap(), "blue_2.0-x");
        assert!(parse_tag(br#"{"tag":"bad tag!"}"#).is_err());
        let long = format!(r#"{{"tag":"{}"}}"#, "t".repeat(129));
        assert!(parse_tag(long.as_bytes()).is_err());
        assert!(parse_tag(br#"{"tag":""}"#).is_err());
        assert!(parse_tag(br#"{"tag":1}"#).is_err());
        assert!(parse_tag(br#"{}"#).is_err());
        assert!(parse_tag(b"not json").is_err());
    }

    #[test]
    fn tagged_body_echoes_the_tag() {
        let row = VersionRow {
            id: Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "rb".into(),
            version: "1".into(),
            status: "COMPLETED".into(),
            release_status: "PRE_RELEASE".into(),
            current_stage: None,
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: 0,
        };
        let b = tagged_body(&row, "t1");
        assert_eq!(b["tag"], "t1");
        assert_eq!(b["release_bundle_version"], "1");
        assert_eq!(b["repository_key"], "release-bundles-v2");
    }
}
