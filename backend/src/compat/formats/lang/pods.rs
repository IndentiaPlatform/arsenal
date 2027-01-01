//! CocoaPods (plan L9): the CDN of `$AF/api/pods/<key>/...`.
//!
//! A pod `.tar.gz` stored in a local repository with one podspec in it
//! (`<name>.podspec` in the Ruby DSL, or `<name>.podspec.json`) is indexed
//! ([`PodsHooks`]): the row gets the pod's name and version and the native
//! cocoapods metadata, the podspec is kept as `.specs/<n>/<v>/<file>`, and the
//! CDN is rewritten as generated files under `.pod/cdn/`: `all_pods.txt`,
//! `all_pods_versions_<a>_<b>_<c>.txt` (first three hex digits of the MD5 of
//! the name, as the native CDN shards) and
//! `Specs/<a>/<b>/<c>/<n>/<v>/<n>.podspec.json`.
//!
//! For hosted repositories this module serves those files; a podspec's
//! `source` is rewritten to `{"http": "$AF/api/pods/<key>/pod/pkg/<n>/<v>"}`,
//! which serves the stored package. `CocoaPods-version.yml` is a seeded
//! descriptor (F0.10). Remotes and virtuals stay native.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::formats::urls::Bases;
use crate::formats::cocoapods as native;

use super::{content_uri, readable, stored};

/// Where the generated CDN lives.
const CDN_DIR: &str = ".pod/cdn";
/// Where the uploaded podspecs are kept.
const SPECS_DIR: &str = ".specs";
/// The seeded CDN descriptor (kept by the prune).
const VERSION_FILE: &str = ".pod/cdn/CocoaPods-version.yml";

/// A CDN read this module answers for hosted repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `all_pods.txt`.
    AllPods,
    /// `all_pods_versions_<a>_<b>_<c>.txt`.
    Shard(String),
    /// `Specs/<a>/<b>/<c>/<n>/<v>/<n>.podspec.json`.
    Spec { name: String, version: String },
    /// `pod/pkg/<n>/<v>`: the package.
    Package { name: String, version: String },
}

impl Op {
    /// The generated file a CDN read is served from (`None` for a package).
    pub fn stored_path(&self) -> Option<String> {
        match self {
            Op::AllPods => Some(format!("{CDN_DIR}/all_pods.txt")),
            Op::Shard(file) => Some(format!("{CDN_DIR}/{file}")),
            Op::Spec { name, version } => Some(spec_path(name, version)),
            Op::Package { .. } => None,
        }
    }
}

/// The operation of `<method> <rest>`; `None` for what the native handler
/// serves unchanged.
pub fn parse(method: &Method, rest: &str) -> Option<Op> {
    if !matches!(method, &Method::GET | &Method::HEAD) {
        return None;
    }
    let rest = rest.trim_matches('/');
    if rest == "all_pods.txt" {
        return Some(Op::AllPods);
    }
    if native::parse_cdn_index_file_name(rest).is_some() {
        return Some(Op::Shard(rest.to_string()));
    }
    if let Some(r) = rest.strip_prefix("pod/pkg/") {
        let (name, version) = r.split_once('/')?;
        return native::is_indexable_pod(name, version).then(|| Op::Package {
            name: name.into(),
            version: version.into(),
        });
    }
    let parts: Vec<&str> = rest.split('/').collect();
    if let ["Specs", a, b, c, name, version, file] = parts[..] {
        let ok = native::is_indexable_pod(name, version)
            && *file == format!("{name}.podspec.json")
            && native::cdn_shard_fragment(name) == [a, b, c];
        return ok.then(|| Op::Spec {
            name: name.into(),
            version: version.into(),
        });
    }
    None
}

/// The generated CDN podspec of a version.
pub fn spec_path(name: &str, version: &str) -> String {
    format!("{CDN_DIR}/{}", native::cdn_podspec_path(name, version))
}

/// The generated shard index listing `name`.
pub fn shard_path(name: &str) -> String {
    format!("{CDN_DIR}/{}", native::cdn_index_file_name(name))
}

/// A path that may hold a pod (not a generated file).
pub fn is_package(path: &str) -> bool {
    let path = path.trim_start_matches('/');
    !path.starts_with(".pod/")
        && !path.starts_with(".specs/")
        && (path.ends_with(".tar.gz") || path.ends_with(".tgz"))
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

/// The served podspec: its `source` points at the repository's package URL.
pub fn served_spec(mut spec: Value, af: &str, key: &str, name: &str, version: &str) -> Value {
    if let Some(o) = spec.as_object_mut() {
        o.insert(
            "source".into(),
            json!({ "http": format!("{af}/api/pods/{key}/pod/pkg/{name}/{version}") }),
        );
    }
    spec
}

// ------------------------------------------------------------------ serve ----

/// Answer a CocoaPods request this module owns; `Err` hands it to the
/// native handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(op) = parse(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "cocoapods" && hosted(&r.rclass))
    else {
        return Err(Box::new(request));
    };
    if let Err(resp) = readable(request.headers(), key).await {
        return Ok(resp);
    }
    let head = request.method() == Method::HEAD;
    let not_found = || ArtifactoryError::not_found("Not Found").into_response();
    if let Op::Package { name, version } = &op {
        return Ok(match package_path(state, repo.id, name, version).await {
            Ok(Some(path)) => stored(request, &content_uri(key, &path)).await,
            Ok(None) => not_found(),
            Err(e) => {
                tracing::warn!(error = %e, key, "Pod package not resolvable");
                not_found()
            }
        });
    }
    let Some(path) = op.stored_path() else {
        return Ok(not_found());
    };
    let body = match store::read(state, &repo.key, &path).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, key, path, "Pod CDN file not readable");
            None
        }
    };
    let (body, content_type) = match (&op, body) {
        (Op::Spec { name, version }, Some(b)) => {
            let Ok(spec) = serde_json::from_slice::<Value>(&b) else {
                return Ok(not_found());
            };
            let bases = Bases::of_request(request.headers(), request.uri());
            let spec = served_spec(spec, &bases.af, key, name, version);
            (Bytes::from(spec.to_string()), "application/json")
        }
        (Op::Spec { .. }, None) => return Ok(not_found()),
        // A hosted repository nothing was indexed in has no pod list yet
        // (REQ-AF-STORAGE-042: a fresh local answers 404).
        (Op::AllPods, None) => return Ok(not_found()),
        // An index nothing was written to yet is empty, as on the native CDN.
        (_, b) => (b.unwrap_or_default(), "text/plain"),
    };
    let len = body.len();
    let body = if head { Bytes::new() } else { body };
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
        ],
        body,
    )
        .into_response())
}

async fn package_path(
    state: &SharedState,
    repo_id: Uuid,
    name: &str,
    version: &str,
) -> Result<Option<String>, String> {
    arsenal_store::query_scalar(
        "SELECT a.path FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.name = $2 \
           AND a.version = $3 AND m.format = 'cocoapods' \
         ORDER BY a.created_at DESC LIMIT 1",
    )
    .bind(repo_id)
    .bind(name)
    .bind(version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())
}

// -------------------------------------------------------------- podspecs ----

/// The podspec in a pod archive: `(file name, podspec JSON, raw bytes)`.
/// A `.podspec.json` wins over a Ruby `.podspec`.
pub fn podspec_of_archive(data: &[u8]) -> Result<Option<(String, Value, Vec<u8>)>, String> {
    let wanted = |suffix: &'static str| {
        move |p: &std::path::Path| {
            p.file_name()
                .and_then(|f| f.to_str())
                .is_some_and(|f| !f.starts_with("._") && f.ends_with(suffix))
        }
    };
    let read = |suffix: &'static str| {
        let name = std::cell::RefCell::new(None::<String>);
        let found = crate::util::bounded_archive::read_metadata_from_tar_gz(data, |p| {
            let hit = wanted(suffix)(p);
            let mut n = name.borrow_mut();
            if hit && n.is_none() {
                // The reader stops at the first match; remember its name.
                *n = p.file_name().and_then(|f| f.to_str()).map(str::to_string);
            }
            hit
        });
        (found, name.into_inner())
    };
    if let (found, Some(file)) = read(".podspec.json") {
        if let Some(raw) = found.map_err(|e| e.to_string())? {
            let spec: Value =
                serde_json::from_slice(&raw).map_err(|e| format!("Invalid podspec JSON: {e}"))?;
            return Ok(Some((file, spec, raw)));
        }
    }
    if let (found, Some(file)) = read(".podspec") {
        if let Some(raw) = found.map_err(|e| e.to_string())? {
            let spec = ruby::parse(&String::from_utf8_lossy(&raw));
            return Ok(Some((file, spec, raw)));
        }
    }
    Ok(None)
}

/// A minimal reader of the podspec Ruby DSL: the literal attributes of the
/// `Pod::Spec.new do |s|` block become the podspec JSON the CDN serves.
/// Computed values (method calls, interpolation) are left out.
pub mod ruby {
    use serde_json::{json, Map, Value};

    /// The podspec JSON of a Ruby podspec.
    pub fn parse(text: &str) -> Value {
        let var = block_var(text).unwrap_or_else(|| "s".to_string());
        let lines: Vec<&str> = text.lines().collect();
        let mut spec = Map::new();
        let mut i = 0;
        while i < lines.len() {
            let line = strip_comment(lines[i]).trim().to_string();
            i += 1;
            let Some(stmt) = line.strip_prefix(&format!("{var}.")) else {
                continue;
            };
            let mut stmt = stmt.to_string();
            // Continue a statement over open brackets and trailing commas.
            while i < lines.len() && (open(&stmt) || stmt.trim_end().ends_with(',')) {
                stmt.push('\n');
                stmt.push_str(strip_comment(lines[i]));
                i += 1;
            }
            let heredoc = heredoc_tag(&stmt);
            if let Some((tag, squiggly)) = heredoc {
                let mut body = Vec::new();
                while i < lines.len() && lines[i].trim() != tag {
                    body.push(lines[i]);
                    i += 1;
                }
                i += 1;
                let text = if squiggly {
                    dedent(&body)
                } else {
                    body.join("\n")
                };
                if let Some((attr, _)) = stmt.split_once('=') {
                    set(
                        &mut spec,
                        attr.trim(),
                        Value::String(text.trim().to_string()),
                    );
                }
                continue;
            }
            statement(&mut spec, &stmt);
        }
        Value::Object(spec)
    }

    /// The block variable of `Pod::Spec.new do |s|`.
    fn block_var(text: &str) -> Option<String> {
        let at = text.find("Spec.new")?;
        let rest = &text[at..];
        let (_, after) = rest.split_once('|')?;
        let (var, _) = after.split_once('|')?;
        let var = var.trim();
        (!var.is_empty() && var.chars().all(|c| c.is_alphanumeric() || c == '_'))
            .then(|| var.to_string())
    }

    /// The line without a trailing `# comment` (outside strings).
    fn strip_comment(line: &str) -> &str {
        let mut quote = None;
        let mut escaped = false;
        for (i, c) in line.char_indices() {
            match quote {
                Some(q) => {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == q {
                        quote = None;
                    }
                }
                None if c == '\'' || c == '"' => quote = Some(c),
                None if c == '#' => return &line[..i],
                None => {}
            }
        }
        line
    }

    /// Whether the statement has unclosed brackets (outside strings).
    fn open(stmt: &str) -> bool {
        let mut depth = 0i32;
        let mut quote = None;
        let mut escaped = false;
        for c in stmt.chars() {
            match quote {
                Some(q) => {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == q {
                        quote = None;
                    }
                }
                None => match c {
                    '\'' | '"' => quote = Some(c),
                    '{' | '[' | '(' => depth += 1,
                    '}' | ']' | ')' => depth -= 1,
                    _ => {}
                },
            }
        }
        depth > 0
    }

    /// `(tag, squiggly)` of an assignment `= <<-TAG` / `= <<~TAG`.
    fn heredoc_tag(stmt: &str) -> Option<(String, bool)> {
        let (_, rhs) = stmt.split_once('=')?;
        let rhs = rhs.trim().strip_prefix("<<")?;
        let (squiggly, tag) = match rhs.chars().next()? {
            '~' => (true, &rhs[1..]),
            '-' => (false, &rhs[1..]),
            _ => (false, rhs),
        };
        let tag = tag.trim().trim_matches(|c| c == '\'' || c == '"');
        (!tag.is_empty() && tag.chars().all(|c| c.is_alphanumeric() || c == '_'))
            .then(|| (tag.to_string(), squiggly))
    }

    fn dedent(lines: &[&str]) -> String {
        let indent = lines
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start().len())
            .min()
            .unwrap_or(0);
        lines
            .iter()
            .map(|l| l.get(indent..).unwrap_or("").trim_end())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// One `<attr> = <values>` or `<method> <args>` statement.
    fn statement(spec: &mut Map<String, Value>, stmt: &str) {
        let (attr, rhs, assign) = match split_assignment(stmt) {
            Some((a, r)) => (a.trim(), r, true),
            None => {
                let end = stmt
                    .find(|c: char| c.is_whitespace() || c == '(')
                    .unwrap_or(stmt.len());
                (&stmt[..end], &stmt[end..], false)
            }
        };
        if !attr
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
            || attr.is_empty()
        {
            return;
        }
        let mut rhs = rhs.trim();
        if !assign {
            if let Some(inner) = rhs.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
                rhs = inner.trim();
            }
            if rhs.ends_with(" do") || rhs.contains(" do |") {
                return; // a block (subspec, ...)
            }
        }
        let Some(values) = Parser::new(rhs).list() else {
            return;
        };
        match (attr, assign) {
            ("dependency", false) => {
                let mut it = values.into_iter();
                let Some(Value::String(name)) = it.next() else {
                    return;
                };
                let reqs: Vec<Value> = it.filter(Value::is_string).collect();
                let deps = spec
                    .entry("dependencies")
                    .or_insert_with(|| json!({}))
                    .as_object_mut();
                if let Some(deps) = deps {
                    deps.insert(name, Value::Array(reqs));
                }
            }
            ("platform", true) => {
                let mut it = values.into_iter();
                let Some(Value::String(os)) = it.next() else {
                    return;
                };
                let target = it.next().unwrap_or(Value::Null);
                spec.insert("platforms".into(), json!({ os: target }));
            }
            (_, true) => {
                let value = if values.len() == 1 {
                    values.into_iter().next().unwrap_or(Value::Null)
                } else {
                    Value::Array(values)
                };
                set(spec, attr, value);
            }
            _ => {}
        }
    }

    /// `(attr, rhs)` of an assignment (`=` not part of `==`, `=>`, `<=`, ...).
    fn split_assignment(stmt: &str) -> Option<(&str, &str)> {
        let bytes = stmt.as_bytes();
        let i = stmt.find('=')?;
        let lhs = &stmt[..i];
        if lhs.contains(['\'', '"', '(', '{', '[']) {
            return None;
        }
        let prev = i.checked_sub(1).map(|p| bytes[p]);
        let next = bytes.get(i + 1).copied();
        if matches!(prev, Some(b'<' | b'>' | b'!' | b'=' | b'~'))
            || matches!(next, Some(b'=' | b'>' | b'~'))
        {
            return None;
        }
        Some((lhs, &stmt[i + 1..]))
    }

    /// `attr` → its JSON key: Ruby aliases, platform-scoped attributes.
    fn set(spec: &mut Map<String, Value>, attr: &str, value: Value) {
        let parts: Vec<&str> = attr.split('.').collect();
        match parts[..] {
            [a] => {
                let key = match a {
                    "author" => "authors",
                    "framework" => "frameworks",
                    "library" => "libraries",
                    "weak_framework" => "weak_frameworks",
                    "screenshot" => "screenshots",
                    other => other,
                };
                spec.insert(key.into(), value);
            }
            [os, "deployment_target"] => {
                if let Some(p) = spec
                    .entry("platforms")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                {
                    p.insert(os.into(), value);
                }
            }
            [os, a] => {
                if let Some(o) = spec.entry(os).or_insert_with(|| json!({})).as_object_mut() {
                    o.insert(a.into(), value);
                }
            }
            _ => {}
        }
    }

    /// A recursive-descent reader of Ruby literals.
    struct Parser<'a> {
        s: &'a [u8],
        text: &'a str,
        i: usize,
    }

    impl<'a> Parser<'a> {
        fn new(text: &'a str) -> Self {
            Self {
                s: text.as_bytes(),
                text,
                i: 0,
            }
        }

        fn ws(&mut self) {
            while self.i < self.s.len() && (self.s[self.i] as char).is_whitespace() {
                self.i += 1;
            }
        }

        fn peek(&self) -> Option<u8> {
            self.s.get(self.i).copied()
        }

        fn eat(&mut self, c: u8) -> bool {
            self.ws();
            if self.peek() == Some(c) {
                self.i += 1;
                true
            } else {
                false
            }
        }

        /// Comma-separated values up to the end; `None` if anything is not a
        /// literal.
        fn list(&mut self) -> Option<Vec<Value>> {
            let mut out = Vec::new();
            self.ws();
            if self.i >= self.s.len() {
                return None;
            }
            loop {
                out.push(self.value()?);
                if !self.eat(b',') {
                    break;
                }
            }
            self.ws();
            (self.i >= self.s.len()).then_some(out)
        }

        fn value(&mut self) -> Option<Value> {
            self.ws();
            match self.peek()? {
                b'\'' | b'"' => self.string().map(Value::String),
                b':' => {
                    self.i += 1;
                    if matches!(self.peek(), Some(b'\'' | b'"')) {
                        return self.string().map(Value::String);
                    }
                    self.word().map(Value::String)
                }
                b'{' => self.hash(),
                b'[' => self.array(),
                b'%' => self.words(),
                c if c == b'-' || c.is_ascii_digit() => self.number(),
                _ => match self.word()?.as_str() {
                    "true" => Some(Value::Bool(true)),
                    "false" => Some(Value::Bool(false)),
                    "nil" => Some(Value::Null),
                    _ => None,
                },
            }
        }

        fn word(&mut self) -> Option<String> {
            let start = self.i;
            while self.i < self.s.len()
                && (self.s[self.i].is_ascii_alphanumeric()
                    || matches!(self.s[self.i], b'_' | b'?' | b'!'))
            {
                self.i += 1;
            }
            (self.i > start).then(|| self.text[start..self.i].to_string())
        }

        fn string(&mut self) -> Option<String> {
            let q = self.peek()?;
            self.i += 1;
            let mut out = Vec::new();
            while let Some(c) = self.peek() {
                self.i += 1;
                if c == q {
                    return String::from_utf8(out).ok();
                }
                if c == b'\\' {
                    let e = self.peek()?;
                    self.i += 1;
                    match (q, e) {
                        (b'"', b'n') => out.push(b'\n'),
                        (b'"', b't') => out.push(b'\t'),
                        (_, e) if e == q || e == b'\\' => out.push(e),
                        (_, e) => {
                            out.push(b'\\');
                            out.push(e);
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            None
        }

        fn number(&mut self) -> Option<Value> {
            let start = self.i;
            if self.peek() == Some(b'-') {
                self.i += 1;
            }
            while self.i < self.s.len()
                && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.')
            {
                self.i += 1;
            }
            let n = &self.text[start..self.i];
            if let Ok(i) = n.parse::<i64>() {
                return Some(json!(i));
            }
            // `1.0` keeps its spelling (a version, not a float).
            (n.parse::<f64>().is_ok()).then(|| Value::String(n.to_string()))
        }

        fn array(&mut self) -> Option<Value> {
            self.i += 1;
            let mut out = Vec::new();
            loop {
                if self.eat(b']') {
                    return Some(Value::Array(out));
                }
                out.push(self.value()?);
                if !self.eat(b',') {
                    return self.eat(b']').then_some(Value::Array(out));
                }
            }
        }

        /// `%w[a b]`, `%w(a b)`, `%w{a b}`.
        fn words(&mut self) -> Option<Value> {
            self.i += 1;
            if !matches!(self.peek(), Some(b'w' | b'W')) {
                return None;
            }
            self.i += 1;
            let close = match self.peek()? {
                b'[' => b']',
                b'(' => b')',
                b'{' => b'}',
                _ => return None,
            };
            self.i += 1;
            let start = self.i;
            while self.peek()? != close {
                self.i += 1;
            }
            let inner = &self.text[start..self.i];
            self.i += 1;
            Some(Value::Array(
                inner
                    .split_whitespace()
                    .map(|w| Value::String(w.into()))
                    .collect(),
            ))
        }

        fn hash(&mut self) -> Option<Value> {
            self.i += 1;
            let mut out = Map::new();
            loop {
                if self.eat(b'}') {
                    return Some(Value::Object(out));
                }
                self.ws();
                let key = match self.peek()? {
                    b':' => {
                        self.i += 1;
                        if matches!(self.peek(), Some(b'\'' | b'"')) {
                            self.string()?
                        } else {
                            self.word()?
                        }
                    }
                    b'\'' | b'"' => self.string()?,
                    _ => self.word()?,
                };
                self.ws();
                if self.s[self.i..].starts_with(b"=>") {
                    self.i += 2;
                } else if !self.eat(b':') {
                    return None;
                }
                let v = self.value()?;
                out.insert(key, v);
                if !self.eat(b',') {
                    return self.eat(b'}').then_some(Value::Object(out));
                }
            }
        }
    }
}

// ------------------------------------------------------------------ hooks ----

/// Index the pod stored at `path` from its own podspec, then rewrite the
/// CDN. `Ok(false)` for anything that is not a pod.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    if !hosted(&repo.rclass) || !is_package(path) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let found = tokio::task::spawn_blocking(move || podspec_of_archive(&bytes))
        .await
        .map_err(|e| e.to_string())??;
    let Some((file, spec, raw)) = found else {
        return Ok(false);
    };
    let (Some(name), Some(version)) = (
        spec.get("name").and_then(Value::as_str),
        spec.get("version").and_then(Value::as_str),
    ) else {
        return Ok(false);
    };
    if !native::is_indexable_pod(name, version) {
        return Ok(false);
    }
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(name)
    .bind(version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let metadata = json!({
        "podspec": spec,
        "filename": store::file_name(path),
        "podspec_file": file,
    });
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'cocoapods', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2, format = 'cocoapods'",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let content_type = if file.ends_with(".json") {
        "application/json"
    } else {
        "text/x-ruby"
    };
    store::write(
        state,
        &repo.key,
        &format!("{SPECS_DIR}/{name}/{version}/{file}"),
        Bytes::from(raw),
        content_type,
    )
    .await?;
    write_cdn(state, repo).await?;
    Ok(true)
}

/// One indexed pod version.
#[derive(Debug, Clone, PartialEq)]
pub struct PodVersion {
    pub name: String,
    pub version: String,
    pub spec: Value,
    pub file: String,
}

/// The generated CDN files of `pods`: `(path, content)`.
pub fn cdn_files(pods: &[PodVersion]) -> Vec<(String, String)> {
    let mut by_name: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for p in pods {
        by_name.entry(&p.name).or_default().insert(&p.version);
    }
    let mut shards: BTreeMap<String, String> = BTreeMap::new();
    for (name, versions) in &by_name {
        let line = std::iter::once(*name)
            .chain(versions.iter().copied())
            .collect::<Vec<_>>()
            .join("/");
        let shard = shards.entry(shard_path(name)).or_default();
        shard.push_str(&line);
        shard.push('\n');
    }
    let all: String = by_name.keys().map(|n| format!("{n}\n")).collect();
    let mut files = vec![(format!("{CDN_DIR}/all_pods.txt"), all)];
    files.extend(shards);
    for p in pods {
        files.push((spec_path(&p.name, &p.version), p.spec.to_string()));
    }
    files
}

/// Rewrite the CDN of the repository from its indexed pods, and prune what
/// is no longer produced (a deleted version's podspecs included).
async fn write_cdn(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let rows: Vec<(String, Option<String>, Value)> = arsenal_store::query_as(
        "SELECT a.name, a.version, m.metadata FROM artifacts a \
         JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND m.format = 'cocoapods' \
         ORDER BY a.name, a.created_at",
    )
    .bind(repo.id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let pods: Vec<PodVersion> = rows
        .into_iter()
        .filter_map(|(name, version, meta)| {
            let version = version.filter(|v| native::is_indexable_pod(&name, v))?;
            Some(PodVersion {
                spec: meta.get("podspec").cloned().unwrap_or_else(|| json!({})),
                file: meta
                    .get("podspec_file")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{name}.podspec.json")),
                name,
                version,
            })
        })
        .collect();
    let mut keep = vec![VERSION_FILE.to_string()];
    for (path, content) in cdn_files(&pods) {
        let ct = if path.ends_with(".json") {
            "application/json"
        } else {
            "text/plain"
        };
        store::write(state, &repo.key, &path, Bytes::from(content), ct).await?;
        keep.push(path);
    }
    store::prune(state, &repo.key, repo.id, &format!("{CDN_DIR}/"), &keep).await?;
    let specs: Vec<String> = pods
        .iter()
        .map(|p| format!("{SPECS_DIR}/{}/{}/{}", p.name, p.version, p.file))
        .collect();
    store::prune(state, &repo.key, repo.id, &format!("{SPECS_DIR}/"), &specs).await
}

/// Hooks of `cocoapods` repositories.
pub struct PodsHooks;

#[async_trait]
impl FormatHooks for PodsHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Pod not indexed");
        }
    }

    async fn after_delete(&self, state: &SharedState, repo: &FmtRepo, path: &str) {
        let path = path.trim_start_matches('/');
        if !hosted(&repo.rclass) || path.starts_with(".pod/") || path.starts_with(".specs/") {
            return;
        }
        if let Err(e) = write_cdn(state, repo).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Pod CDN not rewritten");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        is_package(path).then(String::new)
    }

    /// Index every pod archive without cocoapods metadata, then rewrite the
    /// CDN.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        if !hosted(&repo.rclass) {
            return Ok(());
        }
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.is_deleted = false \
               AND (a.path LIKE '%.tar.gz' OR a.path LIKE '%.tgz') \
               AND (m.artifact_id IS NULL OR m.format <> 'cocoapods')",
        )
        .bind(repo.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for path in paths.iter().filter(|p| is_package(p)) {
            index_stored(state, repo, path).await?;
        }
        write_cdn(state, repo).await
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn shard(name: &str) -> String {
        native::cdn_shard_fragment(name).join("/")
    }

    #[test]
    fn operations() {
        let get = Method::GET;
        assert_eq!(parse(&get, "all_pods.txt"), Some(Op::AllPods));
        assert_eq!(
            parse(&Method::HEAD, "all_pods_versions_a_0_f.txt"),
            Some(Op::Shard("all_pods_versions_a_0_f.txt".into()))
        );
        assert_eq!(parse(&get, "all_pods_versions_A_0_f.txt"), None);
        assert_eq!(
            parse(&get, "pod/pkg/Ep/1.0.0"),
            Some(Op::Package {
                name: "Ep".into(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(parse(&get, "pod/pkg/Ep"), None);
        let spec = format!("Specs/{}/Ep/1.0.0/Ep.podspec.json", shard("Ep"));
        assert_eq!(
            parse(&get, &spec),
            Some(Op::Spec {
                name: "Ep".into(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(parse(&get, "Specs/0/0/0/Ep/1.0.0/Ep.podspec.json"), None);
        assert_eq!(parse(&Method::PUT, "all_pods.txt"), None);
        assert_eq!(parse(&get, "CocoaPods-version.yml"), None);
        assert_eq!(parse(&get, "pods/Ep-1.0.0.tar.gz"), None);
    }

    #[test]
    fn paths() {
        assert_eq!(
            spec_path("Ep", "1.0.0"),
            format!(".pod/cdn/Specs/{}/Ep/1.0.0/Ep.podspec.json", shard("Ep"))
        );
        let h = native::cdn_shard_fragment("Ep").join("_");
        assert_eq!(
            shard_path("Ep"),
            format!(".pod/cdn/all_pods_versions_{h}.txt")
        );
        assert_eq!(Op::AllPods.stored_path().unwrap(), ".pod/cdn/all_pods.txt");
        assert!(Op::Package {
            name: "a".into(),
            version: "1".into()
        }
        .stored_path()
        .is_none());
        assert!(is_package("pods/Ep-1.0.0.tar.gz"));
        assert!(is_package("/x.tgz"));
        assert!(!is_package(".specs/x.tar.gz"));
        assert!(!is_package(".pod/cdn/x.tar.gz"));
        assert!(!is_package("x.zip"));
        assert_eq!(PodsHooks.index_scope("a.tar.gz"), Some(String::new()));
        assert_eq!(PodsHooks.index_scope("a.txt"), None);
    }

    #[test]
    fn served_specs_point_at_the_package() {
        let s = served_spec(
            json!({"name": "Ep", "source": {"git": "x"}}),
            "http://h/artifactory",
            "k",
            "Ep",
            "1.0.0",
        );
        assert_eq!(
            s["source"],
            json!({"http": "http://h/artifactory/api/pods/k/pod/pkg/Ep/1.0.0"})
        );
        assert_eq!(s["name"], "Ep");
    }

    #[test]
    fn cdn_files_list_names_versions_and_specs() {
        let p = |n: &str, v: &str| PodVersion {
            name: n.into(),
            version: v.into(),
            spec: json!({"name": n, "version": v}),
            file: format!("{n}.podspec"),
        };
        let files = cdn_files(&[p("B", "1.0"), p("A", "2.0"), p("A", "1.0")]);
        let get = |path: &str| {
            files
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, c)| c.clone())
        };
        assert_eq!(get(".pod/cdn/all_pods.txt").unwrap(), "A\nB\n");
        assert!(get(&shard_path("A")).unwrap().contains("A/1.0/2.0\n"));
        assert!(get(&shard_path("B")).unwrap().contains("B/1.0\n"));
        let spec: Value = serde_json::from_str(&get(&spec_path("A", "2.0")).unwrap()).unwrap();
        assert_eq!(spec["version"], "2.0");
        assert_eq!(cdn_files(&[]).len(), 1);
    }

    const SPEC: &str = r#"
Pod::Spec.new do |s|
  s.name = 'EpPod'   # the name
  s.version = '1.0.0'
  s.summary = "ep #1"
  s.homepage = 'https://example.org'
  s.license = { :type => 'MIT', :file => 'LICENSE' }
  s.author = { 'ep' => 'ep@example.org' }
  s.source = { :http => 'https://example.org/x.tar.gz' }
  s.source_files = 'a.swift', 'b/**/*.swift'
  s.ios.deployment_target = '12.0'
  s.osx.deployment_target = '10.15'
  s.frameworks = %w[UIKit Foundation]
  s.swift_versions = ['5.0',
                      '5.9']
  s.requires_arc = true
  s.dependency 'Alamofire', '~> 5.0'
  s.dependency 'Other'
  s.description = <<-DESC
    Line one.
    DESC
  s.pod_target_xcconfig = { 'X' => File.read('y') }
  s.subspec 'Core' do |ss|
    ss.source_files = 'core'
  end
end
"#;

    #[test]
    fn ruby_podspecs_become_json() {
        let v = ruby::parse(SPEC);
        assert_eq!(v["name"], "EpPod");
        assert_eq!(v["version"], "1.0.0");
        assert_eq!(v["summary"], "ep #1");
        assert_eq!(v["license"], json!({"type": "MIT", "file": "LICENSE"}));
        assert_eq!(v["authors"], json!({"ep": "ep@example.org"}));
        assert_eq!(v["source"], json!({"http": "https://example.org/x.tar.gz"}));
        assert_eq!(v["source_files"], json!(["a.swift", "b/**/*.swift"]));
        assert_eq!(v["platforms"], json!({"ios": "12.0", "osx": "10.15"}));
        assert_eq!(v["frameworks"], json!(["UIKit", "Foundation"]));
        assert_eq!(v["swift_versions"], json!(["5.0", "5.9"]));
        assert_eq!(v["requires_arc"], true);
        assert_eq!(
            v["dependencies"],
            json!({"Alamofire": ["~> 5.0"], "Other": []})
        );
        assert_eq!(v["description"], "Line one.");
        assert!(v.get("pod_target_xcconfig").is_none());
        assert!(v.get("subspec").is_none());
        assert!(v.get("source_files").is_some());
    }

    #[test]
    fn ruby_podspec_variants() {
        let v = ruby::parse(
            "Pod::Spec.new do |spec|\n spec.name = \"A\"\n spec.version = 1.2\n \
             spec.platform = :ios, '13.0'\n spec.dependency('B', '>= 1', '< 2')\n \
             spec.description = <<~EOS\n   x\n     y\n EOS\n s.name = 'ignored'\nend\n",
        );
        assert_eq!(v["name"], "A");
        assert_eq!(v["version"], "1.2");
        assert_eq!(v["platforms"], json!({"ios": "13.0"}));
        assert_eq!(v["dependencies"], json!({"B": [">= 1", "< 2"]}));
        assert_eq!(v["description"], "x\n  y");
        let v = ruby::parse("Pod::Spec.new do |s|\n s.name = 'it''s'\n s.x == 1\n");
        assert!(v.get("name").is_none());
        assert!(v.get("x").is_none());
        let v = ruby::parse("s.name = { a: 1, 'b': [true, nil, -2] }");
        assert_eq!(v["name"], json!({"a": 1, "b": [true, null, -2]}));
    }

    fn tar_gz(files: &[(&str, &str)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::default(),
        ));
        for (name, body) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            builder.append_data(&mut h, name, body.as_bytes()).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn archives_yield_their_podspec() {
        let ruby_only = tar_gz(&[
            ("a.swift", "let x = 1"),
            ("._Ep.podspec", "junk"),
            (
                "Ep.podspec",
                "Pod::Spec.new do |s|\n s.name = 'Ep'\n s.version = '1.0'\nend\n",
            ),
        ]);
        let (file, spec, raw) = podspec_of_archive(&ruby_only).unwrap().unwrap();
        assert_eq!(file, "Ep.podspec");
        assert_eq!(spec["name"], "Ep");
        assert!(String::from_utf8(raw).unwrap().starts_with("Pod::Spec"));
        let both = tar_gz(&[
            ("Ep.podspec", "Pod::Spec.new do |s|\n s.name = 'Rb'\nend\n"),
            ("Ep.podspec.json", r#"{"name":"Js","version":"2"}"#),
        ]);
        let (file, spec, _) = podspec_of_archive(&both).unwrap().unwrap();
        assert_eq!(file, "Ep.podspec.json");
        assert_eq!(spec["name"], "Js");
        assert!(podspec_of_archive(&tar_gz(&[("a", "b")]))
            .unwrap()
            .is_none());
        assert!(podspec_of_archive(b"not gzip").unwrap().is_none());
        let bad = tar_gz(&[("Ep.podspec.json", "{")]);
        assert!(podspec_of_archive(&bad).is_err());
    }
}
