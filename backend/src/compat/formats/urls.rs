//! URL rewriting between the native handlers' URL space and the
//! `/artifactory/api/<format>/<key>` one (plan F0.5).
//!
//! The native handlers build absolute URLs from the request base
//! (`{base}/cargo/<key>/api/v1/crates`, `{base}/nuget/<key>/v3/...`, ...).
//! A client that came in through `/artifactory/api/<format>/<key>` must get
//! the Artifactory form back (`{base}/artifactory/api/cargo/<key>/v1/crates`).
//! [`rewrite_text`] does that on a text; [`rewrite_response`] applies it to
//! the URL-carrying headers and to bounded text bodies. Binary, compressed
//! and oversized bodies stream through untouched.

use std::borrow::Cow;

use axum::{
    body::{Body, Bytes},
    http::{header, HeaderMap, HeaderName, HeaderValue, Uri},
    response::Response,
};
use futures::StreamExt;

use super::api::{Target, SEGMENTS};

/// Largest body buffered for rewriting. Larger ones stream through as is.
pub const BODY_CAP: usize = 32 * 1024 * 1024;

/// Headers whose value may hold a native URL.
const URL_HEADERS: &[&str] = &["location", "content-location", "link", "x-terraform-get"];

/// The native and Artifactory bases of one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bases {
    /// `scheme://host[:port]` the native handlers prefix their URLs with.
    pub native: String,
    /// `{native}/artifactory`.
    pub af: String,
}

impl Bases {
    pub fn new(native: &str) -> Self {
        let native = native.trim_end_matches('/').to_string();
        let af = format!("{native}/artifactory");
        Self { native, af }
    }

    /// The bases the native handlers derive for this request
    /// (`RequestBaseUrl`, same resolution).
    pub fn of_request(headers: &HeaderMap, uri: &Uri) -> Self {
        Self::new(&crate::api::extractors::request_base_url_from_request(
            headers,
            Some(uri),
        ))
    }
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

fn is_url_end(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '\\' | '`')
}

/// The Artifactory URL path (below `{af}/api/`) of native `<prefix>/<key><rest>`
/// for `segment`; `rest` is empty or starts with `/` or `?`.
fn af_path(segment: &str, key: &str, rest: &str) -> String {
    let (path, query) = match rest.find('?') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let mapped = match segment {
        "cargo" => path
            .strip_prefix("/api/v1/crates")
            .map(|r| format!("/v1/crates{r}")),
        "nuget" => {
            if let Some(r) = strip_dir(path, "/v3") {
                if let Some(d) = flatcontainer_download(r) {
                    return format!("nuget/{key}/Download/{d}{query}");
                }
                return format!("nuget/v3/{key}{r}{query}");
            }
            strip_dir(path, "/v2").map(|r| match r.strip_prefix("/package/") {
                Some(d) => format!("/Download/{d}"),
                None => r.to_string(),
            })
        }
        "helm" => path
            .strip_prefix("/charts/")
            .filter(|f| !f.contains('/') && f.ends_with(".tgz"))
            .map(|f| format!("/{f}")),
        _ => None,
    };
    format!(
        "{segment}/{key}{}{query}",
        mapped.as_deref().unwrap_or(path)
    )
}

/// `<id>/<version>` of a V3 flat-container download
/// (`/flatcontainer/<id>/<version>/<file>.nupkg`): Artifactory serves no
/// flat container, packages download through `Download/<id>/<version>`.
fn flatcontainer_download(r: &str) -> Option<String> {
    let parts: Vec<&str> = r.strip_prefix("/flatcontainer/")?.split('/').collect();
    match parts.as_slice() {
        [id, version, file] if file.ends_with(".nupkg") => Some(format!("{id}/{version}")),
        _ => None,
    }
}

/// `path` minus a leading directory `dir` (`/v2` matches `/v2` and `/v2/..`).
fn strip_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    let r = path.strip_prefix(dir)?;
    (r.is_empty() || r.starts_with('/')).then_some(r)
}

/// The segment served by native `prefix`.
fn segment_of(after_base: &str) -> Option<(&'static str, &'static str)> {
    SEGMENTS
        .iter()
        .find_map(|(segment, Target::Native(prefix))| {
            let r = after_base.strip_prefix(prefix)?;
            r.starts_with('/').then_some((*segment, *prefix))
        })
}

/// Rewrite every native format URL under `bases.native` in `text` into its
/// `{af}/api/<segment>/<key>` form. URLs of other kinds are left alone.
pub fn rewrite_text<'a>(text: &'a str, bases: &Bases) -> Cow<'a, str> {
    let needle = bases.native.as_str();
    if needle.is_empty() || !text.contains(needle) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 64);
    let mut changed = false;
    let mut rest = text;
    while let Some(i) = rest.find(needle) {
        out.push_str(&rest[..i]);
        let after = &rest[i + needle.len()..];
        match rewrite_one(after, bases) {
            Some((url, consumed)) => {
                out.push_str(&url);
                rest = &after[consumed..];
                changed = true;
            }
            None => {
                out.push_str(needle);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(text)
    }
}

/// `after` follows the native base. When it is `/<prefix>/<key>...`, the
/// rewritten URL and the number of bytes of `after` it replaces.
fn rewrite_one(after: &str, bases: &Bases) -> Option<(String, usize)> {
    let (segment, prefix) = segment_of(after)?;
    let from_key = &after[prefix.len() + 1..];
    let key_len = from_key.find(|c| !is_key_char(c)).unwrap_or(from_key.len());
    if key_len == 0 {
        return None;
    }
    let key = &from_key[..key_len];
    let tail = &from_key[key_len..];
    if !(tail.is_empty() || tail.starts_with(['/', '?']) || tail.starts_with(is_url_end)) {
        return None;
    }
    let tail_len = tail.find(is_url_end).unwrap_or(tail.len());
    let url = format!(
        "{}/api/{}",
        bases.af,
        af_path(segment, key, &tail[..tail_len])
    );
    Some((url, prefix.len() + 1 + key_len + tail_len))
}

/// Whether a body of this content type and encoding is rewritten.
fn is_text_body(headers: &HeaderMap) -> bool {
    let encoded = headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|e| !e.eq_ignore_ascii_case("identity"));
    if encoded {
        return false;
    }
    let Some(ct) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let ct = ct.to_ascii_lowercase();
    ["json", "xml", "yaml", "text/", "javascript"]
        .iter()
        .any(|t| ct.contains(t))
}

fn declared_len(headers: &HeaderMap) -> Option<usize> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
}

/// Rewrite the URL headers of a response in place.
pub fn rewrite_headers(headers: &mut HeaderMap, bases: &Bases) {
    for name in URL_HEADERS {
        let name = HeaderName::from_static(name);
        let values: Vec<HeaderValue> = headers.get_all(&name).iter().cloned().collect();
        if values.is_empty() {
            continue;
        }
        let mut rewritten = Vec::with_capacity(values.len());
        let mut changed = false;
        for v in &values {
            match v.to_str().map(|s| rewrite_text(s, bases)) {
                Ok(Cow::Owned(s)) => match HeaderValue::from_str(&s) {
                    Ok(nv) => {
                        changed = true;
                        rewritten.push(nv);
                    }
                    Err(_) => rewritten.push(v.clone()),
                },
                _ => rewritten.push(v.clone()),
            }
        }
        if changed {
            headers.remove(&name);
            for v in rewritten {
                headers.append(name.clone(), v);
            }
        }
    }
}

/// The body buffered up to [`BODY_CAP`]: `Ok(bytes)` when it fits, else
/// `Err(body)` that replays what was read followed by the rest.
async fn buffer(body: Body) -> Result<Bytes, Body> {
    let mut stream = body.into_data_stream();
    let mut chunks: Vec<Bytes> = Vec::new();
    let mut len = 0usize;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(c) => {
                len += c.len();
                chunks.push(c);
                if len > BODY_CAP {
                    let head =
                        futures::stream::iter(chunks.into_iter().map(Ok::<Bytes, axum::Error>));
                    return Err(Body::from_stream(head.chain(stream)));
                }
            }
            Err(e) => {
                let head = futures::stream::iter(chunks.into_iter().map(Ok::<Bytes, axum::Error>));
                let tail = futures::stream::once(async move { Err::<Bytes, axum::Error>(e) });
                return Err(Body::from_stream(head.chain(tail)));
            }
        }
    }
    Ok(chunks.concat().into())
}

/// Rewrite a successful native response for a client of the Artifactory
/// URL space: URL headers always, the body when it is bounded text.
/// `head` marks a `HEAD` answer, whose body is never read.
pub async fn rewrite_response(response: Response, bases: &Bases, head: bool) -> Response {
    let (mut parts, body) = response.into_parts();
    rewrite_headers(&mut parts.headers, bases);
    let skip = head
        || !is_text_body(&parts.headers)
        || declared_len(&parts.headers).is_some_and(|l| l > BODY_CAP);
    if skip {
        return Response::from_parts(parts, body);
    }
    let bytes = match buffer(body).await {
        Ok(b) => b,
        Err(replay) => return Response::from_parts(parts, replay),
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    match rewrite_text(text, bases) {
        Cow::Borrowed(_) => Response::from_parts(parts, Body::from(bytes)),
        Cow::Owned(s) => {
            parts.headers.remove(header::ETAG);
            parts
                .headers
                .insert(header::CONTENT_LENGTH, HeaderValue::from(s.len()));
            Response::from_parts(parts, Body::from(s))
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    fn bases() -> Bases {
        Bases::new("http://h:8080/")
    }

    fn rw(s: &str) -> String {
        rewrite_text(s, &bases()).into_owned()
    }

    #[test]
    fn bases_append_artifactory() {
        let b = bases();
        assert_eq!(b.native, "http://h:8080");
        assert_eq!(b.af, "http://h:8080/artifactory");
        let uri: Uri = "/x".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert("host", HeaderValue::from_static("example.com"));
        assert_eq!(Bases::of_request(&h, &uri).native, "http://example.com");
    }

    #[test]
    fn cargo_config_urls() {
        let body = r#"{"dl":"http://h:8080/cargo/c1/api/v1/crates","api":"http://h:8080/cargo/c1","auth-required":true}"#;
        let out: serde_json::Value = serde_json::from_str(&rw(body)).unwrap();
        assert_eq!(
            out["dl"],
            "http://h:8080/artifactory/api/cargo/c1/v1/crates"
        );
        assert_eq!(out["api"], "http://h:8080/artifactory/api/cargo/c1");
        assert_eq!(out["auth-required"], true);
    }

    #[test]
    fn nuget_v2_and_v3_urls() {
        assert_eq!(
            rw("\"http://h:8080/nuget/n/v3/registration/a/index.json\""),
            "\"http://h:8080/artifactory/api/nuget/v3/n/registration/a/index.json\""
        );
        assert_eq!(
            rw("<content src=\"http://h:8080/nuget/n/v2/package/A/1.0\"/>"),
            "<content src=\"http://h:8080/artifactory/api/nuget/n/Download/A/1.0\"/>"
        );
        assert_eq!(
            rw("\"http://h:8080/nuget/n/v3/flatcontainer/a/1.0/a.1.0.nupkg\""),
            "\"http://h:8080/artifactory/api/nuget/n/Download/a/1.0\""
        );
        assert_eq!(
            rw("\"http://h:8080/nuget/n/v3/flatcontainer/a/index.json\""),
            "\"http://h:8080/artifactory/api/nuget/v3/n/flatcontainer/a/index.json\""
        );
        assert_eq!(
            rw("xml:base=\"http://h:8080/nuget/n/v2\""),
            "xml:base=\"http://h:8080/artifactory/api/nuget/n\""
        );
        assert_eq!(
            rw("http://h:8080/nuget/n/api/v2/package"),
            "http://h:8080/artifactory/api/nuget/n/api/v2/package"
        );
        // `/v2x` is not the `v2` directory.
        assert_eq!(
            rw("http://h:8080/nuget/n/v2x"),
            "http://h:8080/artifactory/api/nuget/n/v2x"
        );
    }

    #[test]
    fn helm_chart_urls_drop_charts_dir() {
        assert_eq!(
            rw("- http://h:8080/helm/hl/charts/c-1.0.0.tgz\n"),
            "- http://h:8080/artifactory/api/helm/hl/c-1.0.0.tgz\n"
        );
        assert_eq!(
            rw("http://h:8080/helm/hl/charts/sub/c.tgz"),
            "http://h:8080/artifactory/api/helm/hl/charts/sub/c.tgz"
        );
    }

    #[test]
    fn plain_segments_and_queries() {
        assert_eq!(
            rw("'http://h:8080/composer/p/dist/a/b/1.0/x.zip?ref=1' and http://h:8080/pub/q"),
            "'http://h:8080/artifactory/api/composer/p/dist/a/b/1.0/x.zip?ref=1' and http://h:8080/artifactory/api/pub/q"
        );
        assert_eq!(
            rw("http://h:8080/debian/d/dists/x"),
            "http://h:8080/artifactory/api/deb/d/dists/x"
        );
        assert_eq!(
            rw("http://h:8080/cocoapods/p?x=1"),
            "http://h:8080/artifactory/api/pods/p?x=1"
        );
        assert_eq!(
            rw("http://h:8080/cargo/c/api/v1/crates?q=1"),
            "http://h:8080/artifactory/api/cargo/c/v1/crates?q=1"
        );
    }

    #[test]
    fn other_urls_are_untouched() {
        for s in [
            "http://h:8080/npm/x/y",
            "http://h:8080/artifactory/api/cargo/c",
            "http://other/cargo/c",
            "http://h:8080/cargo/",
            "http://h:8080/cargox/c",
            "http://h:8080/cargo/c%20d",
            "no urls at all",
        ] {
            assert!(matches!(rewrite_text(s, &bases()), Cow::Borrowed(_)), "{s}");
        }
        // A non-matching occurrence before a matching one is kept.
        assert_eq!(
            rw("http://h:8080/npm/a http://h:8080/go/g/x"),
            "http://h:8080/npm/a http://h:8080/artifactory/api/go/g/x"
        );
    }

    #[test]
    fn headers_are_rewritten() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-terraform-get",
            HeaderValue::from_static("http://h:8080/terraform/t/v1/modules/a/b/c/1.0.0/archive"),
        );
        h.insert(
            header::LOCATION,
            HeaderValue::from_static("http://h:8080/lfs/l/objects/abc"),
        );
        h.insert("x-other", HeaderValue::from_static("http://h:8080/go/g"));
        rewrite_headers(&mut h, &bases());
        assert_eq!(
            h["x-terraform-get"],
            "http://h:8080/artifactory/api/terraform/t/v1/modules/a/b/c/1.0.0/archive"
        );
        assert_eq!(
            h[header::LOCATION],
            "http://h:8080/artifactory/api/lfs/l/objects/abc"
        );
        assert_eq!(h["x-other"], "http://h:8080/go/g");
    }

    fn resp(ct: Option<&str>, body: impl Into<Body>) -> Response {
        let mut b = Response::builder().status(StatusCode::OK);
        if let Some(ct) = ct {
            b = b.header(header::CONTENT_TYPE, ct);
        }
        b.header(header::ETAG, "\"e\"").body(body.into()).unwrap()
    }

    #[allow(clippy::disallowed_methods)] // test-only, bounded
    async fn bytes(r: Response) -> Vec<u8> {
        axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn json_bodies_are_rewritten_with_a_new_length() {
        let body = "{\"api\":\"http://h:8080/cargo/c\"}";
        let r = rewrite_response(resp(Some("application/json"), body), &bases(), false).await;
        let expected = "{\"api\":\"http://h:8080/artifactory/api/cargo/c\"}";
        assert_eq!(
            r.headers()[header::CONTENT_LENGTH],
            expected.len().to_string()
        );
        assert!(r.headers().get(header::ETAG).is_none());
        assert_eq!(bytes(r).await, expected.as_bytes());
    }

    #[tokio::test]
    async fn binary_unchanged_head_and_compressed_bodies_pass_through() {
        let body = "http://h:8080/cargo/c";
        for (ct, head) in [(Some("application/octet-stream"), false), (None, false)] {
            let r = rewrite_response(resp(ct, body), &bases(), head).await;
            assert_eq!(bytes(r).await, body.as_bytes());
        }
        let r = rewrite_response(resp(Some("text/plain"), body), &bases(), true).await;
        assert!(r.headers().get(header::ETAG).is_some());
        let mut gz = resp(Some("application/json"), body);
        gz.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        let r = rewrite_response(gz, &bases(), false).await;
        assert_eq!(bytes(r).await, body.as_bytes());
        // Text without a native URL keeps its ETag.
        let r = rewrite_response(resp(Some("text/plain"), "plain"), &bases(), false).await;
        assert!(r.headers().get(header::ETAG).is_some());
        // Invalid UTF-8 passes through.
        let r = rewrite_response(resp(Some("text/plain"), vec![0xff, 0xfe]), &bases(), false).await;
        assert_eq!(bytes(r).await, vec![0xff, 0xfe]);
    }

    #[tokio::test]
    async fn oversized_bodies_stream_through_intact() {
        let big = vec![b'a'; BODY_CAP + 10];
        let mut r = resp(Some("text/plain"), big.clone());
        r.headers_mut().remove(header::CONTENT_LENGTH);
        // Chunked: no declared length, so the buffer gives up and replays.
        let chunks = big
            .chunks(1 << 20)
            .map(|c| Ok::<_, std::io::Error>(Bytes::copy_from_slice(c)))
            .collect::<Vec<_>>();
        let (parts, _) = r.into_parts();
        let r = Response::from_parts(parts, Body::from_stream(futures::stream::iter(chunks)));
        let out = rewrite_response(r, &bases(), false).await;
        assert_eq!(bytes(out).await.len(), big.len());
        // Declared too large: not read at all.
        let mut r = resp(Some("text/plain"), "x");
        r.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(BODY_CAP + 1));
        let out = rewrite_response(r, &bases(), false).await;
        assert_eq!(bytes(out).await, b"x");
    }
}
