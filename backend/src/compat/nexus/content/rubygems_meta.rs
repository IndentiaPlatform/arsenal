//! The pure half of [`super::rubygems_hosted`] (N6.7, REQ-NEXUS-FMT-A-090..095):
//! a gem's own `metadata.gz` read into a [`Gem`], the Ruby Marshal 4.8 writer
//! and the documents Nexus renders from the gems of a repository: the
//! `specs`/`latest_specs`/`prerelease_specs` indexes, the quick gemspec, the
//! dependency API and the compact index (`info/<name>`, `versions`).

use std::cmp::Ordering;
use std::io::Write;

use serde::{Deserialize, Serialize};
use serde_yaml::Value as Yaml;

/// One requirement constraint, `(">=", "1.0")`.
pub type Constraint = (String, String);

/// A dependency of a gem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dep {
    pub name: String,
    pub requirement: Vec<Constraint>,
    /// `:runtime` (else `:development`).
    pub runtime: bool,
}

/// What Nexus serves of one gem, from its `metadata.gz`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gem {
    pub name: String,
    pub version: String,
    /// `ruby` unless the gem is native to a platform.
    pub platform: String,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub authors: Vec<String>,
    /// As the gemspec has it: one address or a list.
    pub email: Option<Email>,
    pub licenses: Vec<String>,
    pub required_ruby: Vec<Constraint>,
    pub required_rubygems: Vec<Constraint>,
    pub deps: Vec<Dep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Email {
    One(String),
    List(Vec<String>),
}

impl Gem {
    /// `<name>-<version>[-<platform>]`.
    pub fn full_name(&self) -> String {
        if self.platform == "ruby" || self.platform.is_empty() {
            format!("{}-{}", self.name, self.version)
        } else {
            format!("{}-{}-{}", self.name, self.version, self.platform)
        }
    }

    /// The `.gem` file name.
    pub fn file_name(&self) -> String {
        format!("{}.gem", self.full_name())
    }

    pub fn prerelease(&self) -> bool {
        is_prerelease(&self.version)
    }

    fn runtime_deps(&self) -> impl Iterator<Item = &Dep> {
        self.deps.iter().filter(|d| d.runtime)
    }
}

/// Whether a gem version is a prerelease (it has a letter).
pub fn is_prerelease(version: &str) -> bool {
    version.chars().any(|c| c.is_ascii_alphabetic())
}

#[derive(Debug, PartialEq, Eq)]
enum Seg<'a> {
    Num(u64),
    Text(&'a str),
}

fn segments(v: &str) -> Vec<Seg<'_>> {
    let mut out = Vec::new();
    let bytes = v.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        if bytes[i].is_ascii_digit() {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            out.push(Seg::Num(v[start..i].parse().unwrap_or(u64::MAX)));
        } else if bytes[i].is_ascii_alphabetic() {
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            out.push(Seg::Text(&v[start..i]));
        } else {
            i += 1;
        }
    }
    out
}

/// `Gem::Version#<=>`: segment by segment, a missing segment is `0`, a
/// number sorts above a string (so `1.0.pre` < `1.0`).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let (x, y) = (segments(a), segments(b));
    for i in 0..x.len().max(y.len()) {
        let ord = match (x.get(i), y.get(i)) {
            (Some(Seg::Num(p)), Some(Seg::Num(q))) => p.cmp(q),
            (Some(Seg::Text(p)), Some(Seg::Text(q))) => p.cmp(q),
            (Some(Seg::Num(_)), Some(Seg::Text(_))) => Ordering::Greater,
            (Some(Seg::Text(_)), Some(Seg::Num(_))) => Ordering::Less,
            (Some(Seg::Num(p)), None) => p.cmp(&0),
            (None, Some(Seg::Num(q))) => 0.cmp(q),
            (Some(Seg::Text(_)), None) => Ordering::Less,
            (None, Some(Seg::Text(_))) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

// --------------------------------------------------------------- metadata ----

/// The YAML value without its `!ruby/object:...` tag.
fn untag(v: &Yaml) -> &Yaml {
    match v {
        Yaml::Tagged(t) => untag(&t.value),
        other => other,
    }
}

fn get<'a>(v: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    untag(v).as_mapping()?.get(key).map(untag)
}

fn scalar(v: &Yaml) -> Option<String> {
    match untag(v) {
        Yaml::String(s) => Some(s.clone()),
        Yaml::Number(n) => Some(n.to_string()),
        Yaml::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn text(v: &Yaml, key: &str) -> Option<String> {
    get(v, key).and_then(scalar)
}

fn strings(v: Option<&Yaml>) -> Vec<String> {
    match v.map(untag) {
        Some(Yaml::Sequence(s)) => s.iter().filter_map(scalar).collect(),
        Some(other) => scalar(other).into_iter().collect(),
        None => Vec::new(),
    }
}

/// A `Gem::Version` node (`{version: '1.0'}`) or a bare scalar.
fn version_of(v: &Yaml) -> Option<String> {
    get(v, "version")
        .and_then(scalar)
        .or_else(|| scalar(v))
        .filter(|s| !s.is_empty())
}

/// A `Gem::Requirement` node: `requirements: [[op, version], ...]`.
fn requirement(v: Option<&Yaml>) -> Vec<Constraint> {
    let Some(list) = v
        .and_then(|r| get(r, "requirements"))
        .and_then(Yaml::as_sequence)
    else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|pair| {
            let pair = untag(pair).as_sequence()?;
            Some((scalar(pair.first()?)?, version_of(pair.get(1)?)?))
        })
        .collect()
}

/// The `Gem::Specification` YAML of a gem's `metadata.gz`.
pub fn parse_metadata(yaml: &str) -> Option<Gem> {
    let doc: Yaml = serde_yaml::from_str(yaml).ok()?;
    let name = text(&doc, "name").filter(|n| !n.is_empty())?;
    let version = get(&doc, "version").and_then(version_of)?;
    let platform = text(&doc, "platform")
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "ruby".to_string());
    let email = match get(&doc, "email") {
        Some(Yaml::Sequence(s)) => Some(Email::List(s.iter().filter_map(scalar).collect())),
        Some(v) => scalar(v).map(Email::One),
        None => None,
    };
    let deps = get(&doc, "dependencies")
        .and_then(Yaml::as_sequence)
        .map(|list| {
            list.iter()
                .filter_map(|d| {
                    Some(Dep {
                        name: text(d, "name")?,
                        requirement: requirement(get(d, "requirement")),
                        runtime: text(d, "type")
                            .as_deref()
                            .map(|t| t.trim_start_matches(':'))
                            != Some("development"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let non_empty = |s: Option<String>| s.filter(|s| !s.is_empty());
    Some(Gem {
        name,
        version,
        platform,
        summary: non_empty(text(&doc, "summary")),
        description: non_empty(text(&doc, "description")),
        homepage: non_empty(text(&doc, "homepage")),
        authors: strings(get(&doc, "authors")),
        email,
        licenses: strings(get(&doc, "licenses")),
        required_ruby: requirement(get(&doc, "required_ruby_version")),
        required_rubygems: requirement(get(&doc, "required_rubygems_version")),
        deps,
    })
}

/// The gem of a `.gem` file's bytes (a plain tar holding `metadata.gz`).
pub fn gem_of(bytes: &[u8]) -> Option<Gem> {
    let gz = crate::util::bounded_archive::read_metadata_from_tar(bytes, |p| {
        p.to_string_lossy() == "metadata.gz"
    })
    .ok()
    .flatten()?;
    let yaml = crate::util::bounded_archive::decompress_gz_capped(
        &gz[..],
        crate::util::bounded_archive::MAX_INGEST_METADATA_ENTRY_BYTES,
        "gem metadata",
    )
    .ok()?;
    parse_metadata(&String::from_utf8_lossy(&yaml))
}

// ---------------------------------------------------------------- Marshal ----

/// A Ruby Marshal 4.8 stream.
pub struct Marshal {
    out: Vec<u8>,
}

impl Default for Marshal {
    fn default() -> Self {
        Self::new()
    }
}

impl Marshal {
    pub fn new() -> Self {
        Self { out: vec![4, 8] }
    }

    pub fn finish(self) -> Vec<u8> {
        self.out
    }

    /// `w_long`.
    fn long(&mut self, n: i64) {
        match n {
            0 => self.out.push(0),
            1..=122 => self.out.push((n + 5) as u8),
            -123..=-1 => self.out.push(((n - 5) & 0xff) as u8),
            _ => {
                let mut buf = Vec::with_capacity(8);
                let mut x = n;
                loop {
                    buf.push((x & 0xff) as u8);
                    x >>= 8;
                    if x == 0 || x == -1 {
                        break;
                    }
                }
                let len = buf.len() as i8;
                self.out.push(if n < 0 { -len } else { len } as u8);
                self.out.extend_from_slice(&buf);
            }
        }
    }

    pub fn nil(&mut self) {
        self.out.push(b'0');
    }

    pub fn bool(&mut self, b: bool) {
        self.out.push(if b { b'T' } else { b'F' });
    }

    pub fn int(&mut self, n: i64) {
        self.out.push(b'i');
        self.long(n);
    }

    pub fn symbol(&mut self, s: &str) {
        self.out.push(b':');
        self.long(s.len() as i64);
        self.out.extend_from_slice(s.as_bytes());
    }

    /// A UTF-8 `String` (`I"...` with `E: true`).
    pub fn string(&mut self, s: &str) {
        self.out.extend_from_slice(b"I\"");
        self.long(s.len() as i64);
        self.out.extend_from_slice(s.as_bytes());
        self.long(1);
        self.symbol("E");
        self.bool(true);
    }

    pub fn opt_string(&mut self, s: Option<&str>) {
        match s {
            Some(s) => self.string(s),
            None => self.nil(),
        }
    }

    pub fn array(&mut self, len: usize) {
        self.out.push(b'[');
        self.long(len as i64);
    }

    pub fn hash(&mut self, len: usize) {
        self.out.push(b'{');
        self.long(len as i64);
    }

    pub fn strings(&mut self, items: &[String]) {
        self.array(items.len());
        for s in items {
            self.string(s);
        }
    }

    /// `Gem::Version` (`marshal_dump` → `[version]`).
    pub fn gem_version(&mut self, v: &str) {
        self.out.push(b'U');
        self.symbol("Gem::Version");
        self.array(1);
        self.string(v);
    }

    /// `Gem::Requirement` (`marshal_dump` → `[[[op, Gem::Version], ...]]`);
    /// no constraint is `>= 0`.
    pub fn gem_requirement(&mut self, req: &[Constraint]) {
        let default = [(">=".to_string(), "0".to_string())];
        let req = if req.is_empty() { &default[..] } else { req };
        self.out.push(b'U');
        self.symbol("Gem::Requirement");
        self.array(1);
        self.array(req.len());
        for (op, v) in req {
            self.array(2);
            self.string(op);
            self.gem_version(v);
        }
    }

    /// A `Gem::Dependency` object.
    pub fn gem_dependency(&mut self, d: &Dep) {
        self.out.push(b'o');
        self.symbol("Gem::Dependency");
        self.long(5);
        self.symbol("@name");
        self.string(&d.name);
        self.symbol("@requirement");
        self.gem_requirement(&d.requirement);
        self.symbol("@type");
        self.symbol(if d.runtime { "runtime" } else { "development" });
        self.symbol("@prerelease");
        self.bool(false);
        self.symbol("@version_requirements");
        self.gem_requirement(&d.requirement);
    }

    /// A `_dump`ed object: the class and its (already Marshal-encoded) bytes.
    pub fn user_defined(&mut self, class: &str, bytes: &[u8]) {
        self.out.push(b'u');
        self.symbol(class);
        self.long(bytes.len() as i64);
        self.out.extend_from_slice(bytes);
    }
}

// -------------------------------------------------------------- documents ----

/// `"op v"` constraints joined the way the APIs print a requirement.
pub fn requirement_text(req: &[Constraint], sep: &str) -> String {
    if req.is_empty() {
        return ">= 0".to_string();
    }
    req.iter()
        .map(|(op, v)| format!("{op} {v}"))
        .collect::<Vec<_>>()
        .join(sep)
}

fn unrestricted(req: &[Constraint]) -> bool {
    req.is_empty() || req.iter().all(|(op, v)| op == ">=" && v == "0")
}

/// `[[name, Gem::Version, platform], ...]`.
pub fn specs_index(gems: &[&Gem]) -> Vec<u8> {
    let mut m = Marshal::new();
    m.array(gems.len());
    for g in gems {
        m.array(3);
        m.string(&g.name);
        m.gem_version(&g.version);
        m.string(&g.platform);
    }
    m.finish()
}

/// Which spec index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Index {
    Specs,
    Latest,
    Prerelease,
}

impl Index {
    pub fn of_file(file: &str) -> Option<Self> {
        match file {
            "specs.4.8.gz" => Some(Self::Specs),
            "latest_specs.4.8.gz" => Some(Self::Latest),
            "prerelease_specs.4.8.gz" => Some(Self::Prerelease),
            _ => None,
        }
    }
}

/// The gems `index` lists, sorted by name, version, platform: every
/// release, the newest release per name and platform, or every prerelease.
pub fn select(gems: &[Gem], index: Index) -> Vec<&Gem> {
    let mut out: Vec<&Gem> = match index {
        Index::Prerelease => gems.iter().filter(|g| g.prerelease()).collect(),
        _ => gems.iter().filter(|g| !g.prerelease()).collect(),
    };
    out.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.platform.cmp(&b.platform))
            .then_with(|| compare_versions(&a.version, &b.version))
    });
    if index == Index::Latest {
        let mut latest: Vec<&Gem> = Vec::new();
        for g in out {
            match latest.last_mut() {
                Some(l) if l.name == g.name && l.platform == g.platform => *l = g,
                _ => latest.push(g),
            }
        }
        return latest;
    }
    out
}

/// Gzip without a timestamp, so equal content has an equal digest.
pub fn gzip(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), flate2::Compression::default());
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_default()
}

/// Zlib deflate (the `.rz` wrapper).
pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_default()
}

/// `Marshal.dump(spec)` of the quick gemspec: the `Gem::Specification`
/// `_dump` array (19 fields).
pub fn quick_spec(g: &Gem) -> Vec<u8> {
    let mut inner = Marshal::new();
    inner.array(19);
    inner.string("3.0.3"); // rubygems_version
    inner.int(4); // specification_version
    inner.string(&g.name);
    inner.gem_version(&g.version);
    inner.nil(); // date
    inner.opt_string(g.summary.as_deref());
    inner.gem_requirement(&g.required_ruby);
    inner.gem_requirement(&g.required_rubygems);
    inner.string(&g.platform); // original_platform
    inner.array(g.deps.len());
    for d in &g.deps {
        inner.gem_dependency(d);
    }
    inner.string(""); // rubyforge_project
    match &g.email {
        Some(Email::One(e)) => inner.string(e),
        Some(Email::List(l)) => inner.strings(l),
        None => inner.nil(),
    }
    inner.strings(&g.authors);
    inner.opt_string(g.description.as_deref());
    inner.opt_string(g.homepage.as_deref());
    inner.bool(true); // has_rdoc
    inner.string(&g.platform); // new_platform
    inner.array(0); // licenses: Nexus serves them empty
    inner.hash(0); // metadata
    let inner = inner.finish();
    let mut outer = Marshal::new();
    outer.user_defined("Gem::Specification", &inner);
    outer.finish()
}

/// `api/v1/dependencies`: one hash per gem version.
pub fn dependencies(gems: &[&Gem]) -> Vec<u8> {
    let mut m = Marshal::new();
    m.array(gems.len());
    for g in gems {
        m.hash(4);
        m.symbol("name");
        m.string(&g.name);
        m.symbol("number");
        m.string(&g.version);
        m.symbol("platform");
        m.string(&g.platform);
        m.symbol("dependencies");
        let deps: Vec<&Dep> = g.runtime_deps().collect();
        m.array(deps.len());
        for d in deps {
            m.array(2);
            m.string(&d.name);
            m.string(&requirement_text(&d.requirement, ", "));
        }
    }
    m.finish()
}

/// One compact-index `info/<name>` line of `g` with the `.gem`'s sha256.
pub fn info_line(g: &Gem, sha256: &str) -> String {
    let version = if g.platform == "ruby" {
        g.version.clone()
    } else {
        format!("{}-{}", g.version, g.platform)
    };
    let deps: Vec<String> = g
        .runtime_deps()
        .map(|d| format!("{}:{}", d.name, requirement_text(&d.requirement, "&")))
        .collect();
    let mut tail = vec![format!("checksum:{sha256}")];
    if !unrestricted(&g.required_ruby) {
        tail.push(format!("ruby:{}", requirement_text(&g.required_ruby, "&")));
    }
    if !unrestricted(&g.required_rubygems) {
        tail.push(format!(
            "rubygems:{}",
            requirement_text(&g.required_rubygems, "&")
        ));
    }
    format!("{version} {}|{}", deps.join(","), tail.join(","))
}

/// `info/<name>`: `---` and one line per version (ascending), no final newline.
pub fn info_body(versions: &[(&Gem, &str)]) -> String {
    let mut sorted: Vec<&(&Gem, &str)> = versions.iter().collect();
    sorted.sort_by(|a, b| compare_versions(&a.0.version, &b.0.version));
    let mut out = String::from("---");
    for (g, sha) in sorted {
        out.push('\n');
        out.push_str(&info_line(g, sha));
    }
    out
}

/// `versions`: `created_at`, `---`, then `<name> <v,...> <md5 of info>` per
/// gem (sorted by name; `infos` is `(name, versions ascending, info body)`).
pub fn versions_body(created_at: &str, infos: &[(String, Vec<String>, String)]) -> String {
    let mut out = format!("created_at: {created_at}\n---\n");
    let mut sorted: Vec<&(String, Vec<String>, String)> = infos.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, versions, info) in sorted {
        out.push_str(&format!(
            "{name} {} {}\n",
            versions.join(","),
            md5_hex(info.as_bytes())
        ));
    }
    out
}

pub fn md5_hex(data: &[u8]) -> String {
    use md5::Digest;
    hex::encode(md5::Md5::digest(data))
}

pub fn sha1_hex(data: &[u8]) -> String {
    use sha1::Digest;
    hex::encode(sha1::Sha1::digest(data))
}

/// The gem names of a `gems=a,b` query.
pub fn requested_gems(query: Option<&str>) -> Vec<String> {
    let Some(q) = query else {
        return Vec::new();
    };
    url::form_urlencoded::parse(q.as_bytes())
        .filter(|(k, _)| k == "gems")
        .flat_map(|(_, v)| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const META: &str = r#"--- !ruby/object:Gem::Specification
name: pg1
version: !ruby/object:Gem::Version
  version: 1.1.0
platform: ruby
authors:
- EpAuthor
dependencies:
- !ruby/object:Gem::Dependency
  name: rake
  requirement: !ruby/object:Gem::Requirement
    requirements:
    - - ">="
      - !ruby/object:Gem::Version
        version: '1.0'
  type: :runtime
  prerelease: false
- !ruby/object:Gem::Dependency
  name: rspec
  requirement: !ruby/object:Gem::Requirement
    requirements:
    - - "~>"
      - !ruby/object:Gem::Version
        version: '3.0'
  type: :development
description: Ep description
email:
- ep@example.invalid
homepage: https://example.invalid/g
licenses:
- MIT
metadata: {}
required_ruby_version: !ruby/object:Gem::Requirement
  requirements:
  - - ">="
    - !ruby/object:Gem::Version
      version: '2.0'
required_rubygems_version: !ruby/object:Gem::Requirement
  requirements:
  - - ">"
    - !ruby/object:Gem::Version
      version: 1.3.1
summary: Ep summary
"#;

    fn gem(name: &str, v: &str) -> Gem {
        Gem {
            name: name.into(),
            version: v.into(),
            platform: "ruby".into(),
            ..Default::default()
        }
    }

    #[test]
    fn metadata_is_read_through_the_ruby_tags() {
        let g = parse_metadata(META).unwrap();
        assert_eq!(g.name, "pg1");
        assert_eq!(g.version, "1.1.0");
        assert_eq!(g.platform, "ruby");
        assert_eq!(g.authors, vec!["EpAuthor"]);
        assert_eq!(
            g.email,
            Some(Email::List(vec!["ep@example.invalid".into()]))
        );
        assert_eq!(g.licenses, vec!["MIT"]);
        assert_eq!(g.required_ruby, vec![(">=".into(), "2.0".into())]);
        assert_eq!(g.required_rubygems, vec![(">".into(), "1.3.1".into())]);
        assert_eq!(g.deps.len(), 2);
        assert!(g.deps[0].runtime && !g.deps[1].runtime);
        assert_eq!(g.file_name(), "pg1-1.1.0.gem");
        assert!(parse_metadata("name: x").is_none());
    }

    #[test]
    fn versions_compare_like_gem_version() {
        assert_eq!(compare_versions("1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.0.0.pre", "1.0.0"), Ordering::Less);
        assert_eq!(compare_versions("2.0.0.pre", "1.1.0"), Ordering::Greater);
        assert_eq!(compare_versions("1.10", "1.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.0.a", "1.0.b"), Ordering::Less);
        assert!(is_prerelease("2.0.0.pre") && !is_prerelease("2.0.0"));
    }

    #[test]
    fn the_indexes_select_releases_latest_and_prereleases() {
        let gems = vec![
            gem("b", "1.0"),
            gem("a", "1.1.0"),
            gem("a", "1.0.0"),
            gem("a", "2.0.0.pre"),
        ];
        let v = |l: Vec<&Gem>| l.iter().map(|g| g.full_name()).collect::<Vec<_>>();
        assert_eq!(
            v(select(&gems, Index::Specs)),
            ["a-1.0.0", "a-1.1.0", "b-1.0"]
        );
        assert_eq!(v(select(&gems, Index::Latest)), ["a-1.1.0", "b-1.0"]);
        assert_eq!(v(select(&gems, Index::Prerelease)), ["a-2.0.0.pre"]);
        assert_eq!(Index::of_file("latest_specs.4.8.gz"), Some(Index::Latest));
        assert_eq!(Index::of_file("specs.4.8"), None);
    }

    #[test]
    fn marshal_longs_follow_w_long() {
        let enc = |n| {
            let mut m = Marshal::new();
            m.long(n);
            m.finish()[2..].to_vec()
        };
        assert_eq!(enc(0), [0]);
        assert_eq!(enc(1), [6]);
        assert_eq!(enc(122), [127]);
        assert_eq!(enc(123), [1, 123]);
        assert_eq!(enc(256), [2, 0, 1]);
        assert_eq!(enc(-1), [0xfa]);
        assert_eq!(enc(-124), [0xff, 0x84]);
    }

    #[test]
    fn a_spec_index_is_marshal_of_triples() {
        let g = gem("a", "1.0");
        let bytes = specs_index(&[&g]);
        let mut want = vec![4, 8, b'[', 6, b'[', 8];
        want.extend_from_slice(b"I\"\x06a\x06:\x06ET");
        want.extend_from_slice(b"U:\x11Gem::Version[\x06I\"\x081.0\x06:\x06ET");
        want.extend_from_slice(b"I\"\x09ruby\x06:\x06ET");
        assert_eq!(bytes, want);
        // stable bytes: equal content, equal digest
        assert_eq!(sha1_hex(&gzip(&bytes)), sha1_hex(&gzip(&bytes)));
    }

    #[test]
    fn dependency_records_carry_runtime_dependencies_only() {
        let g = parse_metadata(META).unwrap();
        let bytes = dependencies(&[&g]);
        let s = String::from_utf8_lossy(&bytes);
        assert!(s.contains("rake") && s.contains(">= 1.0") && !s.contains("rspec"));
        assert!(s.contains(":\tname") && s.contains(":\x0bnumber"));
        assert_eq!(dependencies(&[]), vec![4, 8, b'[', 0]);
    }

    #[test]
    fn the_quick_spec_is_a_user_defined_specification() {
        let g = parse_metadata(META).unwrap();
        let bytes = quick_spec(&g);
        assert_eq!(&bytes[..3], b"\x04\x08u");
        let s = String::from_utf8_lossy(&bytes);
        for want in [
            "Gem::Specification",
            "ep@example.invalid",
            "EpAuthor",
            "Ep summary",
        ] {
            assert!(s.contains(want), "{want}");
        }
        assert!(!deflate(&bytes).is_empty());
    }

    #[test]
    fn the_compact_index_matches_nexus() {
        let mut a = gem("epci", "1.0.0");
        a.required_ruby = vec![(">=".into(), "2.0".into())];
        let mut b = parse_metadata(META).unwrap();
        b.name = "epci".into();
        b.version = "2.0.0.pre".into();
        b.required_rubygems = vec![(">".into(), "1.3.1".into())];
        let body = info_body(&[(&b, "bb"), (&a, "aa")]);
        assert_eq!(
            body,
            "---\n1.0.0 |checksum:aa,ruby:>= 2.0\n\
             2.0.0.pre rake:>= 1.0|checksum:bb,ruby:>= 2.0,rubygems:> 1.3.1"
        );
        let versions = versions_body(
            "2026-01-01T00:00:00.000Z",
            &[(
                "epci".into(),
                vec!["1.0.0".into(), "2.0.0.pre".into()],
                body.clone(),
            )],
        );
        assert_eq!(
            versions,
            format!(
                "created_at: 2026-01-01T00:00:00.000Z\n---\nepci 1.0.0,2.0.0.pre {}\n",
                md5_hex(body.as_bytes())
            )
        );
    }

    #[test]
    fn the_gems_parameter_is_split_on_commas() {
        assert_eq!(requested_gems(Some("gems=a,b,%20c")), ["a", "b", "c"]);
        assert!(requested_gems(Some("gems=")).is_empty());
        assert!(requested_gems(None).is_empty());
    }
}
