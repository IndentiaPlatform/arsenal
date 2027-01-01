//! Helm content under `/repository/<r>/` (REQ-NEXUS-CONTENT-082).
//!
//! The native helm mount serves `index.yaml` with chart urls `charts/<file>`
//! and the charts at `charts/<file>`; a proxy's native handler already
//! fetches a chart from the URL its upstream index named (absolute as is,
//! relative against the remote URL). What Nexus does on top:
//!
//! - chart files sit at the repository root, so `<file>.tgz` is mapped onto
//!   the native `charts/<file>.tgz` and the index names every chart by its
//!   bare file name (`- epchart-0.1.0.tgz`), digests written quoted;
//! - a proxied chart that is not a gzip archive cannot be a chart: `502`, and
//!   the copy the native fill cached is dropped again;
//! - a helm proxy has no upload route: `404`.

use axum::{
    body::Body,
    http::{header, Method, StatusCode},
    response::{IntoResponse, Response},
};

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

/// The magic a gzip stream (every chart archive) starts with.
const GZIP_MAGIC: &[u8] = &[0x1f, 0x8b];

/// The cap on an index read back for its rewrite (the native cap on a
/// buffered upstream index).
const MAX_INDEX: usize = crate::services::proxy_service::LARGE_METADATA_MAX_BYTES;

/// Whether `path` (leading `/`) names a chart archive at the repository root.
pub fn is_chart(path: &str) -> bool {
    path.strip_prefix('/')
        .is_some_and(|f| !f.is_empty() && !f.contains('/') && f.ends_with(".tgz"))
}

/// Whether `path` is the repository index.
pub fn is_index(path: &str) -> bool {
    path == "/index.yaml"
}

/// The native path (below the native mount) of `raw_path` on a helm repository.
pub fn native_path(method: &Method, raw_path: &str) -> String {
    if matches!(*method, Method::GET | Method::HEAD) && super::helm_hosted::is_asset_file(raw_path)
    {
        format!("/charts{raw_path}")
    } else {
        raw_path.to_string()
    }
}

/// `(name, version)` of a chart asset path, `None` for anything else (the
/// index included).
pub fn chart_coordinate(path: &str) -> Option<(String, String)> {
    if !path.ends_with(".tgz") {
        return None;
    }
    let info = crate::formats::helm::HelmHandler::parse_path(path).ok()?;
    Some((info.name?, info.version?))
}

/// One index line in the Nexus form: a `charts/<file>` list item becomes the
/// bare `<file>`, an unquoted digest is quoted.
fn rewrite_line(line: &str) -> String {
    let indent = &line[..line.len() - line.trim_start().len()];
    let body = line.trim_start();
    if let Some(item) = body.strip_prefix("- ") {
        let (q, inner) = match item.chars().next() {
            Some(c @ ('"' | '\'')) if item.len() >= 2 && item.ends_with(c) => {
                (Some(c), &item[1..item.len() - 1])
            }
            _ => (None, item),
        };
        if let Some(file) = inner.strip_prefix("charts/") {
            return match q {
                Some(c) => format!("{indent}- {c}{file}{c}"),
                None => format!("{indent}- {file}"),
            };
        }
        return line.to_string();
    }
    if let Some(value) = body.strip_prefix("digest: ") {
        let v = value.trim();
        if !v.is_empty() && !v.starts_with('"') && !v.starts_with('\'') {
            return format!("{indent}digest: \"{v}\"");
        }
    }
    line.to_string()
}

/// The native index document rewritten to the Nexus form.
pub fn rewrite_index(doc: &str) -> String {
    let mut out: String = doc.lines().map(rewrite_line).collect::<Vec<_>>().join("\n");
    if doc.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Whether `head` (the first bytes of a body) is a gzip stream.
pub fn is_gzip(head: &[u8]) -> bool {
    head.starts_with(GZIP_MAGIC)
}

/// The Nexus answer of a helm read of `path`: the index rewritten, a proxied
/// chart checked to be an archive.
pub(crate) async fn finish_read(
    state: &SharedState,
    repo: &Resolved,
    method: &Method,
    path: &str,
    response: Response,
) -> Response {
    if repo.kind != NexusType::Proxy && matches!(*method, Method::GET | Method::HEAD) {
        return super::helm_hosted::file_type(path, response);
    }
    if response.status() != StatusCode::OK || *method != Method::GET {
        return response;
    }
    if is_index(path) {
        return rewrite_index_response(response).await;
    }
    if !is_chart(path) {
        return response;
    }
    let (parts, body) = response.into_parts();
    match super::policy::peek_body(body, GZIP_MAGIC.len()).await {
        Ok((head, body)) if is_gzip(&head) => Response::from_parts(parts, body),
        _ => {
            if repo.kind == NexusType::Proxy {
                super::apt::spawn_drop_cached(state, repo, &format!("charts{path}"));
            }
            NexusError::html(StatusCode::BAD_GATEWAY).into_response()
        }
    }
}

/// The URL a proxy fetches a chart from when its cached upstream index does
/// not name it: the bare file name against the remote URL, as Nexus falls
/// back to (`HelmProxyFacet`: the index URL if listed, else the filename).
pub fn fallback_chart_url(upstream_url: &str, path: &str) -> String {
    format!(
        "{}/{}",
        upstream_url.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// A helm proxy read of a chart the native handler answered 404 (its cached
/// upstream index does not list it): fetched at `<remote>/<file>` through the
/// proxy cache under the native `charts/<file>` key, so the negative cache,
/// stale-if-error and the upstream-failure answers apply as for any path.
/// `None` when this is not such a read.
pub(crate) async fn proxy_chart_fallback(
    state: &SharedState,
    repo: &Resolved,
    method: &Method,
    path: &str,
    native: StatusCode,
) -> Option<Response> {
    if repo.kind != NexusType::Proxy
        || !matches!(*method, Method::GET | Method::HEAD)
        || !is_chart(path)
        || native != StatusCode::NOT_FOUND
    {
        return None;
    }
    let proxy = state.proxy_service.as_deref()?;
    let upstream = repo.repo.upstream_url.as_deref()?;
    let file = path.trim_start_matches('/');
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        &fallback_chart_url(upstream, path),
        &format!("charts/{file}"),
        crate::models::repository::RepositoryFormat::Helm,
        *method == Method::HEAD,
    )
    .await;
    Some(match fetched {
        Ok(result) => crate::api::handlers::proxy_helpers::stream_fetch_result(
            result,
            "application/gzip",
            Some(file),
        )
        .unwrap_or_else(|r| r),
        Err(r) => r,
    })
}

async fn rewrite_index_response(response: Response) -> Response {
    if response.headers().contains_key(header::CONTENT_ENCODING) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: the native index.yaml, capped at MAX_INDEX (LARGE_METADATA_MAX_BYTES,
    // 128 MiB) (#1608)
    let read = axum::body::to_bytes(body, MAX_INDEX).await;
    let Ok(bytes) = read else {
        return NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response();
    };
    let body = match std::str::from_utf8(&bytes) {
        Ok(doc) => Body::from(rewrite_index(doc)),
        Err(_) => Body::from(bytes),
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, body)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charts_at_the_root_map_onto_the_native_charts_route() {
        assert_eq!(
            native_path(&Method::GET, "/epchart-0.1.0.tgz"),
            "/charts/epchart-0.1.0.tgz"
        );
        assert_eq!(native_path(&Method::HEAD, "/a-1.tgz"), "/charts/a-1.tgz");
        assert_eq!(native_path(&Method::GET, "/index.yaml"), "/index.yaml");
        assert_eq!(
            native_path(&Method::GET, "/charts/a-1.tgz"),
            "/charts/a-1.tgz"
        );
        assert_eq!(native_path(&Method::PUT, "/a-1.tgz"), "/a-1.tgz");
        assert_eq!(
            native_path(&Method::GET, "/a-1.tgz.prov"),
            "/charts/a-1.tgz.prov"
        );
    }

    #[test]
    fn index_urls_become_bare_file_names_and_digests_are_quoted() {
        let native = "apiVersion: v1\nentries:\n  epchart:\n  - apiVersion: v2\n    digest: abc123\n    name: epchart\n    urls:\n    - charts/epchart-0.1.0.tgz\n    - 'charts/x-1.tgz'\n    - https://e/x.tgz\n    version: 0.1.0\ngenerated: x\n";
        let got = rewrite_index(native);
        assert!(got.contains(
            "\n    urls:\n    - epchart-0.1.0.tgz\n    - 'x-1.tgz'\n    - https://e/x.tgz\n"
        ));
        assert!(got.contains("    digest: \"abc123\"\n"));
        assert!(got.ends_with("generated: x\n"));
        assert!(!got.contains("charts/"));
        assert_eq!(rewrite_line("    digest: \"q\""), "    digest: \"q\"");
        assert_eq!(rewrite_line("    digest: ''"), "    digest: ''");
    }

    #[test]
    fn chart_paths_and_coordinates() {
        assert!(is_chart("/epchart-0.1.0.tgz"));
        assert!(!is_chart("/charts/epchart-0.1.0.tgz"));
        assert!(!is_chart("/index.yaml"));
        assert!(is_index("/index.yaml"));
        assert_eq!(
            chart_coordinate("/charts/my-chart-1.2.3.tgz"),
            Some(("my-chart".into(), "1.2.3".into()))
        );
        assert_eq!(chart_coordinate("/index.yaml"), None);
    }

    #[test]
    fn a_chart_missing_from_the_index_is_fetched_by_file_name() {
        assert_eq!(
            fallback_chart_url("http://up/repository/h/", "/c-0.1.0.tgz"),
            "http://up/repository/h/c-0.1.0.tgz"
        );
        assert_eq!(
            fallback_chart_url("http://up/h", "/c-0.1.0.tgz"),
            "http://up/h/c-0.1.0.tgz"
        );
    }

    #[test]
    fn only_gzip_streams_are_charts() {
        assert!(is_gzip(&[0x1f, 0x8b, 8]));
        assert!(!is_gzip(b"not a chart\n"));
        assert!(!is_gzip(&[0x1f]));
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn the_index_response_is_rewritten() {
        let r = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_LENGTH, "33")
            .body(Body::from("urls:\n- charts/a-1.tgz\ndigest: d\n"))
            .unwrap();
        let r = rewrite_index_response(r).await;
        assert!(r.headers().get(header::CONTENT_LENGTH).is_none());
        let b = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        assert_eq!(&b[..], b"urls:\n- a-1.tgz\ndigest: \"d\"\n");
    }
}
