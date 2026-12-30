//! VCS remotes (plan C10) under `$AF/api/vcs/<op>/<key>/<org>/<project>/...`.
//!
//! A `vcs` remote fronts a git host. The fork has no handler for it; this
//! module answers what the original does:
//!
//! - **`branches` / `tags`:** `[{name, commitId, isBranch}]`, read from the
//!   upstream's git smart-HTTP ref advertisement
//!   (`info/refs?service=git-upload-pack`), so no provider REST API (and no
//!   rate limit) is involved; an annotated tag lists its peeled commit.
//! - **`refs`:** that advertisement as is.
//! - **`downloadBranch|Tag|Commit|Release`** (`?ext=`, default `tar.gz`):
//!   the source archive, fetched through the provider's URL template
//!   ([`archive_url`]) and cached under `<org>/<project>/<kind>/<ref>/`.
//! - **`downloadBranchFile|TagFile`** (`<ref>!<file>`): one file of the tree.
//!
//! An unknown project answers `404`.

use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::huggingface::upstream_url;
use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo};
use crate::compat::formats::lang::readable;
use crate::models::repository::RepositoryFormat;

/// Largest ref advertisement read.
const REFS_CAP: usize = 16 << 20;

/// What a download names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Branch,
    Tag,
    Commit,
    Release,
}

impl Kind {
    /// The cache folder below `<org>/<project>/`.
    pub fn dir(self) -> &'static str {
        match self {
            Kind::Branch => "branches",
            Kind::Tag => "tags",
            Kind::Commit => "commits",
            Kind::Release => "releases",
        }
    }

    fn op(self) -> &'static str {
        match self {
            Kind::Branch => "Branch",
            Kind::Tag => "Tag",
            Kind::Commit => "Commit",
            Kind::Release => "Release",
        }
    }
}

/// A VCS API operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `branches` (`true`) or `tags` (`false`).
    List(bool),
    Refs,
    Archive(Kind, String),
    File(Kind, String, String),
}

/// A parsed request: the repository key, the project and the operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub key: String,
    pub org: String,
    pub project: String,
    pub op: Op,
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\'])
}

/// A ref or file path: no empty, `.` or `..` segments.
fn valid_path(s: &str) -> bool {
    !s.is_empty() && s.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// The call of `GET $AF/api/vcs/<op>/<rest>` (`rest` still encoded).
pub fn parse(op: &str, rest: &str) -> Option<Call> {
    let mut segs = rest.splitn(4, '/');
    let key = decode(segs.next()?);
    let org = decode(segs.next()?);
    let project = decode(segs.next()?.trim_end_matches(".git"));
    let tail = segs.next().map(decode).unwrap_or_default();
    if !valid_name(&key) || !valid_name(&org) || !valid_name(&project) {
        return None;
    }
    let tail = tail.trim_end_matches('/').to_string();
    let kind = |k: &str| match k {
        "Branch" => Some(Kind::Branch),
        "Tag" => Some(Kind::Tag),
        "Commit" => Some(Kind::Commit),
        "Release" => Some(Kind::Release),
        _ => None,
    };
    let op = match op {
        "branches" | "tags" if tail.is_empty() => Op::List(op == "branches"),
        "refs" if tail.is_empty() => Op::Refs,
        _ => {
            let what = op.strip_prefix("download")?;
            if let Some(k) = what.strip_suffix("File") {
                let k = kind(k).filter(|k| matches!(k, Kind::Branch | Kind::Tag))?;
                let (r, file) = tail.split_once('!')?;
                let file = file.trim_start_matches('/');
                if !valid_path(r) || !valid_path(file) {
                    return None;
                }
                Op::File(k, r.to_string(), file.to_string())
            } else {
                if !valid_path(&tail) || tail.contains('!') {
                    return None;
                }
                Op::Archive(kind(what)?, tail)
            }
        }
    };
    Some(Call {
        key,
        org,
        project,
        op,
    })
}

/// The archive extension of `?ext=` (`tar.gz` by default).
pub fn ext(query: Option<&str>) -> Option<String> {
    let ext = query
        .into_iter()
        .flat_map(|q| q.split('&'))
        .find_map(|p| p.strip_prefix("ext="))
        .map(decode)
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "tar.gz".to_string());
    let ok = ext
        .trim_start_matches('.')
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.');
    ok.then(|| ext.trim_start_matches('.').to_string())
}

// --------------------------------------------------------------- git refs ----

/// One advertised ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRef {
    pub name: String,
    pub commit: String,
    pub branch: bool,
}

/// The `(sha, refname)` lines of a smart-HTTP ref advertisement (pkt-lines;
/// the service banner, flushes and capabilities are skipped).
pub fn pkt_refs(body: &[u8]) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 4 <= body.len() {
        let len = usize::from_str_radix(std::str::from_utf8(&body[at..at + 4]).ok()?, 16).ok()?;
        if len < 4 {
            at += 4;
            continue;
        }
        let line = body.get(at + 4..at + len)?;
        at += len;
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end_matches('\n');
        let line = line.split('\0').next().unwrap_or_default();
        if line.starts_with('#') {
            continue;
        }
        if let Some((sha, name)) = line.split_once(' ') {
            if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                out.push((sha.to_string(), name.to_string()));
            }
        }
    }
    (at == body.len()).then_some(out)
}

/// The branches and tags of an advertisement; an annotated tag carries its
/// peeled commit (`refs/tags/<t>^{}`).
pub fn git_refs(lines: &[(String, String)]) -> Vec<GitRef> {
    let mut out: Vec<GitRef> = Vec::new();
    for (sha, name) in lines {
        if let Some(b) = name.strip_prefix("refs/heads/") {
            out.push(GitRef {
                name: b.to_string(),
                commit: sha.clone(),
                branch: true,
            });
        } else if let Some(t) = name.strip_prefix("refs/tags/") {
            if let Some(t) = t.strip_suffix("^{}") {
                if let Some(r) = out.iter_mut().find(|r| !r.branch && r.name == t) {
                    r.commit = sha.clone();
                }
            } else {
                out.push(GitRef {
                    name: t.to_string(),
                    commit: sha.clone(),
                    branch: false,
                });
            }
        }
    }
    out
}

/// The `branches` (`true`) or `tags` document.
pub fn list_doc(refs: &[GitRef], branches: bool) -> Value {
    Value::Array(
        refs.iter()
            .filter(|r| r.branch == branches)
            .map(|r| json!({ "name": r.name, "commitId": r.commit, "isBranch": r.branch }))
            .collect(),
    )
}

// -------------------------------------------------------------- providers ----

/// Where a provider lives: its kind and the upstream URL (no trailing `/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub kind: String,
    pub upstream: String,
    /// `vcsGitDownloadUrl` (`CUSTOM`): `{0}` org, `{1}` project, `{2}` ref,
    /// `{3}` extension; relative to the upstream unless absolute.
    pub template: String,
}

fn enc(s: &str) -> String {
    s.split('/')
        .map(|p| urlencoding::encode(p).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// An upstream that is itself an Artifactory vcs remote
/// (`<base>/api/vcs/<key>`): `(base, key)`.
fn artifactory_parts(upstream: &str) -> (String, String) {
    match upstream.rsplit_once('/') {
        Some((base, key)) => (
            base.trim_end_matches("/api/vcs").to_string(),
            key.to_string(),
        ),
        None => (upstream.to_string(), String::new()),
    }
}

impl Provider {
    /// The ref advertisement URL of `org/project`.
    pub fn refs_url(&self, org: &str, project: &str) -> String {
        let (u, o, p) = (&self.upstream, enc(org), enc(project));
        match self.kind.as_str() {
            "STASH" | "OLDSTASH" => {
                format!("{u}/scm/{o}/{p}.git/info/refs?service=git-upload-pack")
            }
            "ARTIFACTORY" => {
                let (base, key) = artifactory_parts(u);
                format!("{base}/api/vcs/refs/{key}/{o}/{p}")
            }
            _ => format!("{u}/{o}/{p}.git/info/refs?service=git-upload-pack"),
        }
    }

    /// The source archive URL of `reference`.
    pub fn archive_url(
        &self,
        kind: Kind,
        org: &str,
        project: &str,
        reference: &str,
        ext: &str,
    ) -> String {
        let (u, o, p, r) = (&self.upstream, enc(org), enc(project), enc(reference));
        match self.kind.as_str() {
            "GITLAB" => format!(
                "{u}/{o}/{p}/-/archive/{r}/{p}-{}.{ext}",
                file_ref(reference)
            ),
            "BITBUCKET" => format!("{u}/{o}/{p}/get/{r}.{ext}"),
            "STASH" => format!(
                "{u}/rest/api/1.0/projects/{o}/repos/{p}/archive?at={}&format={ext}",
                urlencoding::encode(reference)
            ),
            "OLDSTASH" => format!(
                "{u}/plugins/servlet/archive/projects/{o}/repos/{p}?at={}&format={ext}",
                urlencoding::encode(reference)
            ),
            "ARTIFACTORY" => {
                let (base, key) = artifactory_parts(u);
                format!(
                    "{base}/api/vcs/download{}/{key}/{o}/{p}/{r}?ext={ext}",
                    kind.op()
                )
            }
            "CUSTOM" if !self.template.is_empty() => {
                let t = self
                    .template
                    .replace("{0}", &o)
                    .replace("{1}", &p)
                    .replace("{2}", &r)
                    .replace("{3}", ext);
                if t.starts_with("http://") || t.starts_with("https://") {
                    t
                } else {
                    format!("{u}/{}", t.trim_start_matches('/'))
                }
            }
            // GITHUB, GITHUBENTERPRISE and a CUSTOM without a template.
            _ => format!("{u}/{o}/{p}/archive/{r}.{ext}"),
        }
    }

    /// The raw URL of `file` at `reference`.
    pub fn file_url(
        &self,
        kind: Kind,
        org: &str,
        project: &str,
        reference: &str,
        file: &str,
    ) -> String {
        let (u, o, p, r, f) = (
            &self.upstream,
            enc(org),
            enc(project),
            enc(reference),
            enc(file),
        );
        match self.kind.as_str() {
            "GITLAB" => format!("{u}/{o}/{p}/-/raw/{r}/{f}"),
            "STASH" | "OLDSTASH" => format!(
                "{u}/projects/{o}/repos/{p}/raw/{f}?at={}",
                urlencoding::encode(reference)
            ),
            "ARTIFACTORY" => {
                let (base, key) = artifactory_parts(u);
                format!(
                    "{base}/api/vcs/download{}File/{key}/{o}/{p}/{r}!{f}",
                    kind.op()
                )
            }
            _ => format!("{u}/{o}/{p}/raw/{r}/{f}"),
        }
    }
}

/// A ref as part of a file name (`feature/x` → `feature-x`).
fn file_ref(reference: &str) -> String {
    reference.replace('/', "-")
}

/// The cache path of an archive.
pub fn archive_cache(kind: Kind, org: &str, project: &str, reference: &str, ext: &str) -> String {
    format!(
        "{org}/{project}/{}/{reference}/{project}-{}.{ext}",
        kind.dir(),
        file_ref(reference)
    )
}

/// The cache path of a single file.
pub fn file_cache(kind: Kind, org: &str, project: &str, reference: &str, file: &str) -> String {
    format!("{org}/{project}/{}/{reference}/files/{file}", kind.dir())
}

/// The provider settings of a vcs remote.
pub fn provider(config: &Value, upstream: String) -> Provider {
    let s = |k: &str, d: &str| {
        config
            .get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(d)
            .to_string()
    };
    Provider {
        kind: s("vcsGitProvider", "GITHUB").to_ascii_uppercase(),
        upstream,
        template: s("vcsGitDownloadUrl", ""),
    }
}

// ------------------------------------------------------------------ serve ----

fn not_found(org: &str, project: &str) -> Response {
    ArtifactoryError::not_found(format!("Could not find VCS repository {org}/{project}"))
        .into_response()
}

/// Answer `$AF/api/vcs/<op>/<rest>`; `Err` hands the request back.
pub async fn serve(
    state: &SharedState,
    op: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return Err(Box::new(request));
    }
    // `api/vcs/<segment>` alone: the repository-root answer (CLOUD-071).
    if rest.trim_matches('/').is_empty() {
        return Ok(StatusCode::OK.into_response());
    }
    let Some(call) = parse(op, rest) else {
        // `api/vcs/<key>/<path>`: an arbitrary upstream file of the remote
        // (CLOUD-055), fetched as `<url>/<path>` and cached at `<path>`.
        if let Some(repo) = hooks::repo(state, op)
            .await
            .filter(|r| r.package_type == "vcs")
        {
            return Ok(serve_upstream_file(state, &repo, rest, request).await);
        }
        return Ok(ArtifactoryError::not_found("Not Found").into_response());
    };
    let Some(repo) = hooks::repo(state, &call.key)
        .await
        .filter(|r| r.package_type == "vcs")
    else {
        return Ok(
            ArtifactoryError::not_found(format!("Repository {} not found", call.key))
                .into_response(),
        );
    };
    if let Err(refused) = readable(request.headers(), &repo.key).await {
        return Ok(refused);
    }
    if repo.rclass != "remote" {
        return Ok(
            ArtifactoryError::bad_request("VCS operations need a remote repository")
                .into_response(),
        );
    }
    let query = request.uri().query().map(str::to_string);
    let is_head = request.method() == Method::HEAD;
    drop(request);
    Ok(answer(state, &repo, call, query.as_deref(), is_head).await)
}

/// `GET $AF/api/vcs/<key>/<path>` on a vcs remote: the upstream file
/// `<url>/<path>`, cached at `<path>`; a local answers `400`.
async fn serve_upstream_file(
    state: &SharedState,
    repo: &FmtRepo,
    rest: &str,
    request: Request,
) -> Response {
    let path = decode(rest.trim_matches('/'));
    if !valid_path(&path) {
        return ArtifactoryError::not_found("Not Found").into_response();
    }
    if let Err(refused) = readable(request.headers(), &repo.key).await {
        return refused;
    }
    if repo.rclass != "remote" {
        return ArtifactoryError::bad_request("VCS operations need a remote repository")
            .into_response();
    }
    let is_head = request.method() == Method::HEAD;
    drop(request);
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        upstream_url(state, repo).await,
    ) else {
        return ArtifactoryError::not_found("Not Found").into_response();
    };
    let url = upstream_file_url(&upstream, &path);
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    let content_type = mime_guess::from_path(&path)
        .first_raw()
        .unwrap_or("application/octet-stream");
    let fetched = proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.id,
        &repo.key,
        &upstream,
        &url,
        &path,
        RepositoryFormat::Generic,
        is_head,
    )
    .await
    .and_then(|r| proxy_helpers::stream_fetch_result(r, content_type, Some(&name)));
    match fetched {
        Ok(resp) => resp,
        Err(resp) if resp.status().is_client_error() => {
            ArtifactoryError::not_found(format!("Could not find {path}")).into_response()
        }
        Err(resp) => crate::compat::content::translate(&Method::GET, resp).await,
    }
}

/// `<upstream>/<path>`, the path segments percent-encoded.
fn upstream_file_url(upstream: &str, path: &str) -> String {
    format!("{}/{}", upstream.trim_end_matches('/'), enc(path))
}

/// Whether `reference` is a tag of `org/project` on the remote's git host
/// (read from the cached ref advertisement); `false` when unknown.
pub(crate) async fn is_tag(
    state: &SharedState,
    repo: &FmtRepo,
    org: &str,
    project: &str,
    reference: &str,
) -> bool {
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        upstream_url(state, repo).await,
    ) else {
        return false;
    };
    let url = provider(&repo.config, upstream.clone()).refs_url(org, project);
    let cache = format!("{org}/{project}/info/refs");
    let Ok((body, _)) = proxy_helpers::proxy_fetch_capped_with_cache_key(
        proxy, repo.id, &repo.key, &upstream, &url, &cache, REFS_CAP,
    )
    .await
    else {
        return false;
    };
    pkt_refs(&body).is_some_and(|lines| {
        git_refs(&lines)
            .iter()
            .any(|r| !r.branch && r.name == reference)
    })
}

/// Answer one VCS call through the remote `repo` (also used by the bower
/// remote's git routes).
pub(crate) async fn answer(
    state: &SharedState,
    repo: &FmtRepo,
    call: Call,
    query: Option<&str>,
    is_head: bool,
) -> Response {
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        upstream_url(state, repo).await,
    ) else {
        return not_found(&call.org, &call.project);
    };
    let provider = provider(&repo.config, upstream.clone());
    let (org, project) = (call.org.as_str(), call.project.as_str());
    let (fetch, cache, name, content_type) = match &call.op {
        Op::List(_) | Op::Refs => {
            let url = provider.refs_url(org, project);
            let cache = format!("{org}/{project}/info/refs");
            let fetched = proxy_helpers::proxy_fetch_capped_with_cache_key(
                proxy, repo.id, &repo.key, &upstream, &url, &cache, REFS_CAP,
            )
            .await;
            let Ok((body, _)) = fetched else {
                return not_found(org, project);
            };
            return match call.op {
                Op::Refs => {
                    (StatusCode::OK, [(header::CONTENT_TYPE, "text/plain")], body).into_response()
                }
                Op::List(branches) => match pkt_refs(&body) {
                    Some(lines) => {
                        axum::Json(list_doc(&git_refs(&lines), branches)).into_response()
                    }
                    None => not_found(org, project),
                },
                _ => unreachable!("refs or list"),
            };
        }
        Op::Archive(kind, reference) => {
            let Some(ext) = ext(query) else {
                return ArtifactoryError::bad_request("Invalid archive extension").into_response();
            };
            (
                provider.archive_url(*kind, org, project, reference, &ext),
                archive_cache(*kind, org, project, reference, &ext),
                format!("{project}-{}.{ext}", file_ref(reference)),
                if ext == "zip" {
                    "application/zip"
                } else {
                    "application/x-gzip"
                },
            )
        }
        Op::File(kind, reference, file) => (
            provider.file_url(*kind, org, project, reference, file),
            file_cache(*kind, org, project, reference, file),
            file.rsplit('/').next().unwrap_or(file).to_string(),
            "application/octet-stream",
        ),
    };
    let fetched = proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.id,
        &repo.key,
        &upstream,
        &fetch,
        &cache,
        RepositoryFormat::Generic,
        is_head,
    )
    .await
    .and_then(|r| proxy_helpers::stream_fetch_result(r, content_type, Some(&name)));
    match fetched {
        Ok(resp) => resp,
        Err(resp) if resp.status().is_client_error() => not_found(org, project),
        Err(resp) => crate::compat::content::translate(&Method::GET, resp).await,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn p(op: &str, rest: &str) -> Option<Op> {
        parse(op, rest).map(|c| c.op)
    }

    #[test]
    fn parses_operations() {
        let c = parse("branches", "r/octocat/Hello-World").unwrap();
        assert_eq!((c.key.as_str(), c.org.as_str()), ("r", "octocat"));
        assert_eq!(c.project, "Hello-World");
        assert_eq!(c.op, Op::List(true));
        assert_eq!(p("tags", "r/o/p.git"), Some(Op::List(false)));
        assert_eq!(p("refs", "r/o/p/"), Some(Op::Refs));
        assert_eq!(
            p("downloadBranch", "r/o/p/feature%2Fx"),
            Some(Op::Archive(Kind::Branch, "feature/x".into()))
        );
        assert_eq!(
            p("downloadCommit", "r/o/p/abc"),
            Some(Op::Archive(Kind::Commit, "abc".into()))
        );
        assert_eq!(
            p("downloadRelease", "r/o/p/v1"),
            Some(Op::Archive(Kind::Release, "v1".into()))
        );
        assert_eq!(
            p("downloadTagFile", "r/o/p/v1!package.json"),
            Some(Op::File(Kind::Tag, "v1".into(), "package.json".into()))
        );
        assert_eq!(
            p("downloadBranchFile", "r/o/p/main%21docs/a.md"),
            Some(Op::File(Kind::Branch, "main".into(), "docs/a.md".into()))
        );
    }

    #[test]
    fn refuses_malformed_calls() {
        for (op, rest) in [
            ("branches", "r/o"),
            ("branches", "r/o/p/extra"),
            ("refs", "r/o/p/x"),
            ("downloadBranch", "r/o/p"),
            ("downloadBranch", "r/o/p/../x"),
            ("downloadBranch", "r/o/p/a!b"),
            ("downloadCommitFile", "r/o/p/a!b"),
            ("downloadTagFile", "r/o/p/v1"),
            ("downloadTagFile", "r/o/p/v1!../x"),
            ("downloadNope", "r/o/p/x"),
            ("other", "r/o/p"),
            ("branches", "r/../p"),
        ] {
            assert_eq!(p(op, rest), None, "{op} {rest}");
        }
    }

    #[test]
    fn archive_extensions() {
        assert_eq!(ext(None).as_deref(), Some("tar.gz"));
        assert_eq!(ext(Some("a=1&ext=zip")).as_deref(), Some("zip"));
        assert_eq!(ext(Some("ext=.tar.gz")).as_deref(), Some("tar.gz"));
        assert_eq!(ext(Some("ext=")).as_deref(), Some("tar.gz"));
        assert_eq!(ext(Some("ext=a%2Fb")), None);
    }

    fn pkt(s: &str) -> String {
        format!("{:04x}{s}", s.len() + 4)
    }

    const A: &str = "7fd1a60b01f91b314f59955a4e4d4e80d8edf11d";
    const B: &str = "553c2077f0edc3d5dc5d17262f6aa498e69d6f8e";
    const C: &str = "b1b3f9723831141a31a1a7252a213e216ea76e56";

    fn advertisement() -> String {
        [
            pkt("# service=git-upload-pack\n"),
            "0000".to_string(),
            pkt(&format!(
                "{A} HEAD\0multi_ack symref=HEAD:refs/heads/master\n"
            )),
            pkt(&format!("{A} refs/heads/master\n")),
            pkt(&format!("{B} refs/heads/test\n")),
            pkt(&format!("{C} refs/pull/1/head\n")),
            pkt(&format!("{B} refs/tags/v1\n")),
            pkt(&format!("{C} refs/tags/v1^{{}}\n")),
            pkt(&format!("{A} refs/tags/light\n")),
            "0000".to_string(),
        ]
        .concat()
    }

    #[test]
    fn reads_the_ref_advertisement() {
        let lines = pkt_refs(advertisement().as_bytes()).unwrap();
        assert_eq!(lines.len(), 7);
        assert_eq!(lines[0], (A.to_string(), "HEAD".to_string()));
        let refs = git_refs(&lines);
        let branches = list_doc(&refs, true);
        assert_eq!(
            branches,
            json!([
                {"name": "master", "commitId": A, "isBranch": true},
                {"name": "test", "commitId": B, "isBranch": true},
            ])
        );
        let tags = list_doc(&refs, false);
        assert_eq!(
            tags,
            json!([
                {"name": "v1", "commitId": C, "isBranch": false},
                {"name": "light", "commitId": A, "isBranch": false},
            ])
        );
        assert_eq!(pkt_refs(b"zzzz"), None);
        assert_eq!(pkt_refs(b"00ffshort"), None);
        assert_eq!(pkt_refs(b"<html>not found</html>"), None);
    }

    fn prov(kind: &str, template: &str) -> Provider {
        Provider {
            kind: kind.into(),
            upstream: "https://h".into(),
            template: template.into(),
        }
    }

    #[test]
    fn provider_urls() {
        let gh = prov("GITHUB", "");
        assert_eq!(
            gh.refs_url("o", "p"),
            "https://h/o/p.git/info/refs?service=git-upload-pack"
        );
        assert_eq!(
            gh.archive_url(Kind::Branch, "o", "p", "main", "tar.gz"),
            "https://h/o/p/archive/main.tar.gz"
        );
        assert_eq!(
            gh.file_url(Kind::Tag, "o", "p", "v1", "a b/c"),
            "https://h/o/p/raw/v1/a%20b/c"
        );
        let gl = prov("GITLAB", "");
        assert_eq!(
            gl.archive_url(Kind::Branch, "o", "p", "f/x", "zip"),
            "https://h/o/p/-/archive/f/x/p-f-x.zip"
        );
        assert_eq!(
            gl.file_url(Kind::Branch, "o", "p", "m", "f"),
            "https://h/o/p/-/raw/m/f"
        );
        assert_eq!(
            prov("BITBUCKET", "").archive_url(Kind::Tag, "o", "p", "v1", "zip"),
            "https://h/o/p/get/v1.zip"
        );
        let stash = prov("STASH", "");
        assert_eq!(
            stash.refs_url("o", "p"),
            "https://h/scm/o/p.git/info/refs?service=git-upload-pack"
        );
        assert_eq!(
            stash.archive_url(Kind::Branch, "o", "p", "m", "zip"),
            "https://h/rest/api/1.0/projects/o/repos/p/archive?at=m&format=zip"
        );
        assert_eq!(
            stash.file_url(Kind::Branch, "o", "p", "m", "f"),
            "https://h/projects/o/repos/p/raw/f?at=m"
        );
        assert!(prov("OLDSTASH", "")
            .archive_url(Kind::Tag, "o", "p", "v", "zip")
            .starts_with("https://h/plugins/servlet/archive/projects/o/repos/p?at=v"));
        let custom = prov("CUSTOM", "{0}/{1}/archive/{2}.{3}");
        assert_eq!(
            custom.archive_url(Kind::Tag, "o", "p", "v1", "tar.gz"),
            "https://h/o/p/archive/v1.tar.gz"
        );
        assert_eq!(
            prov("CUSTOM", "https://x/{1}/{2}.{3}").archive_url(Kind::Tag, "o", "p", "v", "zip"),
            "https://x/p/v.zip"
        );
        let af = Provider {
            kind: "ARTIFACTORY".into(),
            upstream: "https://a/artifactory/api/vcs/up".into(),
            template: String::new(),
        };
        assert_eq!(
            af.refs_url("o", "p"),
            "https://a/artifactory/api/vcs/refs/up/o/p"
        );
        assert_eq!(
            af.archive_url(Kind::Release, "o", "p", "v", "zip"),
            "https://a/artifactory/api/vcs/downloadRelease/up/o/p/v?ext=zip"
        );
        assert_eq!(
            af.file_url(Kind::Tag, "o", "p", "v", "f"),
            "https://a/artifactory/api/vcs/downloadTagFile/up/o/p/v!f"
        );
    }

    #[test]
    fn provider_settings_and_cache_paths() {
        let p = provider(&json!({}), "https://h".into());
        assert_eq!(p.kind, "GITHUB");
        let p = provider(
            &json!({"vcsGitProvider": "custom", "vcsGitDownloadUrl": "{0}"}),
            "u".into(),
        );
        assert_eq!((p.kind.as_str(), p.template.as_str()), ("CUSTOM", "{0}"));
        assert_eq!(
            archive_cache(Kind::Branch, "o", "p", "master", "tar.gz"),
            "o/p/branches/master/p-master.tar.gz"
        );
        assert_eq!(
            archive_cache(Kind::Tag, "o", "p", "f/x", "zip"),
            "o/p/tags/f/x/p-f-x.zip"
        );
        assert_eq!(
            file_cache(Kind::Branch, "o", "p", "m", "a/b"),
            "o/p/branches/m/files/a/b"
        );
    }

    #[test]
    fn upstream_file_urls() {
        assert_eq!(
            upstream_file_url("https://github.com/", "robots.txt"),
            "https://github.com/robots.txt"
        );
        assert_eq!(
            upstream_file_url("https://h.example", "a b/c.txt"),
            "https://h.example/a%20b/c.txt"
        );
    }

    #[test]
    fn errors_are_not_found() {
        assert_eq!(not_found("o", "p").status(), StatusCode::NOT_FOUND);
    }
}
