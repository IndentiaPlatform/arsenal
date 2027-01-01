//! Pub package metadata under `/artifactory/api/pub/<key>/api/packages/...`
//! (compat/PLAN-core.md 6.8; REQ-AF-BUILDS-028).
//!
//! Artifactory indexes a Pub archive by the `pubspec.yaml` inside it, wherever
//! it was deployed (`<key>/<name>/<name>-<version>.tar.gz` with a plain PUT),
//! and lists a package's versions in SemVer 2 precedence order (numeric
//! pre-release identifiers compare as numbers: `beta.2` before `beta.10`;
//! build metadata does not order). `latest` is the highest version, also when
//! that is a pre-release.
//!
//! The native `pub_registry` handler only knows archives uploaded through its
//! own upload flow and orders them by upload time. This module answers
//! `GET|HEAD api/packages/<name>` and `api/packages/<name>/versions/<v>` for a
//! readable Pub local (or a virtual's readable local members) from the stored
//! archives' pubspecs; when no stored archive names the package (a remote, a
//! virtual over remotes) the request goes to the native handler. Every other
//! `api/pub/<key>/...` path is forwarded to the native `/pub/<key>/...`.

use std::cmp::Ordering;

use axum::{
    body::Body,
    extract::{FromRequestParts, Request},
    http::{header, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use futures::TryStreamExt;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::extractors::RequestBaseUrl;
use crate::api::middleware::auth::AuthExtension;
use crate::api::middleware::auth::{extract_token, try_resolve_auth_outcome, AuthOutcome};
use crate::api::SharedState;
use crate::compat::auth::{readable_repo_ids, CompatAuthState};
use crate::compat::content::forward_native;
use crate::compat::error::ArtifactoryError;
use crate::compat::npm_api::refusal;
use crate::models::repository::RepositoryVisibility;
use crate::storage::StorageLocation;

/// Archives larger than this are not opened to read their pubspec.
const MAX_ARCHIVE_BYTES: i64 = 64 * 1024 * 1024;
/// At most this many candidate archives are read for one package.
const MAX_CANDIDATES: i64 = 1000;
const PUB_JSON: &str = "application/vnd.pub.v2+json";

/// A Pub metadata request this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `api/packages/<name>`.
    Package { name: String },
    /// `api/packages/<name>/versions/<version>`.
    Version { name: String, version: String },
}

/// Split `<key>/<rest>` (the part after `api/pub/`, still encoded); `None`
/// when there is no key.
pub fn split(path: &str) -> Option<(&str, &str)> {
    let (key, rest) = path.split_once('/').unwrap_or((path, ""));
    (!key.is_empty()).then_some((key, rest))
}

/// Classify the part after `api/pub/<key>/`.
pub fn classify(method: &Method, rest: &str) -> Option<Op> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let segs: Vec<&str> = rest.strip_prefix("api/packages/")?.split('/').collect();
    match segs.as_slice() {
        [name] if valid(name) => Some(Op::Package { name: decode(name) }),
        [name, "versions", version] if valid(name) && valid(version) && *version != "new" => {
            Some(Op::Version {
                name: decode(name),
                version: decode(version),
            })
        }
        _ => None,
    }
}

fn valid(seg: &str) -> bool {
    let d = decode(seg);
    !d.is_empty() && d != "." && d != ".." && !d.contains(['/', '\\'])
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

/// SemVer 2 precedence of two Pub versions; a version that is not SemVer
/// sorts before every SemVer one (then by text), so the highest is always a
/// real version.
pub fn compare(a: &str, b: &str) -> Ordering {
    match (semver::Version::parse(a), semver::Version::parse(b)) {
        (Ok(x), Ok(y)) => x.cmp_precedence(&y).then_with(|| a.cmp(b)),
        (Err(_), Ok(_)) => Ordering::Less,
        (Ok(_), Err(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

/// One stored version of a package.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub version: String,
    pub archive_url: String,
    pub sha256: String,
    pub pubspec: Value,
}

impl Entry {
    fn json(&self) -> Value {
        json!({
            "version": self.version,
            "archive_url": self.archive_url,
            "archive_sha256": self.sha256,
            "pubspec": self.pubspec,
        })
    }
}

/// Keep the first entry of each version and order them by SemVer precedence.
pub fn order(entries: Vec<Entry>) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::with_capacity(entries.len());
    for e in entries {
        if !out.iter().any(|o| o.version == e.version) {
            out.push(e);
        }
    }
    out.sort_by(|a, b| compare(&a.version, &b.version));
    out
}

/// The package document: `versions[]` ascending, `latest` the highest.
pub fn package_doc(name: &str, entries: &[Entry]) -> Value {
    json!({
        "name": name,
        "latest": entries.last().map(Entry::json).unwrap_or(Value::Null),
        "versions": entries.iter().map(Entry::json).collect::<Vec<_>>(),
    })
}

/// The version document.
pub fn version_doc(name: &str, e: &Entry) -> Value {
    let mut doc = e.json();
    doc["name"] = Value::String(name.to_string());
    doc
}

/// `(name, version)` of a parsed pubspec.
pub fn identity(pubspec: &Value) -> Option<(String, String)> {
    let name = pubspec.get("name")?.as_str()?.to_string();
    let version = match pubspec.get("version")? {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    Some((name, version))
}

/// Parse a `pubspec.yaml` body into JSON.
pub fn parse_pubspec(body: &[u8]) -> Option<Value> {
    let yaml: serde_yaml::Value = serde_yaml::from_slice(body).ok()?;
    serde_json::to_value(yaml).ok().filter(Value::is_object)
}

/// Serve `api/pub/<key>/<rest>`.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    request: Request,
    key: &str,
    rest: &str,
) -> Response {
    match answer(state, auth, request, key, rest).await {
        Ok(response) => response,
        Err(request) => forward_native(native, *request, &format!("/pub/{key}/{rest}")).await,
    }
}

/// The package or version document of `api/pub/<key>/<rest>` built from
/// the stored archives; the request back when this module does not answer
/// it (another path, a remote, nothing stored), for the caller's own
/// forward (`formats::api` rewrites the native document's URLs).
pub async fn answer(
    state: &SharedState,
    auth: &CompatAuthState,
    request: Request,
    key: &str,
    rest: &str,
) -> Result<Response, Box<Request>> {
    let Some(op) = classify(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let path = request.uri().path().to_string();
    let user =
        match try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await {
            AuthOutcome::Resolved(user) => Some(user),
            AuthOutcome::NoCredential => None,
            outcome => return Ok(refusal(&path, outcome)),
        };
    let (mut parts, body) = request.into_parts();
    let base = RequestBaseUrl::from_request_parts(&mut parts, &())
        .await
        .map(|b| b.as_str().trim_end_matches('/').to_string())
        .unwrap_or_default();
    let request = Request::from_parts(parts, body);
    let name = match &op {
        Op::Package { name } | Op::Version { name, .. } => name.clone(),
    };
    let api_base = format!("{base}/artifactory/api/pub/{key}");
    let entries = match stored_versions(state, user.as_ref(), &decode(key), &name, &api_base).await
    {
        Ok(Some(e)) if !e.is_empty() => e,
        Ok(_) => return Err(Box::new(request)),
        Err(r) => return Ok(r),
    };
    let doc = match op {
        Op::Package { name } => package_doc(&name, &entries),
        Op::Version { name, version } => match entries.iter().find(|e| e.version == version) {
            Some(e) => version_doc(&name, e),
            None => return Err(Box::new(request)),
        },
    };
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, PUB_JSON)],
        Body::from(doc.to_string()),
    )
        .into_response())
}

/// The archive URL of `version` of package `name` below the pub API base
/// of the requested repository, `<af>/api/pub/<key>` (the shape the pub
/// client downloads with its hosted-URL token, REQ-AF-FORMATS-LANG-023/024).
pub fn archive_url(api_base: &str, name: &str, version: &str) -> String {
    format!("{api_base}/packages/{name}/versions/{version}.tar.gz")
}

#[derive(arsenal_store::FromRow)]
struct Candidate {
    id: Uuid,
    repo_key: String,
    path: String,
    storage_key: String,
    size_bytes: i64,
    sha256: String,
    version: Option<String>,
    pubspec: Option<Value>,
    backend: String,
    storage_path: String,
}

/// The stored versions of `name` in Pub repository `repo` (or its readable
/// local members): `Ok(None)` when it is not a readable Pub local/virtual.
/// `api_base` is the pub API base the archive URLs hang below.
async fn stored_versions(
    state: &SharedState,
    user: Option<&AuthExtension>,
    repo: &str,
    name: &str,
    api_base: &str,
) -> Result<Option<Vec<Entry>>, Response> {
    let row: Option<(Uuid, String, String, RepositoryVisibility)> = arsenal_store::query_as(
        "SELECT id, repo_type::text, format::text, visibility FROM repositories WHERE key = $1",
    )
    .bind(repo)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((id, repo_type, format, visibility)) = row else {
        return Ok(None);
    };
    let readable = readable_repo_ids(state, user, &[(id, visibility)])
        .await
        .map(|ids| ids.contains(&id))
        .unwrap_or(false);
    if !readable {
        return Err(ArtifactoryError::not_found("Not Found").into_response());
    }
    if format != "pub" {
        return Ok(None);
    }
    let scope: Vec<Uuid> = match repo_type.as_str() {
        "local" | "staging" => vec![id],
        "virtual" => {
            let members: Vec<(Uuid, RepositoryVisibility)> = arsenal_store::query_as(
                "SELECT r.id, r.visibility FROM virtual_repo_members m \
                 JOIN repositories r ON r.id = m.member_repo_id \
                 WHERE m.virtual_repo_id = $1 AND r.repo_type::text IN ('local', 'staging') \
                 ORDER BY m.priority",
            )
            .bind(id)
            .fetch_all(&state.db)
            .await
            .unwrap_or_default();
            let visible = readable_repo_ids(state, user, &members)
                .await
                .unwrap_or_default();
            members
                .into_iter()
                .map(|(m, _)| m)
                .filter(|m| visible.contains(m))
                .collect()
        }
        _ => return Ok(None),
    };
    if scope.is_empty() {
        return Ok(None);
    }
    let candidates: Vec<Candidate> = arsenal_store::query_as(
        "SELECT a.id, r.key AS repo_key, a.path, a.storage_key, a.size_bytes, \
                a.checksum_sha256::text AS sha256, a.version, \
                am.metadata->'pubspec' AS pubspec, \
                r.storage_backend AS backend, r.storage_path \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = ANY($1) AND a.is_deleted = false \
           AND (LOWER(a.name) = LOWER($2) \
                OR (LOWER(a.name) LIKE LOWER($4) || '-%' ESCAPE '\\' AND LOWER(a.path) LIKE '%.tar.gz')) \
         ORDER BY array_position($1, a.repository_id), a.created_at DESC \
         LIMIT $3",
    )
    .bind(&scope)
    .bind(name)
    .bind(MAX_CANDIDATES)
    // The package name is matched literally: `_` is common in Pub names.
    .bind(crate::api::handlers::escape_like_literal(name))
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let mut entries = Vec::new();
    for c in candidates {
        let pubspec = match (&c.pubspec, &c.version) {
            (Some(p), Some(_)) if p.is_object() => Some(p.clone()),
            _ => read_pubspec(state, &c).await,
        };
        let Some(pubspec) = pubspec else { continue };
        let Some((n, v)) = identity(&pubspec) else {
            continue;
        };
        if !n.eq_ignore_ascii_case(name) {
            continue;
        }
        let version = c
            .version
            .clone()
            .filter(|_| c.pubspec.is_some())
            .unwrap_or(v);
        tracing::trace!(artifact = %c.id, repo = %c.repo_key, path = %c.path, %version, "pub version");
        entries.push(Entry {
            archive_url: archive_url(api_base, &n, &version),
            version,
            sha256: c.sha256.trim().to_string(),
            pubspec,
        });
    }
    Ok(Some(order(entries)))
}

/// Read `pubspec.yaml` out of a stored archive, streaming it through the
/// bounded tar.gz reader on a blocking thread.
async fn read_pubspec(state: &SharedState, c: &Candidate) -> Option<Value> {
    if c.size_bytes > MAX_ARCHIVE_BYTES {
        return None;
    }
    let storage = state
        .storage_for_repo(&StorageLocation {
            backend: c.backend.clone(),
            path: c.storage_path.clone(),
        })
        .ok()?;
    let stream = storage
        .get_stream(&c.storage_key)
        .await
        .ok()?
        .map_err(|e| std::io::Error::other(e.to_string()));
    let reader = tokio_util::io::SyncIoBridge::new(tokio_util::io::StreamReader::new(stream));
    let body = tokio::task::spawn_blocking(move || {
        crate::util::bounded_archive::read_metadata_from_tar_gz(reader, |p| {
            p.file_name().is_some_and(|n| n == "pubspec.yaml") && p.components().count() <= 2
        })
    })
    .await
    .ok()?
    .ok()??;
    parse_pubspec(&body)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn e(v: &str) -> Entry {
        Entry {
            version: v.into(),
            archive_url: format!("u/{v}"),
            sha256: "s".into(),
            pubspec: json!({"name": "p", "version": v}),
        }
    }

    #[test]
    fn classifies_package_and_version_documents() {
        assert_eq!(split("l/api/packages/p"), Some(("l", "api/packages/p")));
        assert_eq!(split("l"), Some(("l", "")));
        assert_eq!(split("/x"), None);
        assert_eq!(
            classify(&Method::GET, "api/packages/p"),
            Some(Op::Package { name: "p".into() })
        );
        assert_eq!(
            classify(&Method::HEAD, "api/packages/p/versions/1.0.1%2Bbuild.7"),
            Some(Op::Version {
                name: "p".into(),
                version: "1.0.1+build.7".into()
            })
        );
        assert_eq!(classify(&Method::GET, "api/packages/versions/new"), None);
        assert_eq!(classify(&Method::POST, "api/packages/p"), None);
        assert_eq!(classify(&Method::GET, "api/packages/p/x/y"), None);
        assert_eq!(classify(&Method::GET, "api/packages/.."), None);
        assert_eq!(
            classify(&Method::GET, "packages/p/versions/1.0.tar.gz"),
            None
        );
    }

    #[test]
    fn semver_precedence_orders_numeric_prerelease_and_ignores_build() {
        let got: Vec<String> = order(
            [
                "1.1.0-beta.10",
                "1.0.0",
                "1.1.0-beta.2",
                "1.0.1+build.7",
                "1.0.0",
            ]
            .iter()
            .map(|v| e(v))
            .collect(),
        )
        .into_iter()
        .map(|e| e.version)
        .collect();
        assert_eq!(
            got,
            ["1.0.0", "1.0.1+build.7", "1.1.0-beta.2", "1.1.0-beta.10"]
        );
        assert_eq!(compare("1.0.0-rc.1", "1.0.0"), Ordering::Less);
        assert_eq!(compare("junk", "0.0.1"), Ordering::Less);
        assert_eq!(compare("a", "b"), Ordering::Less);
        assert_eq!(compare("1.0.0+a", "1.0.0+b"), Ordering::Less);
    }

    #[test]
    fn archive_urls_hang_below_the_pub_api_base() {
        assert_eq!(
            archive_url("http://h/artifactory/api/pub/p", "a", "1.0.0+b.1"),
            "http://h/artifactory/api/pub/p/packages/a/versions/1.0.0+b.1.tar.gz"
        );
    }

    #[test]
    fn latest_is_the_highest_even_a_prerelease() {
        let entries = order(vec![e("1.0.0"), e("1.1.0-beta.10"), e("1.1.0-beta.2")]);
        let doc = package_doc("p", &entries);
        assert_eq!(doc["latest"]["version"], "1.1.0-beta.10");
        assert_eq!(doc["versions"][0]["version"], "1.0.0");
        assert_eq!(doc["name"], "p");
        assert_eq!(package_doc("p", &[])["latest"], Value::Null);
        let v = version_doc("p", &entries[0]);
        assert_eq!(v["name"], "p");
        assert_eq!(v["archive_url"], "u/1.0.0");
        assert_eq!(v["archive_sha256"], "s");
    }

    #[test]
    fn pubspec_identity() {
        let p = parse_pubspec(b"name: p\nversion: 1.0.1+build.7\ndescription: d\n").unwrap();
        assert_eq!(identity(&p), Some(("p".into(), "1.0.1+build.7".into())));
        let n = parse_pubspec(b"name: p\nversion: 1.5\n").unwrap();
        assert_eq!(identity(&n), Some(("p".into(), "1.5".into())));
        assert_eq!(parse_pubspec(b"- a\n- b\n"), None);
        assert_eq!(parse_pubspec(b": : :\n\t"), None);
        assert_eq!(identity(&json!({"name": "p"})), None);
    }
}
