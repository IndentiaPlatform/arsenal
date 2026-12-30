//! NuGet push on the Artifactory URL (compat/PLAN-core.md 6.9;
//! REQ-AF-BUILDS-029): `PUT /artifactory/api/nuget/<key>` (and the
//! `<key>/api/v2/package` address the `nuget push` client builds from it).
//!
//! Artifactory stores a pushed package at the repository root as
//! `<Id>.<Version>.nupkg`, the id in the `.nuspec`'s casing. A repository
//! with `enableNormalizedVersion` stores it under the normalized version
//! ([`normalize_nuget_version`]); any other keeps the version as pushed.
//! The native push handler lays packages out as `<id>/<version>/...` in
//! lowercase, so the package is deployed as an ordinary file through the
//! compat content `PUT` instead, which applies the same permission,
//! include/exclude and virtual-deploy rules as any other deploy.
//!
//! The body (multipart's first file part, or the raw `.nupkg`) is spooled to
//! a scratch file under the upload limit, never buffered in memory.

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use futures::StreamExt;
use tokio::io::AsyncWriteExt;

use crate::api::middleware::auth::{extract_token, try_resolve_auth_outcome, AuthOutcome};
use crate::api::SharedState;
use crate::compat::auth::CompatAuthState;
use crate::compat::error::ArtifactoryError;
use crate::compat::npm_api::refusal;

/// The repository key of a push (the part after `api/nuget/`), else `None`.
pub fn push_key(method: &Method, path: &str) -> Option<String> {
    if *method != Method::PUT {
        return None;
    }
    let path = path.trim_end_matches('/');
    let key = path.strip_suffix("/api/v2/package").unwrap_or(path);
    (!key.is_empty() && !key.contains('/')).then(|| key.to_string())
}

/// NuGet's normalized form of `version`: build metadata dropped, numeric
/// segments without leading zeros, at least three of them, and a fourth
/// segment only when it is not `0`. The pre-release label is kept. A version
/// whose release part is not 1-4 numeric segments is returned unchanged.
pub fn normalize_nuget_version(version: &str) -> String {
    let no_meta = version.split('+').next().unwrap_or(version);
    let (release, pre) = match no_meta.split_once('-') {
        Some((r, p)) => (r, Some(p)),
        None => (no_meta, None),
    };
    let parts: Option<Vec<u64>> = release
        .split('.')
        .map(|s| {
            (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse().ok())
                .flatten()
        })
        .collect();
    let Some(mut parts) = parts.filter(|p| (1..=4).contains(&p.len())) else {
        return version.to_string();
    };
    while parts.len() < 3 {
        parts.push(0);
    }
    if parts.len() == 4 && parts[3] == 0 {
        parts.pop();
    }
    let mut out = parts
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".");
    if let Some(p) = pre {
        out.push('-');
        out.push_str(p);
    }
    out
}

/// The text of the first `<tag>` element of `xml` (attributes allowed).
fn tag_text(xml: &str, tag: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = xml[from..].find(&format!("<{tag}")) {
        let start = from + i + tag.len() + 1;
        let rest = &xml[start..];
        if rest.starts_with('>') || rest.starts_with(char::is_whitespace) {
            let open_end = start + rest.find('>')? + 1;
            let close = xml[open_end..].find(&format!("</{tag}>"))?;
            return Some(xml[open_end..open_end + close].trim().to_string());
        }
        from = start;
    }
    None
}

/// `(id, version)` of a `.nuspec` document, both non-empty.
pub fn nuspec_identity(xml: &str) -> Option<(String, String)> {
    let id = tag_text(xml, "id")?;
    let version = tag_text(xml, "version")?;
    (!id.is_empty() && !version.is_empty()).then_some((id, version))
}

/// Whether `s` may be spliced into a root file name.
fn safe_segment(s: &str) -> bool {
    !s.contains(['/', '\\']) && !s.contains("..") && !s.chars().any(char::is_control)
}

/// The stored file name of a package.
pub fn file_name(id: &str, version: &str, normalized: bool) -> Option<String> {
    let version = if normalized {
        normalize_nuget_version(version)
    } else {
        version.to_string()
    };
    (safe_segment(id) && safe_segment(&version)).then(|| format!("{id}.{version}.nupkg"))
}

fn bad_request(message: impl Into<String>) -> Response {
    ArtifactoryError::new(StatusCode::BAD_REQUEST, message).into_response()
}

/// Spool the package body to `file`, under `limit` bytes (0: no limit).
async fn spool(request: Request, file: &std::path::Path, limit: u64) -> Result<u64, Response> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let mut out = tokio::fs::File::create(file).await.map_err(|e| {
        tracing::warn!(error = %e, "nuget push: scratch file not created");
        ArtifactoryError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not stage the package",
        )
        .into_response()
    })?;
    let mut written = 0u64;
    let mut write = |chunk: &[u8]| {
        written += chunk.len() as u64;
        written
    };
    let too_large = || {
        ArtifactoryError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Package exceeds the upload limit",
        )
        .into_response()
    };
    let io_err = |e: std::io::Error| {
        tracing::warn!(error = %e, "nuget push: scratch write failed");
        ArtifactoryError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not stage the package",
        )
        .into_response()
    };
    let body = request.into_body().into_data_stream();
    if content_type.contains("multipart/form-data") {
        let boundary = multer::parse_boundary(&content_type)
            .map_err(|_| bad_request("Missing multipart boundary"))?;
        let mut multipart = multer::Multipart::new(body, boundary);
        let mut field = loop {
            match multipart.next_field().await {
                Ok(Some(f)) if f.file_name().is_some() => break f,
                Ok(Some(_)) => continue,
                Ok(None) => return Err(bad_request("No package in the multipart body")),
                Err(e) => return Err(bad_request(format!("Invalid multipart body: {e}"))),
            }
        };
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| bad_request(format!("Invalid multipart body: {e}")))?
        {
            if limit > 0 && write(&chunk) > limit {
                return Err(too_large());
            }
            out.write_all(&chunk).await.map_err(io_err)?;
        }
    } else {
        let mut body = body;
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| bad_request(format!("Invalid body: {e}")))?;
            if limit > 0 && write(&chunk) > limit {
                return Err(too_large());
            }
            out.write_all(&chunk).await.map_err(io_err)?;
        }
    }
    out.flush().await.map_err(io_err)?;
    Ok(written)
}

/// The `.nuspec` identity of the spooled package.
async fn read_identity(file: std::path::PathBuf) -> Option<(String, String)> {
    let bytes = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(file).ok()?;
        crate::util::bounded_archive::read_metadata_from_zip(f, |name| {
            !name.contains('/') && name.to_ascii_lowercase().ends_with(".nuspec")
        })
        .ok()
        .flatten()
    })
    .await
    .ok()
    .flatten()?;
    nuspec_identity(&String::from_utf8_lossy(&bytes))
}

/// Whether the repository normalizes pushed versions.
async fn normalizes(state: &SharedState, key: &str) -> bool {
    arsenal_store::query_scalar::<_, Option<bool>>(
        "SELECT (c.config->>'enableNormalizedVersion')::boolean FROM compat_repo_config c \
         JOIN repositories r ON r.id = c.repository_id WHERE r.key = $1",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
    .flatten()
    .unwrap_or(false)
}

/// Answers `PUT api/nuget/<key>`.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    request: Request,
    key: &str,
) -> Response {
    let path = request.uri().path().to_string();
    // An anonymous caller, a bad credential and a token without the
    // write scope for the repository are refused before the body is spooled
    // and unzipped (minor finding of the wave-core review); the deploy
    // below makes the full (path-scoped) permission decision.
    let user =
        match try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await {
            AuthOutcome::Resolved(user) => user,
            outcome => return refusal(&path, outcome),
        };
    let repo = urlencoding::decode(key)
        .map(|k| k.into_owned())
        .unwrap_or_else(|_| key.to_string());
    let repo_id: Option<uuid::Uuid> =
        arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
            .bind(&repo)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    if repo_id
        .is_some_and(|id| !crate::compat::auth::token_allows(&user, "write:artifacts", Some(id)))
    {
        return ArtifactoryError::forbidden(format!(
            "Not enough permissions to deploy to '{repo}'"
        ))
        .into_response();
    }
    let scratch = match tempfile::NamedTempFile::new() {
        Ok(f) => f.into_temp_path(),
        Err(e) => {
            tracing::warn!(error = %e, "nuget push: scratch file not created");
            return ArtifactoryError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not stage the package",
            )
            .into_response();
        }
    };
    let (mut parts, body) = request.into_parts();
    let staged = Request::from_parts(parts.clone(), body);
    let size = match spool(staged, &scratch, state.config.max_upload_size_bytes).await {
        Ok(0) => return bad_request("Empty package body"),
        Ok(n) => n,
        Err(r) => return r,
    };
    let Some((id, version)) = read_identity(scratch.to_path_buf()).await else {
        return bad_request("Failed to read .nuspec from package");
    };
    let Some(name) = file_name(&id, &version, normalizes(state, &repo).await) else {
        return bad_request("Invalid package id or version");
    };
    let file = match tokio::fs::File::open(&scratch).await {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, "nuget push: scratch file not reopened");
            return ArtifactoryError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not stage the package",
            )
            .into_response();
        }
    };
    parts.method = Method::PUT;
    parts.headers.remove(header::TRANSFER_ENCODING);
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
    let deploy = Request::from_parts(parts, body);
    let encoded = urlencoding::encode(&name).into_owned();
    let response =
        crate::compat::content::content(state, auth, native, deploy, key, &encoded).await;
    drop(scratch);
    if response.status().is_success() {
        StatusCode::CREATED.into_response()
    } else {
        response
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_push_routes() {
        assert_eq!(push_key(&Method::PUT, "nu").as_deref(), Some("nu"));
        assert_eq!(push_key(&Method::PUT, "nu/").as_deref(), Some("nu"));
        assert_eq!(
            push_key(&Method::PUT, "nu/api/v2/package").as_deref(),
            Some("nu")
        );
        assert_eq!(
            push_key(&Method::PUT, "nu/api/v2/package/").as_deref(),
            Some("nu")
        );
        assert_eq!(push_key(&Method::GET, "nu"), None);
        assert_eq!(push_key(&Method::PUT, ""), None);
        assert_eq!(push_key(&Method::PUT, "nu/FindPackagesById()"), None);
    }

    #[test]
    fn normalizes_versions() {
        assert_eq!(normalize_nuget_version("1.0"), "1.0.0");
        assert_eq!(normalize_nuget_version("1"), "1.0.0");
        assert_eq!(normalize_nuget_version("2.0.0.0"), "2.0.0");
        assert_eq!(normalize_nuget_version("2.0.0.1"), "2.0.0.1");
        assert_eq!(normalize_nuget_version("3.0.0+meta.1"), "3.0.0");
        assert_eq!(normalize_nuget_version("04.05.06"), "4.5.6");
        assert_eq!(normalize_nuget_version("1.0-Beta.01"), "1.0.0-Beta.01");
        assert_eq!(normalize_nuget_version("1.0.0-rc+b"), "1.0.0-rc");
        assert_eq!(normalize_nuget_version("1.x"), "1.x");
        assert_eq!(normalize_nuget_version("1.2.3.4.5"), "1.2.3.4.5");
    }

    #[test]
    fn reads_the_nuspec_identity() {
        let xml = r#"<?xml version="1.0"?><package xmlns="x"><metadata>
            <identifier>no</identifier><id>Ep.Afb</id>
            <version >04.05.06</version><authors>ep</authors></metadata></package>"#;
        assert_eq!(
            nuspec_identity(xml),
            Some(("Ep.Afb".to_string(), "04.05.06".to_string()))
        );
        assert_eq!(nuspec_identity("<package><id>X</id></package>"), None);
        assert_eq!(nuspec_identity("<id></id><version>1</version>"), None);
    }

    #[test]
    fn file_names_keep_or_normalize_the_version() {
        assert_eq!(
            file_name("Ep.Afb", "3.0.0+meta.1", false).as_deref(),
            Some("Ep.Afb.3.0.0+meta.1.nupkg")
        );
        assert_eq!(
            file_name("Ep.Afb", "3.0.0+meta.1", true).as_deref(),
            Some("Ep.Afb.3.0.0.nupkg")
        );
        assert_eq!(file_name("../x", "1.0", false), None);
        assert_eq!(file_name("a/b", "1.0", false), None);
        assert_eq!(file_name("a", "1/0", true), None);
    }
}
