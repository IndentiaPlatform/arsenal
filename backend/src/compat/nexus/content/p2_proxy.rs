//! p2 proxies under `/repository/<p2>/` as Nexus serves them
//! (N7.7, REQ-NEXUS-FMT-B-038, 082..085).
//!
//! Nexus has p2 proxies only and the fork has no native p2 handler: every
//! path is answered here over the native proxy cache (negative cache and
//! stale-if-error come with it).
//!
//! - The layout: `p2.index`, `content.*`, `artifacts.*`,
//!   `compositeContent.*`, `compositeArtifacts.*` at the root, and one file
//!   below `plugins/`, `features/` or `binary/`. Anything else (`notp2/...`,
//!   a 64-hex site prefix) is `404`, also when the upstream has it.
//! - `p2.index`, `content.*` and the plugin, feature and binary bytes pass
//!   through byte-identically.
//! - `artifacts.xml`, `compositeContent.xml` and `compositeArtifacts.xml`
//!   are re-serialised: the XML declaration becomes
//!   `<?xml version='1.0' encoding='UTF-8'?>`, the `<repository>` element and
//!   its children are kept.

use axum::{
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

use super::r_hosted::{bytes_answer, proxy_bytes, proxy_file};

const TEXT: &str = "text/plain";
const XML: &str = "application/xml";
const JAR: &str = "application/java-archive";
const XZ: &str = "application/x-xz";
const OCTET: &str = "application/octet-stream";

/// The declaration Nexus writes on re-serialised metadata.
pub const DECLARATION: &str = "<?xml version='1.0' encoding='UTF-8'?>";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
}

/// A p2 path below the repository.
#[derive(Debug, PartialEq, Eq)]
pub enum P2Path {
    /// Passed through byte-identically with this content type.
    Pass(&'static str),
    /// Metadata XML re-serialised by the proxy.
    Reserialised,
    /// Outside the p2 layout.
    Outside,
}

const METADATA: &[&str] = &[
    "content",
    "artifacts",
    "compositeContent",
    "compositeArtifacts",
];

/// Classifies `path` (with or without a leading `/`).
pub fn parse(path: &str) -> P2Path {
    let p = path.trim_start_matches('/');
    let segments: Vec<&str> = p.split('/').collect();
    match segments.as_slice() {
        ["p2.index"] => P2Path::Pass(TEXT),
        [file] => metadata(file),
        ["plugins" | "features", file] if !file.is_empty() => P2Path::Pass(by_extension(file)),
        ["binary", file] if !file.is_empty() => P2Path::Pass(OCTET),
        _ => P2Path::Outside,
    }
}

fn metadata(file: &str) -> P2Path {
    let Some((stem, ext)) = file.split_once('.') else {
        return P2Path::Outside;
    };
    if !METADATA.contains(&stem) {
        return P2Path::Outside;
    }
    match ext {
        "xml" if stem == "content" => P2Path::Pass(XML),
        "xml" => P2Path::Reserialised,
        "jar" => P2Path::Pass(JAR),
        "xml.xz" => P2Path::Pass(XZ),
        _ => P2Path::Outside,
    }
}

fn by_extension(file: &str) -> &'static str {
    if file.ends_with(".jar") {
        JAR
    } else {
        OCTET
    }
}

/// `doc` with its XML declaration replaced by [`DECLARATION`]; `None` when
/// it is not a p2 repository document (served as it came then).
pub fn reserialise(doc: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(doc).ok()?;
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let body = match text.strip_prefix("<?xml") {
        Some(rest) => rest.split_once("?>")?.1.trim_start(),
        None => text,
    };
    if !body.starts_with('<') || !body.contains("<repository") {
        return None;
    }
    let mut out = String::with_capacity(DECLARATION.len() + body.len());
    out.push_str(DECLARATION);
    out.push_str(body);
    Some(out.into_bytes())
}

fn not_found() -> Response {
    NexusError::html(StatusCode::NOT_FOUND).into_response()
}

/// Answers every p2 request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    _request: Request,
) -> Response {
    if ctx.repo.kind != NexusType::Proxy || !matches!(*method, Method::GET | Method::HEAD) {
        return not_found();
    }
    let head = *method == Method::HEAD;
    let route = parse(path);
    let path = path.trim_start_matches('/');
    let result = match route {
        P2Path::Outside => return not_found(),
        P2Path::Pass(ct) => proxy_file(ctx.state, ctx.repo, path, ct, head).await,
        P2Path::Reserialised => proxy_bytes(ctx.state, ctx.repo, path).await.map(|b| {
            b.map(|b| {
                let doc = reserialise(&b).unwrap_or_else(|| b.to_vec());
                bytes_answer(StatusCode::OK, doc, XML, head)
            })
        }),
    };
    match result {
        Ok(Some(resp)) => resp,
        Ok(None) => not_found(),
        Err(resp) => resp,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_layout() {
        assert_eq!(parse("/p2.index"), P2Path::Pass(TEXT));
        assert_eq!(parse("/content.xml"), P2Path::Pass(XML));
        assert_eq!(parse("content.jar"), P2Path::Pass(JAR));
        assert_eq!(parse("/content.xml.xz"), P2Path::Pass(XZ));
        assert_eq!(parse("/artifacts.xml"), P2Path::Reserialised);
        assert_eq!(parse("/compositeContent.xml"), P2Path::Reserialised);
        assert_eq!(parse("/compositeArtifacts.xml"), P2Path::Reserialised);
        assert_eq!(parse("/compositeArtifacts.jar"), P2Path::Pass(JAR));
        assert_eq!(parse("/artifacts.xml.xz"), P2Path::Pass(XZ));
        assert_eq!(parse("/plugins/ep.plugin_1.0.0.jar"), P2Path::Pass(JAR));
        assert_eq!(parse("/features/ep.f_1.0.0.jar"), P2Path::Pass(JAR));
        assert_eq!(parse("/binary/ep.launcher_1.0.0"), P2Path::Pass(OCTET));
    }

    #[test]
    fn rejects_paths_outside_the_layout() {
        let hex = "a".repeat(64);
        for p in [
            "/notp2/content.xml",
            &format!("/{hex}/content.xml"),
            "/plugins/",
            "/plugins/a/b.jar",
            "/binary",
            "/other.xml",
            "/content.txt",
            "/content",
            "/",
        ] {
            assert_eq!(parse(p), P2Path::Outside, "{p}");
        }
    }

    #[test]
    fn reserialises_the_declaration_and_keeps_the_repository() {
        let doc = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<repository name=\"epx\" type=\"t\" version=\"1\">\n  <artifacts size=\"0\"/>\n</repository>\n";
        let out = String::from_utf8(reserialise(doc).unwrap()).unwrap();
        assert!(out.starts_with(DECLARATION));
        assert!(out.contains("<repository name=\"epx\" type=\"t\" version=\"1\">"));
        assert!(out.contains("<artifacts size=\"0\"/>"));
        assert_ne!(out.as_bytes(), doc);
    }

    #[test]
    fn adds_a_declaration_and_rejects_non_repositories() {
        let out = reserialise(b"<repository name='a'/>").unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{DECLARATION}<repository name='a'/>")
        );
        assert!(reserialise(b"not xml").is_none());
        assert!(reserialise(b"<?xml version='1.0'?><other/>").is_none());
        assert!(reserialise(&[0xff, 0xfe]).is_none());
    }
}
