//! The Nexus npm package root as data (N6.3, REQ-NEXUS-FMT-A-045..055):
//! the request shapes below an npm repository, the stored package document
//! (migration 626) and every document Nexus derives from it. No I/O here;
//! [`super::npm_hosted`] reads and writes the rows.
//!
//! The stored document is the merged publish documents without `_id`,
//! `_rev` and `_attachments`; each `versions.*.dist.tarball` holds the bare
//! file name and is rendered below the repository it is read through.

use serde_json::{json, Map, Value};

/// A group refuses a publish in Community Edition.
pub const PRO_GROUP_DEPLOY: &str = "Deploying to groups is a PRO-licensed feature. \
See https://links.sonatype.com/product-nexus-repository";

/// The audit refusal without an IQ/Firewall integration.
pub const AUDIT_TEXT: &str =
    "Nexus Lifecycle or Nexus Firewall must be configured. Please contact your NXRM administrator.";

/// The largest `package.json` read out of a tarball.
const MAX_MANIFEST: u64 = 1 << 20;

/// The audit body: the message between two 66-wide `=` bars.
pub fn audit_banner() -> String {
    let bar = "=".repeat(66);
    format!("\n{bar}\n{AUDIT_TEXT}\n{bar}")
}

/// `{"success":false,"error":<msg>}` in Nexus's key order.
pub fn error_body(msg: &str) -> String {
    format!(
        r#"{{"success":false,"error":{}}}"#,
        Value::String(msg.to_string())
    )
}

/// `Package '<name>' not found`.
pub fn package_not_found(name: &str) -> String {
    format!("Package '{name}' not found")
}

/// `Tarball '<file>' in package '<name>' not found`.
pub fn tarball_not_found(name: &str, file: &str) -> String {
    format!("Tarball '{file}' in package '{name}' not found")
}

/// An npm request below a repository (path decoded, leading `/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Ping,
    Audit,
    Search,
    All {
        since: bool,
    },
    DistTags {
        name: String,
    },
    DistTag {
        name: String,
        tag: String,
    },
    Package {
        name: String,
    },
    PackageRev {
        name: String,
    },
    Version {
        name: String,
        version: String,
    },
    /// `/<pkg>/-/<file>` with or without a trailing `/-rev/<rev>`.
    Tarball {
        name: String,
        file: String,
    },
    Other,
}

/// The package name at the start of `p` (`@scope/name` or `name`) and what
/// follows it (without its leading `/`).
fn split_name(p: &str) -> Option<(String, &str)> {
    let (first, rest) = p.split_once('/').unwrap_or((p, ""));
    if first.is_empty() {
        return None;
    }
    if !first.starts_with('@') {
        return Some((first.to_string(), rest));
    }
    let (second, rest) = rest.split_once('/').unwrap_or((rest, ""));
    if second.is_empty() || first.len() < 2 {
        return None;
    }
    Some((format!("{first}/{second}"), rest))
}

/// What `path` asks of an npm repository.
pub fn parse(path: &str) -> Op {
    let p = path.trim_start_matches('/');
    if let Some(rest) = p.strip_prefix("-/") {
        let rest = rest.trim_end_matches('/');
        return match rest {
            "ping" => Op::Ping,
            "v1/search" => Op::Search,
            "all" => Op::All { since: false },
            "all/since" => Op::All { since: true },
            r if r.starts_with("npm/v1/security/") => Op::Audit,
            r => match r.strip_prefix("package/").and_then(split_name) {
                Some((name, "dist-tags")) => Op::DistTags { name },
                Some((name, t)) => match t.strip_prefix("dist-tags/") {
                    Some(tag) if !tag.is_empty() && !tag.contains('/') => Op::DistTag {
                        name,
                        tag: tag.to_string(),
                    },
                    _ => Op::Other,
                },
                None => Op::Other,
            },
        };
    }
    let Some((name, rest)) = split_name(p) else {
        return Op::Other;
    };
    let segs: Vec<&str> = if rest.is_empty() {
        Vec::new()
    } else {
        rest.split('/').collect()
    };
    match segs.as_slice() {
        [] => Op::Package { name },
        ["-rev", r] if !r.is_empty() => Op::PackageRev { name },
        ["-", f] | ["-", f, "-rev", _] if !f.is_empty() => Op::Tarball {
            name,
            file: (*f).to_string(),
        },
        [v] if !v.is_empty() && *v != "-" => Op::Version {
            name,
            version: (*v).to_string(),
        },
        _ => Op::Other,
    }
}

/// The version a tarball file name of `name` carries (`demo-1.0.0.tgz` of
/// `@ep/demo` -> `1.0.0`).
pub fn tarball_version(name: &str, file: &str) -> Option<String> {
    let base = name.rsplit('/').next().unwrap_or(name);
    let v = file
        .strip_prefix(base)?
        .strip_prefix('-')?
        .strip_suffix(".tgz")?;
    (!v.is_empty()).then(|| v.to_string())
}

/// The native artifact path (no leading `/`) of the Nexus tarball path
/// `/<name>/-/<file>`.
pub fn native_asset_path(path: &str) -> Option<String> {
    match parse(path) {
        Op::Tarball { name, file } if !path.contains("/-rev/") => {
            let v = tarball_version(&name, &file)?;
            Some(format!("{name}/{v}/{file}"))
        }
        _ => None,
    }
}

/// The Nexus asset path (no leading `/`) of a native tarball artifact path
/// `<name>/<version>/<file>`; `None` for anything else.
pub fn asset_path(native: &str) -> Option<String> {
    let p = native.trim_start_matches('/');
    let (dir, file) = p.rsplit_once('/')?;
    let (name, version) = dir.rsplit_once('/')?;
    let (n, _) = split_name(name)?;
    if n != name || tarball_version(name, file).as_deref() != Some(version) {
        return None;
    }
    Some(format!("{name}/-/{file}"))
}

/// The component `(group, name)` of a package name: `@ep/demo` ->
/// `("ep", "demo")`, `plain` -> `("", "plain")`.
pub fn component_name(name: &str) -> (String, String) {
    match name.strip_prefix('@').and_then(|s| s.split_once('/')) {
        Some((scope, n)) => (scope.to_string(), n.to_string()),
        None => (String::new(), name.to_string()),
    }
}

/// Nexus's time form in a package document, `2026-11-26T14:57:07.747Z`.
pub fn time_text(at: &chrono::DateTime<chrono::Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The last path segment of a tarball URL (its file name).
fn file_of(url: &str) -> &str {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    url.rsplit('/').next().unwrap_or(url)
}

/// `versions` with every `dist.tarball` reduced to its file name.
fn stored_versions(versions: &Map<String, Value>) -> Map<String, Value> {
    let mut out = versions.clone();
    for v in out.values_mut() {
        if let Some(t) = v.pointer_mut("/dist/tarball") {
            if let Some(s) = t.as_str() {
                *t = Value::String(file_of(s).to_string());
            }
        }
    }
    out
}

fn obj(v: Option<&Value>) -> Map<String, Value> {
    v.and_then(Value::as_object).cloned().unwrap_or_default()
}

/// The stored document after the publish document `doc` of `name` was
/// accepted at `now` onto `existing`.
pub fn publish(existing: Option<&Value>, name: &str, doc: &Value, now: &str) -> Value {
    let mut out = obj(existing);
    let Some(pubdoc) = doc.as_object() else {
        return Value::Object(out);
    };
    for (k, v) in pubdoc {
        if !matches!(
            k.as_str(),
            "_attachments" | "_rev" | "_id" | "versions" | "dist-tags" | "time"
        ) {
            out.insert(k.clone(), v.clone());
        }
    }
    out.insert("name".into(), json!(name));
    let published = stored_versions(&obj(pubdoc.get("versions")));
    let mut versions = obj(out.get("versions"));
    let mut time = obj(out.get("time"));
    for (v, body) in &published {
        versions.insert(v.clone(), body.clone());
        time.insert(v.clone(), json!(now));
    }
    let mut tags = obj(out.get("dist-tags"));
    for (t, v) in obj(pubdoc.get("dist-tags")) {
        tags.insert(t, v);
    }
    if !tags.contains_key("latest") {
        if let Some(v) = published.keys().next() {
            tags.insert("latest".into(), json!(v));
        }
    }
    time.entry("created").or_insert_with(|| json!(now));
    time.insert("modified".into(), json!(now));
    out.insert("versions".into(), Value::Object(versions));
    out.insert("dist-tags".into(), Value::Object(tags));
    out.insert("time".into(), Value::Object(time));
    Value::Object(out)
}

/// The stored document a `PUT /<pkg>/-rev/<rev>` of `body` leaves at `now`:
/// the body replaces the document; `created` survives, `time` keeps only
/// the versions still listed.
pub fn replace(existing: &Value, name: &str, body: &Value, now: &str) -> Value {
    let mut out = obj(Some(body));
    for k in ["_attachments", "_rev", "_id"] {
        out.remove(k);
    }
    out.insert("name".into(), json!(name));
    let versions = stored_versions(&obj(out.get("versions")));
    let mut time = match out.get("time") {
        Some(Value::Object(t)) => t.clone(),
        _ => obj(existing.get("time")),
    };
    time.retain(|k, _| k == "created" || k == "modified" || versions.contains_key(k));
    if let Some(c) = existing.pointer("/time/created") {
        time.insert("created".into(), c.clone());
    }
    time.entry("created").or_insert_with(|| json!(now));
    time.insert("modified".into(), json!(now));
    out.insert("versions".into(), Value::Object(versions));
    out.insert("time".into(), Value::Object(time));
    Value::Object(out)
}

/// The package document clients read: `_id`, `_rev` and the tarball URLs
/// below `repo_base` (`<base>/repository/<r>/`).
pub fn render(stored: &Value, rev: i64, repo_base: &str) -> Value {
    let mut out = stored.clone();
    let name = stored
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    rewrite_tarballs(&mut out, &name, repo_base);
    if let Some(o) = out.as_object_mut() {
        o.insert("_id".into(), json!(name));
        o.insert("_rev".into(), json!(rev.to_string()));
    }
    out
}

/// Points every tarball of `doc` at `<repo_base><name>/-/<file>`.
pub fn rewrite_tarballs(doc: &mut Value, name: &str, repo_base: &str) {
    let Some(versions) = doc.get_mut("versions").and_then(Value::as_object_mut) else {
        return;
    };
    for v in versions.values_mut() {
        if let Some(t) = v.pointer_mut("/dist/tarball") {
            if let Some(s) = t.as_str() {
                *t = Value::String(format!("{repo_base}{name}/-/{}", file_of(s)));
            }
        }
    }
}

/// The version document: the package document's version object plus `_id`.
pub fn version_doc(rendered: &Value, version: &str) -> Option<Value> {
    let mut v = rendered.get("versions")?.get(version)?.clone();
    let name = rendered.get("name").cloned().unwrap_or(Value::Null);
    v.as_object_mut()?.insert("_id".into(), name);
    Some(v)
}

/// The dist-tags of a document.
pub fn dist_tags(doc: &Value) -> Value {
    Value::Object(obj(doc.get("dist-tags")))
}

/// Sets `tag` to `version`; the refusal text when the version is absent.
pub fn set_tag(stored: &mut Value, repo: &str, tag: &str, version: &str) -> Result<(), String> {
    let name = stored
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if stored
        .pointer(&format!("/versions/{}", pointer_escape(version)))
        .is_none()
    {
        return Err(format!(
            "version {version} of package {name} is not present in repository {repo}"
        ));
    }
    let mut tags = obj(stored.get("dist-tags"));
    tags.insert(tag.to_string(), json!(version));
    if let Some(o) = stored.as_object_mut() {
        o.insert("dist-tags".into(), Value::Object(tags));
    }
    Ok(())
}

/// Removes `tag`; `latest` cannot go.
pub fn delete_tag(stored: &mut Value, tag: &str) -> Result<(), &'static str> {
    if tag == "latest" {
        return Err("Unable to delete latest");
    }
    if let Some(t) = stored.get_mut("dist-tags").and_then(Value::as_object_mut) {
        t.remove(tag);
    }
    Ok(())
}

fn pointer_escape(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

/// Whether `a` is a newer version than `b` (semver, else text order).
pub fn newer(a: &str, b: &str) -> bool {
    match (semver::Version::parse(a), semver::Version::parse(b)) {
        (Ok(x), Ok(y)) => x > y,
        (Ok(_), Err(_)) => true,
        (Err(_), Ok(_)) => false,
        _ => a > b,
    }
}

/// The highest version a document lists.
fn highest(doc: &Value) -> Option<String> {
    let versions = doc.get("versions")?.as_object()?;
    let mut best: Option<&String> = None;
    for v in versions.keys() {
        if best.is_none_or(|b| newer(v, b)) {
            best = Some(v);
        }
    }
    best.cloned()
}

/// The group document of the member documents `docs` (priority order):
/// the version union (the first member's object wins), each dist-tag at the
/// newest version any member tags with it, the union of `time` (earliest
/// `created`, latest `modified`); every other field from the first member.
/// Tarballs point below `group_base`.
pub fn merge_group(docs: &[Value], group_base: &str) -> Option<Value> {
    let first = docs.first()?;
    let mut out = obj(Some(first));
    out.remove("_rev");
    out.remove("_attachments");
    let mut versions = Map::new();
    let mut tags: Map<String, Value> = Map::new();
    let mut time = Map::new();
    for d in docs {
        for (v, body) in obj(d.get("versions")) {
            versions.entry(v).or_insert(body);
        }
        for (t, v) in obj(d.get("dist-tags")) {
            let Some(vs) = v.as_str() else { continue };
            let replace = match tags.get(&t).and_then(Value::as_str) {
                Some(cur) => newer(vs, cur),
                None => true,
            };
            if replace {
                tags.insert(t, v.clone());
            }
        }
        for (k, v) in obj(d.get("time")) {
            let keep = match (k.as_str(), time.get(&k).and_then(Value::as_str), v.as_str()) {
                (_, None, _) => true,
                ("created", Some(cur), Some(new)) => new < cur,
                ("modified", Some(cur), Some(new)) => new > cur,
                _ => false,
            };
            if keep {
                time.insert(k, v);
            }
        }
    }
    let name = out
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    out.insert("_id".into(), json!(name));
    out.insert("versions".into(), Value::Object(versions));
    out.insert("dist-tags".into(), Value::Object(tags));
    if !time.is_empty() {
        out.insert("time".into(), Value::Object(time));
    }
    let mut doc = Value::Object(out);
    rewrite_tarballs(&mut doc, &name, group_base);
    Some(doc)
}

/// One package of the `/-/all` replication index.
pub fn all_entry(stored: &Value, rev: i64) -> Value {
    let name = stored
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tags = obj(stored.get("dist-tags"));
    let mut versions = Map::new();
    for v in obj(stored.get("versions")).keys() {
        let mut pointing: Vec<&String> = tags
            .iter()
            .filter(|(_, tv)| tv.as_str() == Some(v.as_str()))
            .map(|(t, _)| t)
            .collect();
        pointing.sort_by_key(|t| (t.as_str() != "latest", t.as_str()));
        let label = pointing.first().map_or(v.as_str(), |t| t.as_str());
        versions.insert(v.clone(), json!(label));
    }
    let mut out = Map::new();
    out.insert("_id".into(), json!(format!("/{name}")));
    out.insert("_rev".into(), json!(rev.to_string()));
    out.insert("name".into(), json!(name));
    for k in ["description", "readme"] {
        if let Some(v) = stored.get(k) {
            out.insert(k.into(), v.clone());
        }
    }
    out.insert("dist-tags".into(), Value::Object(tags));
    out.insert("time".into(), Value::Object(obj(stored.get("time"))));
    out.insert("versions".into(), Value::Object(versions));
    Value::Object(out)
}

/// What a tarball's `package.json` contributes to search: its description
/// and keywords.
pub fn search_meta(manifest: &Value) -> Value {
    json!({
        "description": manifest.get("description").cloned().unwrap_or(Value::Null),
        "keywords": manifest.get("keywords").cloned().unwrap_or_else(|| json!([])),
    })
}

/// The `package.json` at the top directory of a gzipped tarball.
pub fn tarball_manifest(tgz: &[u8]) -> Option<Value> {
    use std::io::Read;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tgz));
    for entry in archive.entries().ok()? {
        let entry = entry.ok()?;
        let path = entry.path().ok()?.to_path_buf();
        let comps: Vec<_> = path.components().collect();
        if comps.len() == 2 && path.file_name().is_some_and(|f| f == "package.json") {
            let mut buf = Vec::new();
            entry.take(MAX_MANIFEST).read_to_end(&mut buf).ok()?;
            return serde_json::from_slice(&buf).ok();
        }
    }
    None
}

/// The attachment bytes of each published version of the publish document
/// `doc` (matched by the tarball file name, or the only attachment of a
/// single-version publish).
pub fn attachments(doc: &Value) -> Vec<(String, Vec<u8>)> {
    use base64::Engine;
    let atts = obj(doc.get("_attachments"));
    let versions = obj(doc.get("versions"));
    let mut out = Vec::new();
    for (v, body) in &versions {
        let file = body
            .pointer("/dist/tarball")
            .and_then(Value::as_str)
            .map(file_of)
            .unwrap_or_default();
        let att = atts
            .iter()
            .find(|(k, _)| file_of(k) == file && !file.is_empty())
            .map(|(_, a)| a)
            .or_else(|| (atts.len() == 1 && versions.len() == 1).then(|| atts.values().next())?);
        let Some(data) = att.and_then(|a| a.get("data")).and_then(Value::as_str) else {
            continue;
        };
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) {
            out.push((v.clone(), bytes));
        }
    }
    out
}

/// A search candidate: a package and the version it is shown at.
#[derive(Debug, Clone)]
pub struct Hit {
    pub name: String,
    pub version: String,
    pub description: Value,
    pub keywords: Value,
}

/// The search candidate of a stored document and its tarball metadata.
pub fn hit(stored: &Value, meta: &Value) -> Option<Hit> {
    let name = stored.get("name")?.as_str()?.to_string();
    let version = stored
        .pointer("/dist-tags/latest")
        .and_then(Value::as_str)
        .filter(|v| stored.get("versions").and_then(|vs| vs.get(*v)).is_some())
        .map(str::to_string)
        .or_else(|| highest(stored))?;
    let m = meta.get(&version).cloned().unwrap_or_else(|| json!({}));
    Some(Hit {
        name,
        version,
        description: m.get("description").cloned().unwrap_or(Value::Null),
        keywords: m.get("keywords").cloned().unwrap_or_else(|| json!([])),
    })
}

/// Whether `hit` answers the search `text`: a case-insensitive name prefix,
/// or `keywords:<k>[,<k>...]` naming one of its keywords.
pub fn matches(hit: &Hit, text: &str) -> bool {
    let text = text.trim();
    if let Some(kws) = text.strip_prefix("keywords:") {
        let have: Vec<String> = hit
            .keywords
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_lowercase)
                    .collect()
            })
            .unwrap_or_default();
        return kws
            .split(',')
            .map(|k| k.trim().to_lowercase())
            .any(|k| !k.is_empty() && have.contains(&k));
    }
    hit.name.to_lowercase().starts_with(&text.to_lowercase())
}

/// The `/-/v1/search` document of the page `hits`.
pub fn search_body(hits: &[Hit], now: &str) -> Value {
    let objects: Vec<Value> = hits
        .iter()
        .map(|h| {
            json!({
                "package": {
                    "name": h.name,
                    "version": h.version,
                    "description": h.description,
                    "keywords": h.keywords,
                    "date": null,
                    "links": {"npm": null, "homepage": null, "repository": null, "bugs": null},
                    "publisher": null,
                    "maintainers": [],
                },
                "score": {
                    "detail": {"quality": 0.0, "popularity": 0.0, "maintenance": 0.0},
                    "final": 0.0,
                },
                "searchScore": 1.0,
            })
        })
        .collect();
    json!({"objects": objects, "total": hits.len(), "time": now})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pubdoc(name: &str, v: &str, tag: &str) -> Value {
        let base = name.rsplit('/').next().unwrap();
        json!({
            "_id": name, "name": name, "description": "d", "readme": "r",
            "dist-tags": {tag: v},
            "versions": {v: {"name": name, "version": v,
                "dist": {"shasum": "s", "tarball": format!("http://x/{name}/-/{base}-{v}.tgz")}}},
            "_attachments": {format!("{base}-{v}.tgz"): {"data": "aGk="}}
        })
    }

    #[test]
    fn paths_parse_into_operations() {
        let n = |s: &str| s.to_string();
        assert_eq!(parse("/-/ping"), Op::Ping);
        assert_eq!(parse("/-/v1/search"), Op::Search);
        assert_eq!(parse("/-/all"), Op::All { since: false });
        assert_eq!(parse("/-/all/since"), Op::All { since: true });
        assert_eq!(parse("/-/npm/v1/security/audits/quick"), Op::Audit);
        assert_eq!(
            parse("/-/package/@ep/tg/dist-tags"),
            Op::DistTags { name: n("@ep/tg") }
        );
        assert_eq!(
            parse("/-/package/tg/dist-tags/beta"),
            Op::DistTag {
                name: n("tg"),
                tag: n("beta")
            }
        );
        assert_eq!(parse("/-/package/tg/other"), Op::Other);
        assert_eq!(parse("/-/whoami"), Op::Other);
        assert_eq!(
            parse("/@ep/demo"),
            Op::Package {
                name: n("@ep/demo")
            }
        );
        assert_eq!(parse("/plain"), Op::Package { name: n("plain") });
        assert_eq!(
            parse("/@ep/demo/-rev/3"),
            Op::PackageRev {
                name: n("@ep/demo")
            }
        );
        assert_eq!(
            parse("/@ep/demo/-/demo-1.0.0.tgz/-rev/2"),
            Op::Tarball {
                name: n("@ep/demo"),
                file: n("demo-1.0.0.tgz")
            }
        );
        assert_eq!(
            parse("/p/-/p-1.tgz"),
            Op::Tarball {
                name: n("p"),
                file: n("p-1.tgz")
            }
        );
        assert_eq!(
            parse("/@ep/demo/1.0.0"),
            Op::Version {
                name: n("@ep/demo"),
                version: n("1.0.0")
            }
        );
        assert_eq!(parse("/@ep"), Op::Other);
        assert_eq!(parse("/"), Op::Other);
        assert_eq!(parse("/a/b/c/d"), Op::Other);
    }

    #[test]
    fn tarball_paths_map_both_ways() {
        assert_eq!(
            tarball_version("@ep/demo", "demo-1.0.0.tgz").unwrap(),
            "1.0.0"
        );
        assert_eq!(tarball_version("p", "q-1.tgz"), None);
        assert_eq!(
            native_asset_path("/@ep/demo/-/demo-1.0.0.tgz").unwrap(),
            "@ep/demo/1.0.0/demo-1.0.0.tgz"
        );
        assert_eq!(native_asset_path("/p/-/p-1.tgz/-rev/1"), None);
        assert_eq!(native_asset_path("/p"), None);
        assert_eq!(
            asset_path("@ep/demo/1.0.0/demo-1.0.0.tgz").unwrap(),
            "@ep/demo/-/demo-1.0.0.tgz"
        );
        assert_eq!(asset_path("/p/2.0/p-2.0.tgz").unwrap(), "p/-/p-2.0.tgz");
        assert_eq!(asset_path("p/2.0/q-2.0.tgz"), None);
        assert_eq!(asset_path("x/y/p/2.0/p-2.0.tgz"), None);
        assert_eq!(component_name("@ep/demo"), ("ep".into(), "demo".into()));
        assert_eq!(component_name("plain"), ("".into(), "plain".into()));
    }

    #[test]
    fn publishes_merge_into_the_stored_document() {
        let one = publish(None, "@ep/a", &pubdoc("@ep/a", "1.0.0", "latest"), "T1");
        assert_eq!(one["versions"]["1.0.0"]["dist"]["tarball"], "a-1.0.0.tgz");
        assert!(one.get("_attachments").is_none() && one.get("_id").is_none());
        assert_eq!(
            one["time"],
            json!({"created": "T1", "modified": "T1", "1.0.0": "T1"})
        );
        let two = publish(Some(&one), "@ep/a", &pubdoc("@ep/a", "1.1.0", "beta"), "T2");
        assert_eq!(
            two["dist-tags"],
            json!({"latest": "1.0.0", "beta": "1.1.0"})
        );
        assert_eq!(two["time"]["created"], "T1");
        assert_eq!(two["time"]["modified"], "T2");
        let r = render(&two, 2, "http://h/repository/r/");
        assert_eq!(r["_rev"], "2");
        assert_eq!(r["_id"], "@ep/a");
        assert_eq!(
            r["versions"]["1.1.0"]["dist"]["tarball"],
            "http://h/repository/r/@ep/a/-/a-1.1.0.tgz"
        );
        let v = version_doc(&r, "1.0.0").unwrap();
        assert_eq!(v["_id"], "@ep/a");
        assert!(version_doc(&r, "latest").is_none());
        // a publish naming no latest tags its version latest
        let mut d = pubdoc("b", "1", "beta");
        d.as_object_mut().unwrap().remove("dist-tags");
        assert_eq!(
            publish(None, "b", &d, "T")["dist-tags"],
            json!({"latest": "1"})
        );
        assert_eq!(publish(None, "b", &json!("x"), "T"), json!({}));
    }

    #[test]
    fn a_rev_put_replaces_the_document() {
        let one = publish(None, "a", &pubdoc("a", "1.0.0", "latest"), "T1");
        let two = publish(Some(&one), "a", &pubdoc("a", "1.1.0", "latest"), "T2");
        let mut body = render(&two, 2, "http://h/repository/r/");
        body["versions"].as_object_mut().unwrap().remove("1.1.0");
        body["dist-tags"]["latest"] = json!("1.0.0");
        let out = replace(&two, "a", &body, "T3");
        assert_eq!(out["versions"]["1.0.0"]["dist"]["tarball"], "a-1.0.0.tgz");
        assert!(out.get("_rev").is_none());
        assert_eq!(
            out["time"],
            json!({"created": "T1", "modified": "T3", "1.0.0": "T1"})
        );
        let bare = replace(&two, "a", &json!({"versions": {}}), "T4");
        assert_eq!(bare["time"], json!({"created": "T1", "modified": "T4"}));
    }

    #[test]
    fn dist_tags_are_set_and_deleted() {
        let mut d = publish(None, "@ep/t", &pubdoc("@ep/t", "1.0.0", "latest"), "T");
        set_tag(&mut d, "r", "stable", "1.0.0").unwrap();
        assert_eq!(dist_tags(&d), json!({"latest": "1.0.0", "stable": "1.0.0"}));
        assert_eq!(
            set_tag(&mut d, "r", "x", "9.9.9").unwrap_err(),
            "version 9.9.9 of package @ep/t is not present in repository r"
        );
        assert_eq!(
            delete_tag(&mut d, "latest").unwrap_err(),
            "Unable to delete latest"
        );
        delete_tag(&mut d, "stable").unwrap();
        assert_eq!(dist_tags(&d), json!({"latest": "1.0.0"}));
    }

    #[test]
    fn groups_merge_versions_and_take_the_newest_tag() {
        let a = render(
            &publish(None, "g", &pubdoc("g", "1.0.0", "latest"), "T1"),
            1,
            "http://h/repository/m1/",
        );
        let b = render(
            &publish(None, "g", &pubdoc("g", "2.0.0", "latest"), "T2"),
            1,
            "http://h/repository/m2/",
        );
        let m = merge_group(&[a, b], "http://h/repository/grp/").unwrap();
        assert_eq!(m["dist-tags"]["latest"], "2.0.0");
        assert_eq!(
            m["versions"]["1.0.0"]["dist"]["tarball"],
            "http://h/repository/grp/g/-/g-1.0.0.tgz"
        );
        assert_eq!(
            m["versions"]["2.0.0"]["dist"]["tarball"],
            "http://h/repository/grp/g/-/g-2.0.0.tgz"
        );
        assert_eq!(m["time"]["created"], "T1");
        assert_eq!(m["time"]["modified"], "T2");
        assert!(m.get("_rev").is_none());
        assert!(merge_group(&[], "x").is_none());
        assert!(newer("1.10.0", "1.9.0"));
        assert!(newer("1.0.0", "x"));
        assert!(!newer("x", "1.0.0"));
        assert!(newer("b", "a"));
    }

    #[test]
    fn the_replication_index_labels_versions_by_tag() {
        let mut d = publish(None, "e", &pubdoc("e", "1.0.0", "latest"), "T");
        d = publish(Some(&d), "e", &pubdoc("e", "1.1.0", "beta"), "T");
        d = publish(Some(&d), "e", &pubdoc("e", "1.2.0", "beta"), "T");
        let e = all_entry(&d, 3);
        assert_eq!(
            e["versions"],
            json!({"1.0.0": "latest", "1.1.0": "1.1.0", "1.2.0": "beta"})
        );
        assert_eq!(e["_id"], "/e");
        assert_eq!(e["_rev"], "3");
        let keys: Vec<&String> = e.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "_id",
                "_rev",
                "description",
                "dist-tags",
                "name",
                "readme",
                "time",
                "versions"
            ]
        );
    }

    #[test]
    fn search_matches_name_prefixes_and_keywords() {
        let d = publish(None, "fasrch1", &pubdoc("fasrch1", "0.1.0", "latest"), "T");
        let meta =
            json!({"0.1.0": search_meta(&json!({"description": "other", "keywords": ["KwA"]}))});
        let h = hit(&d, &meta).unwrap();
        assert_eq!(h.version, "0.1.0");
        assert!(matches(&h, "fasr"));
        assert!(matches(&h, "FASRCH1"));
        assert!(matches(&h, "keywords:kwa"));
        assert!(!matches(&h, "other"));
        assert!(!matches(&h, "keywords:zz"));
        let body = search_body(&[h], "now");
        assert_eq!(body["total"], 1);
        assert_eq!(body["objects"][0]["package"]["description"], "other");
        assert_eq!(body["objects"][0]["searchScore"], 1.0);
        assert_eq!(search_meta(&json!({}))["keywords"], json!([]));
    }

    #[test]
    fn manifests_and_attachments_are_read_from_the_publish() {
        let mut tgz = Vec::new();
        {
            let gz = flate2::write::GzEncoder::new(&mut tgz, flate2::Compression::default());
            let mut b = tar::Builder::new(gz);
            let data = br#"{"name":"a","description":"from tar"}"#;
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, "package/package.json", &data[..])
                .unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        assert_eq!(tarball_manifest(&tgz).unwrap()["description"], "from tar");
        assert!(tarball_manifest(b"nope").is_none());
        let atts = attachments(&pubdoc("@ep/a", "1.0.0", "latest"));
        assert_eq!(atts, vec![("1.0.0".to_string(), b"hi".to_vec())]);
        assert_eq!(error_body("x"), r#"{"success":false,"error":"x"}"#);
        assert!(audit_banner().starts_with('\n') && !audit_banner().ends_with('\n'));
        assert_eq!(package_not_found("p"), "Package 'p' not found");
        assert_eq!(
            tarball_not_found("p", "p-1.tgz"),
            "Tarball 'p-1.tgz' in package 'p' not found"
        );
    }
}
