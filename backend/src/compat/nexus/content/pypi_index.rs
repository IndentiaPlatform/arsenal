//! The PyPI simple index as Nexus renders it (N6.4, REQ-NEXUS-FMT-A-061,
//! 062, 064): a pure model of a project's files and the two forms of the
//! root and project pages, PEP 503 HTML and PEP 691 JSON.
//!
//! - Root: `<title>Simple index</title>`, one `<a href="<p>/"><p></a>` per
//!   project; JSON `{"meta":{"api-version":"1.1"},"projects":[{"name"}]}`.
//! - Project: `<title>Links for <p></title>`, `<meta name="api-version"
//!   value="2"/>`, one anchor per file with `rel="internal"` and, when the
//!   sidecar digest is known, `data-core-metadata`/`data-dist-info-metadata`.
//!   Links are relative to the page: `../../packages/...` below
//!   `simple/<p>/`, `../packages/...` below `simple/<p>`.
//! - JSON project: `meta`, `name`, `versions` (PEP 440 ascending), `files`.
//! - `Accept` negotiation: the JSON form only for
//!   `application/vnd.pypi.simple.v1+json` ranked at least as high as any
//!   HTML type; plain `application/json` and anything else get HTML.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};

use crate::api::handlers::pypi::version_from_pypi_filename;
use crate::formats::pypi::PypiHandler;

/// The PEP 691 JSON media type.
pub const JSON_TYPE: &str = "application/vnd.pypi.simple.v1+json";
/// The HTML media type Nexus sends (no charset).
pub const HTML_TYPE: &str = "text/html";

/// One distribution file a project page lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileEntry {
    pub filename: String,
    /// The Nexus path below the repository, no leading `/`
    /// (`packages/<p>/<v>/<file>`).
    pub path: String,
    pub sha256: Option<String>,
    /// The sha256 of the PEP 658 sidecar, when known.
    pub metadata_sha256: Option<String>,
    pub requires_python: Option<String>,
    pub size: Option<i64>,
    pub upload_time: Option<DateTime<Utc>>,
    /// The version the file carries (the upload's, or the file name's).
    pub version: Option<String>,
}

impl FileEntry {
    fn version(&self) -> Option<String> {
        self.version
            .clone()
            .or_else(|| version_from_pypi_filename(&self.filename))
    }
}

/// Which form a page is asked for in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Html,
    Json,
}

/// The quality the `Accept` header gives `media` (`0.0` when absent).
fn quality(accept: &str, matches: impl Fn(&str) -> bool) -> f32 {
    accept
        .split(',')
        .filter_map(|range| {
            let mut parts = range.split(';').map(str::trim);
            let media = parts.next()?.to_ascii_lowercase();
            if !matches(&media) {
                return None;
            }
            let q = parts
                .filter_map(|p| p.strip_prefix("q="))
                .find_map(|q| q.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            Some(q)
        })
        .fold(0.0, f32::max)
}

/// The form `Accept` negotiates on `simple/` and `simple/<p>/`.
pub fn negotiate(accept: Option<&str>) -> Form {
    let Some(accept) = accept else {
        return Form::Html;
    };
    let json = quality(accept, |m| m == JSON_TYPE);
    let html = quality(accept, |m| {
        m == "text/html" || m == "application/vnd.pypi.simple.v1+html"
    });
    if json > 0.0 && json >= html {
        Form::Json
    } else {
        Form::Html
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The root page in HTML.
pub fn root_html(projects: &BTreeSet<String>) -> String {
    let mut html = String::from(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<title>Simple index</title>\n\
         <meta name=\"api-version\" value=\"2\"/>\n</head>\n<body>\n<h1>Simple index</h1>\n",
    );
    for p in projects {
        let p = html_escape(p);
        html.push_str(&format!("<a href=\"{p}/\">{p}</a><br/>\n"));
    }
    html.push_str("</body>\n</html>\n");
    html
}

/// The root page in PEP 691 JSON.
pub fn root_json(projects: &BTreeSet<String>) -> Value {
    json!({
        "meta": {"api-version": "1.1"},
        "projects": projects.iter().map(|p| json!({"name": p})).collect::<Vec<_>>(),
    })
}

/// The link prefix of a project page: `../../` below `simple/<p>/`,
/// `../` below `simple/<p>` (no trailing slash).
pub fn link_prefix(slash: bool) -> &'static str {
    if slash {
        "../../"
    } else {
        "../"
    }
}

/// The files of one or more members, first file name wins, by file name.
pub fn merge(lists: Vec<Vec<FileEntry>>) -> Vec<FileEntry> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<FileEntry> = lists
        .into_iter()
        .flatten()
        .filter(|f| seen.insert(f.filename.clone()))
        .collect();
    out.sort_by(|a, b| a.filename.cmp(&b.filename));
    out
}

/// The project page in HTML.
pub fn project_html(project: &str, files: &[FileEntry], prefix: &str) -> String {
    let p = html_escape(project);
    let mut html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<title>Links for {p}</title>\n\
         <meta name=\"api-version\" value=\"2\"/>\n</head>\n<body>\n<h1>Links for {p}</h1>\n"
    );
    for f in files {
        let mut href = format!("{prefix}{}", f.path);
        if let Some(sha) = &f.sha256 {
            href.push_str(&format!("#sha256={sha}"));
        }
        let mut a = format!("<a href=\"{}\" rel=\"internal\"", html_escape(&href));
        if let Some(rp) = &f.requires_python {
            a.push_str(&format!(" data-requires-python=\"{}\"", html_escape(rp)));
        }
        if let Some(m) = &f.metadata_sha256 {
            a.push_str(&format!(
                " data-core-metadata=\"sha256={m}\" data-dist-info-metadata=\"sha256={m}\""
            ));
        }
        a.push_str(&format!(">{}</a><br/>\n", html_escape(&f.filename)));
        html.push_str(&a);
    }
    html.push_str("</body>\n</html>\n");
    html
}

/// The PEP 440 ascending versions of `files`.
pub fn versions(files: &[FileEntry]) -> Vec<String> {
    let set: BTreeSet<String> = files.iter().filter_map(FileEntry::version).collect();
    let mut out: Vec<String> = set.into_iter().collect();
    out.sort_by(|a, b| {
        match (
            PypiHandler::pep440_sort_key(a),
            PypiHandler::pep440_sort_key(b),
        ) {
            (Some(x), Some(y)) => x.cmp(&y).then_with(|| a.cmp(b)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.cmp(b),
        }
    });
    out
}

/// The project page in PEP 691 JSON.
pub fn project_json(project: &str, files: &[FileEntry]) -> Value {
    let rendered: Vec<Value> = files
        .iter()
        .map(|f| {
            let mut o = Map::new();
            o.insert("filename".into(), json!(f.filename));
            o.insert("url".into(), json!(format!("../../{}", f.path)));
            let hashes = match &f.sha256 {
                Some(s) => json!({"sha256": s}),
                None => json!({}),
            };
            o.insert("hashes".into(), hashes);
            if let Some(rp) = &f.requires_python {
                o.insert("requires-python".into(), json!(rp));
            }
            if let Some(m) = &f.metadata_sha256 {
                o.insert("data-dist-info-metadata".into(), json!({"sha256": m}));
                o.insert("core-metadata".into(), json!({"sha256": m}));
            }
            if let Some(size) = f.size {
                o.insert("size".into(), json!(size));
            }
            if let Some(at) = &f.upload_time {
                o.insert(
                    "upload-time".into(),
                    json!(at.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()),
                );
            }
            Value::Object(o)
        })
        .collect();
    json!({
        "meta": {"api-version": "1.1"},
        "name": project,
        "versions": versions(files),
        "files": rendered,
    })
}

/// A file entry of a project page anchor in Nexus form (`href` already
/// rewritten to `../../packages/...#sha256=...`), with the anchor's other
/// attributes as written.
pub fn entry_of_anchor(href: &str, attrs: &str, text: &str) -> Option<FileEntry> {
    let (path, fragment) = match href.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (href, None),
    };
    let path = path.trim_start_matches("../").to_string();
    if !path.starts_with("packages/") {
        return None;
    }
    let sha256 = fragment
        .and_then(|f| f.strip_prefix("sha256="))
        .map(str::to_lowercase);
    let attr = |name: &str| -> Option<String> {
        let at = attrs.find(&format!("{name}=\""))? + name.len() + 2;
        let end = attrs[at..].find('"')?;
        Some(decode_entities(&attrs[at..at + end]))
    };
    let metadata_sha256 = attr("data-core-metadata")
        .or_else(|| attr("data-dist-info-metadata"))
        .and_then(|v| v.strip_prefix("sha256=").map(str::to_lowercase));
    Some(FileEntry {
        filename: decode_entities(text),
        path,
        sha256,
        metadata_sha256,
        requires_python: attr("data-requires-python"),
        ..FileEntry::default()
    })
}

fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn entry(file: &str, sha: &str) -> FileEntry {
        FileEntry {
            filename: file.into(),
            path: format!(
                "packages/a/{}/{file}",
                version_from_pypi_filename(file).unwrap()
            ),
            sha256: Some(sha.into()),
            ..FileEntry::default()
        }
    }

    #[test]
    fn negotiation() {
        assert_eq!(negotiate(None), Form::Html);
        assert_eq!(negotiate(Some(JSON_TYPE)), Form::Json);
        assert_eq!(negotiate(Some("text/html")), Form::Html);
        assert_eq!(
            negotiate(Some("application/vnd.pypi.simple.v1+html")),
            Form::Html
        );
        assert_eq!(negotiate(Some("application/json")), Form::Html);
        assert_eq!(negotiate(Some("application/xml")), Form::Html);
        assert_eq!(negotiate(Some("*/*")), Form::Html);
        // pip's Accept.
        assert_eq!(
            negotiate(Some(
                "application/vnd.pypi.simple.v1+json, application/vnd.pypi.simple.v1+html; q=0.1, text/html; q=0.01"
            )),
            Form::Json
        );
        assert_eq!(
            negotiate(Some(
                "application/vnd.pypi.simple.v1+json; q=0.1, text/html"
            )),
            Form::Html
        );
        assert_eq!(
            negotiate(Some("application/vnd.pypi.simple.v1+json;q=0")),
            Form::Html
        );
    }

    #[test]
    fn root_forms() {
        let ps: BTreeSet<String> = ["b".to_string(), "a".to_string()].into();
        let html = root_html(&ps);
        assert!(html.contains("<title>Simple index</title>"));
        assert!(html.find("<a href=\"a/\">a</a>").unwrap() < html.find("\"b/\"").unwrap());
        assert_eq!(
            root_json(&ps),
            json!({"meta":{"api-version":"1.1"},"projects":[{"name":"a"},{"name":"b"}]})
        );
    }

    #[test]
    fn project_forms() {
        let mut f = entry("a-1.0-py3-none-any.whl", "aa");
        f.metadata_sha256 = Some("mm".into());
        f.size = Some(7);
        f.upload_time = Some(DateTime::from_timestamp(0, 0).unwrap());
        let html = project_html("a", std::slice::from_ref(&f), link_prefix(true));
        assert!(html.contains("<title>Links for a</title>"));
        assert!(html.contains("<meta name=\"api-version\" value=\"2\"/>"));
        assert!(html.contains(
            "<a href=\"../../packages/a/1.0/a-1.0-py3-none-any.whl#sha256=aa\" rel=\"internal\" data-core-metadata=\"sha256=mm\" data-dist-info-metadata=\"sha256=mm\">a-1.0-py3-none-any.whl</a>"
        ));
        let html = project_html("a", std::slice::from_ref(&f), link_prefix(false));
        assert!(html.contains("href=\"../packages/a/1.0/"));
        let j = project_json("a", &[f]);
        assert_eq!(j["versions"], json!(["1.0"]));
        let file = &j["files"][0];
        assert_eq!(file["url"], "../../packages/a/1.0/a-1.0-py3-none-any.whl");
        assert_eq!(file["hashes"], json!({"sha256":"aa"}));
        assert_eq!(file["core-metadata"], json!({"sha256":"mm"}));
        assert_eq!(file["size"], 7);
        assert_eq!(file["upload-time"], "1970-01-01T00:00:00.000000Z");
    }

    #[test]
    fn merge_sorts_by_file_name_and_versions_by_pep440() {
        let m1 = vec![
            entry("a-1.0-py3-none-any.whl", "1"),
            entry("a-1.10-py3-none-any.whl", "2"),
        ];
        let m2 = vec![
            entry("a-0.5-py3-none-any.whl", "3"),
            entry("a-1.0-py3-none-any.whl", "other"),
            entry("a-1.9-py3-none-any.whl", "4"),
        ];
        let all = merge(vec![m1, m2]);
        let names: Vec<&str> = all.iter().map(|f| f.filename.as_str()).collect();
        assert_eq!(
            names,
            [
                "a-0.5-py3-none-any.whl",
                "a-1.0-py3-none-any.whl",
                "a-1.10-py3-none-any.whl",
                "a-1.9-py3-none-any.whl"
            ]
        );
        assert_eq!(all[1].sha256.as_deref(), Some("1"));
        assert_eq!(versions(&all), ["0.5", "1.0", "1.9", "1.10"]);
    }

    #[test]
    fn anchors_become_entries() {
        let e = entry_of_anchor(
            "../../packages/a/1.0/a-1.0.tar.gz#sha256=AB",
            " data-requires-python=\"&gt;=3.8\" data-core-metadata=\"sha256=CD\"",
            "a-1.0.tar.gz",
        )
        .unwrap();
        assert_eq!(e.path, "packages/a/1.0/a-1.0.tar.gz");
        assert_eq!(e.sha256.as_deref(), Some("ab"));
        assert_eq!(e.metadata_sha256.as_deref(), Some("cd"));
        assert_eq!(e.requires_python.as_deref(), Some(">=3.8"));
        assert!(entry_of_anchor("x/", "", "x").is_none());
        let e = entry_of_anchor(
            "../../packages/a/a-1.zip",
            " data-core-metadata=\"true\"",
            "a",
        )
        .unwrap();
        assert_eq!(e.metadata_sha256, None);
    }
}
