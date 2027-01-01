//! Maven virtual repositories (plan J6): POM repository-reference cleanup
//! and `priorityResolution` members in the merged `maven-metadata.xml`.
//!
//! Both run in `after_read` of the virtual: the native virtual resolution
//! answers first, and the body it served is then cleaned (a `.pom`) or
//! limited to the versions of the priority member (a GA-level
//! `maven-metadata.xml`). Everything outside the removed elements is kept
//! byte for byte.

use std::collections::BTreeSet;

use axum::body::{to_bytes, Body};
use axum::http::{header, StatusCode};
use axum::response::Response;
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::api::SharedState;
use crate::compat::content::policy;

use super::super::hooks::{self, FmtRepo};
use super::layout::compare_versions;

/// The largest body the virtual hooks rewrite; a bigger one passes through.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// How `pomRepositoryReferencesCleanupPolicy` treats a POM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PomCleanup {
    Nothing,
    /// `<repositories>`/`<pluginRepositories>` directly under `<project>`.
    Active,
    /// Those elements anywhere (profiles included).
    Any,
}

impl PomCleanup {
    /// The policy a virtual's configuration names (`nothing` when unset).
    pub fn of(config: &serde_json::Value) -> Self {
        match config
            .get("pomRepositoryReferencesCleanupPolicy")
            .and_then(|v| v.as_str())
        {
            Some("discard_active_reference") => Self::Active,
            Some("discard_any_reference") => Self::Any,
            _ => Self::Nothing,
        }
    }
}

fn is_reference_list(name: &[u8]) -> bool {
    matches!(name, b"repositories" | b"pluginRepositories")
}

fn local_name(qname: &[u8]) -> &[u8] {
    match qname.iter().rposition(|b| *b == b':') {
        Some(i) => &qname[i + 1..],
        None => qname,
    }
}

/// The POM with its repository references removed as `policy` says, or
/// `None` when nothing changes (no reference, `nothing`, or not XML).
pub fn clean_pom(pom: &[u8], policy: PomCleanup) -> Option<Vec<u8>> {
    if policy == PomCleanup::Nothing {
        return None;
    }
    let mut reader = Reader::from_reader(pom);
    let mut buf = Vec::new();
    let mut stack: Vec<Vec<u8>> = Vec::new();
    // Byte ranges to drop; `open` is the start of the element being removed
    // and the depth it was opened at.
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event_into(&mut buf).ok()?;
        let after = reader.buffer_position() as usize;
        let wanted = |name: &[u8], stack: &[Vec<u8>]| {
            is_reference_list(name)
                && match policy {
                    PomCleanup::Any => true,
                    PomCleanup::Active => stack.len() == 1 && local_name(&stack[0]) == b"project",
                    PomCleanup::Nothing => false,
                }
        };
        match event {
            Event::Start(e) => {
                let name = local_name(e.name().as_ref().as_bytes()).to_vec();
                if open.is_none() && wanted(&name, &stack) {
                    open = Some((before, stack.len()));
                }
                stack.push(e.name().as_ref().as_bytes().to_vec());
            }
            Event::Empty(e) => {
                if open.is_none() && wanted(local_name(e.name().as_ref().as_bytes()), &stack) {
                    cuts.push((before, after));
                }
            }
            Event::End(_) => {
                stack.pop();
                if let Some((start, depth)) = open {
                    if stack.len() == depth {
                        cuts.push((start, after));
                        open = None;
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if cuts.is_empty() || open.is_some() {
        return None;
    }
    let mut out = Vec::with_capacity(pom.len());
    let mut at = 0;
    for (start, end) in cuts {
        out.extend_from_slice(&pom[at..start]);
        at = end;
    }
    out.extend_from_slice(&pom[at..]);
    Some(out)
}

/// The GA folder (`g/a`) of a GA-level `maven-metadata.xml` path.
pub fn ga_metadata(path: &str) -> Option<&str> {
    let dir = path.strip_suffix("/maven-metadata.xml")?;
    let (_, artifact) = dir.rsplit_once('/')?;
    // A version-level document (`.../1.0-SNAPSHOT/maven-metadata.xml`)
    // starts with a digit; artifact ids do not.
    if artifact.is_empty() || artifact.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    Some(dir)
}

/// The versions stored under the GA folder `dir` (`g/a`) among `paths`.
pub fn versions_under<'a>(dir: &str, paths: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let prefix = format!("{dir}/");
    paths
        .into_iter()
        .filter_map(|p| p.strip_prefix(&prefix))
        .filter_map(|rest| rest.split_once('/'))
        .filter(|(v, file)| !v.is_empty() && !file.is_empty() && !file.contains('/'))
        .map(|(v, _)| v.to_string())
        .collect()
}

fn highest<'a>(versions: impl Iterator<Item = &'a String>) -> Option<&'a String> {
    versions.max_by(|a, b| compare_versions(a, b))
}

fn replace_text(xml: &str, tag: &str, value: &str) -> String {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    match xml.find(&open) {
        Some(s) => match xml[s..].find(&close) {
            Some(e) => format!("{}{open}{value}{}", &xml[..s], &xml[s + e..]),
            None => xml.to_string(),
        },
        None => xml.to_string(),
    }
}

/// The merged metadata limited to `keep`: other `<version>` lines dropped,
/// `<latest>` and `<release>` recomputed. `None` when nothing changes.
pub fn limit_metadata(xml: &str, keep: &BTreeSet<String>) -> Option<String> {
    let mut changed = false;
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(s) = rest.find("<version>") {
        let Some(len) = rest[s..].find("</version>") else {
            break;
        };
        let value = &rest[s + "<version>".len()..s + len];
        let end = s + len + "</version>".len();
        // Only entries of the `<versions>` list are filtered: the line holding
        // the element goes with it.
        let in_list = xml[..xml.len() - rest.len() + s].rfind("<versions>")
            > xml[..xml.len() - rest.len() + s].rfind("</versions>");
        if in_list && !keep.contains(value.trim()) {
            changed = true;
            let line_start = rest[..s].rfind('\n').map_or(s, |i| {
                if rest[i + 1..s].trim().is_empty() {
                    i
                } else {
                    s
                }
            });
            out.push_str(&rest[..line_start]);
        } else {
            out.push_str(&rest[..end]);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    if !changed {
        return None;
    }
    if let Some(latest) = highest(keep.iter()) {
        out = replace_text(&out, "latest", latest);
    }
    if let Some(release) = highest(keep.iter().filter(|v| !v.ends_with("-SNAPSHOT"))) {
        out = replace_text(&out, "release", release);
    }
    Some(out)
}

/// The versions of the GA folder `dir` in the first leaf of the virtual
/// that has `priorityResolution:true` and holds the artifact.
async fn priority_versions(
    state: &SharedState,
    virt: &FmtRepo,
    dir: &str,
    path: &str,
) -> Option<BTreeSet<String>> {
    let root = policy::load(&state.db, &virt.key).await?;
    let walk = policy::virtual_walk(&state.db, &root, path).await;
    for leaf in walk.leaves {
        let Some(member) = hooks::repo(state, &leaf.key).await else {
            continue;
        };
        let priority = member
            .config
            .get("priorityResolution")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !priority {
            continue;
        }
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
             AND starts_with(path, $2) LIMIT 10000",
        )
        .bind(member.id)
        .bind(format!("{dir}/"))
        .fetch_all(&state.db)
        .await
        .ok()?;
        let versions = versions_under(dir, paths.iter().map(String::as_str));
        if !versions.is_empty() {
            return Some(versions);
        }
    }
    None
}

/// `after_read` of a maven virtual repository.
pub async fn after_read(
    state: &SharedState,
    repo: &FmtRepo,
    path: &str,
    response: Response,
) -> Response {
    if repo.rclass != "virtual" || response.status() != StatusCode::OK {
        return response;
    }
    if path.ends_with(".pom") {
        let policy = PomCleanup::of(&repo.config);
        if policy == PomCleanup::Nothing {
            return response;
        }
        return rewrite_body(response, |body| clean_pom(body, policy)).await;
    }
    let Some(dir) = ga_metadata(path) else {
        return response;
    };
    let Some(keep) = priority_versions(state, repo, dir, path).await else {
        return response;
    };
    rewrite_body(response, |body| {
        let xml = std::str::from_utf8(body).ok()?;
        limit_metadata(xml, &keep).map(String::into_bytes)
    })
    .await
}

/// The response with its body replaced by `edit`'s result (kept when `edit`
/// answers `None`). Length and checksum headers of the old body are dropped.
async fn rewrite_body(response: Response, edit: impl FnOnce(&[u8]) -> Option<Vec<u8>>) -> Response {
    let too_big = response
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .is_some_and(|n| n > MAX_BODY);
    if too_big {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: only `.pom` and `maven-metadata.xml` bodies, Content-Length pre-checked and
    // capped at MAX_BODY (16 MiB) (#1608)
    let bytes = match to_bytes(body, MAX_BODY).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "virtual maven body could not be read");
            return Response::from_parts(parts, Body::empty());
        }
    };
    let Some(edited) = edit(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    for name in [
        header::CONTENT_LENGTH.as_str(),
        header::ETAG.as_str(),
        "x-checksum-sha1",
        "x-checksum-sha256",
        "x-checksum-md5",
        "x-checksum",
        "x-artifactory-checksum",
    ] {
        parts.headers.remove(name);
    }
    Response::from_parts(parts, Body::from(edited))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const POM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0"><modelVersion>4.0.0</modelVersion>
<!-- <repositories>commented</repositories> -->
<repositories><repository><id>act</id><url>https://active.example.invalid/repo</url></repository></repositories>
<pluginRepositories><pluginRepository><id>actp</id><url>https://plugin.example.invalid/repo</url></pluginRepository></pluginRepositories>
<profiles><profile><id>inact</id><repositories><repository><id>c</id><url>https://inactive.example.invalid/repo</url></repository></repositories><pluginRepositories/></profile></profiles>
</project>
"#;

    #[test]
    fn policy_comes_from_the_config() {
        assert_eq!(PomCleanup::of(&json!({})), PomCleanup::Nothing);
        assert_eq!(
            PomCleanup::of(&json!({"pomRepositoryReferencesCleanupPolicy": "nothing"})),
            PomCleanup::Nothing
        );
        assert_eq!(
            PomCleanup::of(
                &json!({"pomRepositoryReferencesCleanupPolicy": "discard_active_reference"})
            ),
            PomCleanup::Active
        );
        assert_eq!(
            PomCleanup::of(
                &json!({"pomRepositoryReferencesCleanupPolicy": "discard_any_reference"})
            ),
            PomCleanup::Any
        );
    }

    #[test]
    fn active_cleanup_keeps_profiles_and_comments() {
        let out =
            String::from_utf8(clean_pom(POM.as_bytes(), PomCleanup::Active).unwrap()).unwrap();
        assert!(!out.contains("//active.example.invalid"), "{out}");
        assert!(!out.contains("//plugin.example.invalid"), "{out}");
        assert!(out.contains("inactive.example.invalid"), "{out}");
        assert!(out.contains("<pluginRepositories/>"), "{out}");
        assert!(out.contains("<!-- <repositories>commented</repositories> -->"));
        assert!(out.contains("<modelVersion>4.0.0</modelVersion>"));
        assert!(out.ends_with("</project>\n"));
    }

    #[test]
    fn any_cleanup_drops_every_reference() {
        let out = String::from_utf8(clean_pom(POM.as_bytes(), PomCleanup::Any).unwrap()).unwrap();
        assert!(!out.contains("example.invalid"), "{out}");
        assert!(!out.contains("<pluginRepositories/>"), "{out}");
        assert!(out.contains("<profile><id>inact</id></profile>"), "{out}");
        assert!(out.contains("<!-- <repositories>commented</repositories> -->"));
    }

    #[test]
    fn cleanup_without_references_or_policy_changes_nothing() {
        assert!(clean_pom(POM.as_bytes(), PomCleanup::Nothing).is_none());
        let plain = "<project><artifactId>a</artifactId></project>";
        assert!(clean_pom(plain.as_bytes(), PomCleanup::Any).is_none());
        assert!(clean_pom(b"<project><repositories>", PomCleanup::Any).is_none());
    }

    #[test]
    fn only_ga_metadata_paths_are_limited() {
        assert_eq!(
            ga_metadata("org/ep/pr/maven-metadata.xml"),
            Some("org/ep/pr")
        );
        assert_eq!(
            ga_metadata("org/ep/pr/1.0-SNAPSHOT/maven-metadata.xml"),
            None
        );
        assert_eq!(ga_metadata("maven-metadata.xml"), None);
        assert_eq!(ga_metadata("org/ep/pr/pr-1.0.pom"), None);
    }

    #[test]
    fn versions_come_from_files_directly_in_version_folders() {
        let paths = [
            "org/ep/pr/2.0/pr-2.0.pom",
            "org/ep/pr/2.0/pr-2.0.jar",
            "org/ep/pr/2.1-SNAPSHOT/pr-2.1-20260101.101010-1.jar",
            "org/ep/pr/maven-metadata.xml",
            "org/ep/pr/x/y/z.jar",
            "org/ep/prx/9.0/prx-9.0.pom",
        ];
        let got = versions_under("org/ep/pr", paths);
        assert_eq!(
            got.into_iter().collect::<Vec<_>>(),
            vec!["2.0".to_string(), "2.1-SNAPSHOT".to_string()]
        );
    }

    #[test]
    fn metadata_is_limited_to_the_kept_versions() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<metadata>\n  <groupId>org.ep</groupId>\n  <artifactId>pr</artifactId>\n  <versioning>\n    <latest>3.0</latest>\n    <release>3.0</release>\n    <versions>\n      <version>1.0</version>\n      <version>2.0</version>\n      <version>3.0</version>\n    </versions>\n  </versioning>\n</metadata>\n";
        let keep: BTreeSet<String> = ["2.0".to_string()].into();
        let out = limit_metadata(xml, &keep).unwrap();
        assert!(out.contains("<version>2.0</version>"), "{out}");
        assert!(!out.contains("<version>1.0</version>"), "{out}");
        assert!(!out.contains("<version>3.0</version>"), "{out}");
        assert!(out.contains("<latest>2.0</latest>"), "{out}");
        assert!(out.contains("<release>2.0</release>"), "{out}");
        assert!(
            out.contains("    <versions>\n      <version>2.0</version>\n    </versions>"),
            "{out}"
        );
        let all: BTreeSet<String> = ["1.0", "2.0", "3.0"].map(String::from).into();
        assert!(limit_metadata(xml, &all).is_none());
    }

    #[test]
    fn a_project_version_outside_the_list_is_kept() {
        let xml = "<metadata><version>9.0</version><versioning><versions><version>1.0</version><version>2.0</version></versions></versioning></metadata>";
        let keep: BTreeSet<String> = ["2.0-SNAPSHOT".to_string(), "2.0".to_string()].into();
        let out = limit_metadata(xml, &keep).unwrap();
        assert!(out.starts_with("<metadata><version>9.0</version>"), "{out}");
        assert!(
            out.contains("<versions><version>2.0</version></versions>"),
            "{out}"
        );
    }

    #[allow(clippy::disallowed_methods)] // test-only, bounded
    async fn body_of(resp: Response) -> String {
        String::from_utf8(to_bytes(resp.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn body_rewrite_drops_stale_headers() {
        let resp = Response::builder()
            .header(header::CONTENT_LENGTH, "3")
            .header("x-checksum-sha1", "abc")
            .header(header::CONTENT_TYPE, "application/xml")
            .body(Body::from("abc"))
            .unwrap();
        let out = rewrite_body(resp, |b| Some([b, b"d"].concat())).await;
        assert!(out.headers().get("x-checksum-sha1").is_none());
        assert!(out.headers().get(header::CONTENT_LENGTH).is_none());
        assert!(out.headers().get(header::CONTENT_TYPE).is_some());
        assert_eq!(body_of(out).await, "abcd");

        let resp = Response::builder()
            .header("x-checksum-sha1", "abc")
            .body(Body::from("abc"))
            .unwrap();
        let out = rewrite_body(resp, |_| None).await;
        assert!(out.headers().get("x-checksum-sha1").is_some());
        assert_eq!(body_of(out).await, "abc");
    }

    #[tokio::test]
    async fn non_virtual_or_failed_reads_pass_through() {
        let state = crate::compat::tests::test_state();
        let mut repo = FmtRepo {
            id: uuid::Uuid::nil(),
            key: "v".into(),
            rclass: "local".into(),
            package_type: "maven".into(),
            config: json!({"pomRepositoryReferencesCleanupPolicy": "discard_any_reference"}),
        };
        let resp = Response::new(Body::from(POM));
        let out = after_read(&state, &repo, "a/b/1/b-1.pom", resp).await;
        assert_eq!(body_of(out).await, POM);
        repo.rclass = "virtual".into();
        let resp = Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from(POM))
            .unwrap();
        let out = after_read(&state, &repo, "a/b/1/b-1.pom", resp).await;
        assert_eq!(body_of(out).await, POM);
        let out = after_read(
            &state,
            &repo,
            "a/b/1/b-1.pom",
            Response::new(Body::from(POM)),
        )
        .await;
        assert!(!body_of(out).await.contains("example.invalid"));
        let out = after_read(
            &state,
            &repo,
            "a/b/1/b-1.jar",
            Response::new(Body::from(POM)),
        )
        .await;
        assert_eq!(body_of(out).await, POM);
        repo.config = json!({});
        let out = after_read(
            &state,
            &repo,
            "a/b/1/b-1.pom",
            Response::new(Body::from(POM)),
        )
        .await;
        assert_eq!(body_of(out).await, POM);
    }
}
