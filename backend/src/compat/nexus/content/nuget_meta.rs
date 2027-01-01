//! NuGet package metadata as the compatibility layer renders it (N6.6, REQ-NEXUS-FMT-A-080..085):
//! the pure half of [`super::nuget_hosted`].
//!
//! - [`Nuspec`]: the fields of a package's `.nuspec` the documents carry.
//! - [`compare_versions`]: NuGet's version order (numeric release parts,
//!   a release above its pre-releases, labels compared case-insensitively).
//! - The V3 documents: registration index, leaf and catalog entry, the flat
//!   container version list and the search answer.
//! - The V2 OData documents: the service document, `$metadata`, Atom entries
//!   and feeds, and the deprecation error.

use std::cmp::Ordering;

use base64::Engine;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

/// `$metadata` for the NuGet V2 OData feed served by the compatibility layer.
pub const ODATA_METADATA: &str = include_str!("nuget_metadata.xml");

/// The text of a search term that is too short.
pub const SHORT_TERM: &str = "3 characters or more are required with a trailing wildcard (*)";

/// The package type of a symbol package.
pub const SYMBOLS_PACKAGE: &str = "SymbolsPackage";

/// One dependency group of a `.nuspec`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DependencyGroup {
    /// `targetFramework`, `None` for a group without one (or no group).
    pub target_framework: Option<String>,
    /// `(id, version range)` pairs.
    pub dependencies: Vec<(String, String)>,
}

/// The fields of a `.nuspec` the Nexus documents carry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Nuspec {
    pub id: String,
    pub version: String,
    pub title: String,
    pub authors: String,
    pub description: String,
    pub summary: String,
    pub tags: String,
    pub project_url: String,
    pub license_url: String,
    pub icon_url: String,
    pub copyright: String,
    pub release_notes: String,
    pub language: String,
    pub min_client_version: String,
    pub require_license_acceptance: bool,
    pub dependency_groups: Vec<DependencyGroup>,
    pub package_types: Vec<String>,
}

impl Nuspec {
    /// Whether the package declares itself a symbol package.
    pub fn is_symbols(&self) -> bool {
        self.package_types
            .iter()
            .any(|t| t.eq_ignore_ascii_case(SYMBOLS_PACKAGE))
    }

    /// The title, the id when there is none.
    pub fn title_or_id(&self) -> &str {
        if self.title.is_empty() {
            &self.id
        } else {
            &self.title
        }
    }

    /// The summary, the description when there is none.
    pub fn summary_or_description(&self) -> &str {
        if self.summary.is_empty() {
            &self.description
        } else {
            &self.summary
        }
    }

    /// The tags as a list (separated by blanks or commas).
    pub fn tag_list(&self) -> Vec<String> {
        self.tags
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// The authors as a list (separated by commas).
    pub fn author_list(&self) -> Vec<String> {
        self.authors
            .split(',')
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// The V2 `Dependencies` value: `id:range:tfm` joined by `|`.
    pub fn v2_dependencies(&self) -> String {
        let mut out = Vec::new();
        for g in &self.dependency_groups {
            let tfm = g.target_framework.as_deref().unwrap_or("");
            if g.dependencies.is_empty() {
                out.push(format!("::{tfm}"));
            }
            for (id, range) in &g.dependencies {
                out.push(format!("{id}:{range}:{tfm}"));
            }
        }
        out.join("|")
    }
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        (a.key.local_name().as_ref() == name)
            .then(|| {
                a.normalized_value(quick_xml::XmlVersion::Explicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
            .flatten()
    })
}

/// Parses a `.nuspec`; `None` when it is no XML or names no id and version.
pub fn parse_nuspec(xml: &str) -> Option<Nuspec> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut out = Nuspec::default();
    let mut stack: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut group: Option<DependencyGroup> = None;
    let mut ungrouped = DependencyGroup::default();
    loop {
        let event = match reader.read_event() {
            Ok(e) => e,
            Err(_) => return None,
        };
        match event {
            Event::Eof => break,
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_string();
                if name == "group" && stack.last().map(String::as_str) == Some("dependencies") {
                    group = Some(DependencyGroup {
                        target_framework: attr(&e, "targetFramework").filter(|t| !t.is_empty()),
                        dependencies: Vec::new(),
                    });
                }
                start_element(&name, &e, &stack, &mut group, &mut ungrouped, &mut out);
                stack.push(name);
                text.clear();
            }
            Event::Empty(e) => {
                let name = e.local_name().as_ref().to_string();
                if name == "group" && stack.last().map(String::as_str) == Some("dependencies") {
                    out.dependency_groups.push(DependencyGroup {
                        target_framework: attr(&e, "targetFramework").filter(|t| !t.is_empty()),
                        dependencies: Vec::new(),
                    });
                    continue;
                }
                start_element(&name, &e, &stack, &mut group, &mut ungrouped, &mut out);
            }
            Event::Text(t) => text.push_str(&t),
            Event::CData(c) => text.push_str(&c),
            Event::GeneralRef(e) => {
                if let Ok(Some(c)) = e.resolve_char_ref() {
                    text.push(c);
                } else {
                    let name: &str = &e;
                    text.push_str(match name {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            Event::End(_) => {
                let name = stack.pop().unwrap_or_default();
                let in_metadata = stack.last().map(String::as_str) == Some("metadata");
                if name == "group" {
                    if let Some(g) = group.take() {
                        out.dependency_groups.push(g);
                    }
                }
                if in_metadata {
                    metadata_field(&mut out, &name, text.trim());
                }
                text.clear();
            }
            _ => {}
        }
    }
    if !ungrouped.dependencies.is_empty() {
        out.dependency_groups.insert(0, ungrouped);
    }
    (!out.id.is_empty() && !out.version.is_empty()).then_some(out)
}

/// A `<dependency>` or `<packageType>` element (start or empty).
fn start_element(
    name: &str,
    e: &quick_xml::events::BytesStart<'_>,
    stack: &[String],
    group: &mut Option<DependencyGroup>,
    ungrouped: &mut DependencyGroup,
    out: &mut Nuspec,
) {
    let parent = stack.last().map(String::as_str);
    match (name, parent) {
        ("dependency", Some("group")) | ("dependency", Some("dependencies")) => {
            let Some(id) = attr(e, "id") else { return };
            let range = attr(e, "version").unwrap_or_default();
            match (parent, group.as_mut()) {
                (Some("group"), Some(g)) => g.dependencies.push((id, range)),
                _ => ungrouped.dependencies.push((id, range)),
            }
        }
        ("packageType", Some("packageTypes")) => {
            if let Some(t) = attr(e, "name") {
                out.package_types.push(t);
            }
        }
        _ => {}
    }
}

fn metadata_field(out: &mut Nuspec, name: &str, value: &str) {
    let v = value.to_string();
    match name {
        "id" => out.id = v,
        "version" => out.version = v,
        "title" => out.title = v,
        "authors" => out.authors = v,
        "description" => out.description = v,
        "summary" => out.summary = v,
        "tags" => out.tags = v,
        "projectUrl" => out.project_url = v,
        "licenseUrl" => out.license_url = v,
        "iconUrl" => out.icon_url = v,
        "copyright" => out.copyright = v,
        "releaseNotes" => out.release_notes = v,
        "language" => out.language = v,
        "minClientVersion" => out.min_client_version = v,
        "requireLicenseAcceptance" => {
            out.require_license_acceptance = value.eq_ignore_ascii_case("true")
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- versions ----

/// `(release parts, pre-release labels)` of a version, build metadata dropped.
fn split_version(v: &str) -> (Vec<u64>, Vec<String>) {
    let v = v.split('+').next().unwrap_or(v);
    let (release, pre) = match v.split_once('-') {
        Some((r, p)) => (r, Some(p)),
        None => (v, None),
    };
    let mut parts: Vec<u64> = release.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    parts.resize(parts.len().max(4), 0);
    let labels = pre
        .map(|p| p.split('.').map(str::to_string).collect())
        .unwrap_or_default();
    (parts, labels)
}

/// Whether `v` is a pre-release (`1.0.0-beta`).
pub fn is_prerelease(v: &str) -> bool {
    !split_version(v).1.is_empty()
}

fn compare_label(a: &str, b: &str) -> Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()),
    }
}

/// NuGet's version order.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let (ra, pa) = split_version(a);
    let (rb, pb) = split_version(b);
    ra.cmp(&rb)
        .then_with(|| match (pa.is_empty(), pb.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (x, y) in pa.iter().zip(pb.iter()) {
                    let o = compare_label(x, y);
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                pa.len().cmp(&pb.len())
            }
        })
}

// ----------------------------------------------------------------- packages ----

/// One package version of a repository, described.
#[derive(Debug, Clone)]
pub struct Package {
    pub nuspec: Nuspec,
    /// When it was pushed.
    pub published: DateTime<Utc>,
    pub size: i64,
    /// The SHA-512 of the `.nupkg`, Base64.
    pub sha512_b64: String,
}

impl Package {
    pub fn lower_id(&self) -> String {
        self.nuspec.id.to_lowercase()
    }
    pub fn lower_version(&self) -> String {
        self.nuspec.version.to_lowercase()
    }
}

/// Hex SHA-512 → Base64 (the V2 `PackageHash`).
pub fn sha512_b64(hex_digest: &str) -> String {
    let bytes = hex::decode(hex_digest).unwrap_or_default();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Sorts `packages` by version and keeps the first one per version.
pub fn sort_versions(packages: &mut Vec<Package>) {
    packages.sort_by(|a, b| compare_versions(&a.nuspec.version, &b.nuspec.version));
    packages.dedup_by(|a, b| a.nuspec.version.eq_ignore_ascii_case(&b.nuspec.version));
}

/// NuGet's time format (UTC, milliseconds).
pub fn nuget_time(at: &DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The URLs the documents of one repository point at.
#[derive(Debug, Clone)]
pub struct Urls {
    /// `<base>/repository/<r>` (no trailing `/`).
    pub rb: String,
    /// The registration base the request came in on (trailing `/`).
    pub registration: String,
}

impl Urls {
    pub fn content(&self, lid: &str, lv: &str) -> String {
        format!("{}/v3/content/{lid}/{lv}/{lid}.{lv}.nupkg", self.rb)
    }
    pub fn catalog(&self, lid: &str, lv: &str) -> String {
        format!("{}/v3/catalog/{lid}.{lv}.json", self.rb)
    }
    pub fn registration_index(&self, lid: &str) -> String {
        format!("{}{lid}/index.json", self.registration)
    }
    pub fn leaf(&self, lid: &str, lv: &str) -> String {
        format!("{}{lid}/{lv}.json", self.registration)
    }
}

/// A target framework as Nexus names it in a registration (`net8.0` →
/// `.NETFramework8.0`, `netstandard2.0` → `.NETStandard2.0`).
pub fn framework_name(tfm: &str) -> String {
    let lower = tfm.to_ascii_lowercase();
    let named = |prefix: &str, name: &str| -> Option<String> {
        let rest = lower.strip_prefix(prefix)?;
        if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return None;
        }
        let version = if rest.contains('.') {
            rest.to_string()
        } else {
            rest.chars().map(String::from).collect::<Vec<_>>().join(".")
        };
        Some(format!("{name}{version}"))
    };
    named("netstandard", ".NETStandard")
        .or_else(|| named("netcoreapp", ".NETCoreApp"))
        .or_else(|| named("net", ".NETFramework"))
        .unwrap_or_else(|| tfm.to_string())
}

/// The catalog entry of `p`.
pub fn catalog_entry(p: &Package, urls: &Urls) -> Value {
    let n = &p.nuspec;
    let groups: Vec<Value> = n
        .dependency_groups
        .iter()
        .map(|g| {
            let deps: Vec<Value> = g
                .dependencies
                .iter()
                .map(|(id, range)| {
                    json!({
                        "id": id,
                        "range": range,
                        "registration": urls.registration_index(&id.to_lowercase()),
                    })
                })
                .collect();
            let mut o = serde_json::Map::new();
            if let Some(t) = &g.target_framework {
                o.insert("targetFramework".into(), json!(framework_name(t)));
            }
            o.insert("dependencies".into(), Value::Array(deps));
            Value::Object(o)
        })
        .collect();
    json!({
        "@id": urls.catalog(&p.lower_id(), &p.lower_version()),
        "authors": n.authors,
        "dependencyGroups": groups,
        "description": n.description,
        "iconUrl": n.icon_url,
        "id": n.id,
        "licenseUrl": n.license_url,
        "listed": true,
        "minClientVersion": n.min_client_version,
        "projectUrl": n.project_url,
        "published": nuget_time(&p.published),
        "requireLicenseAcceptance": n.require_license_acceptance,
        "summary": n.summary_or_description(),
        "tags": n.tag_list(),
        "title": n.title_or_id(),
        "version": n.version,
    })
}

/// The registration index of one package id (`packages` sorted, not empty).
pub fn registration_index(lid: &str, packages: &[Package], urls: &Urls) -> Value {
    let items: Vec<Value> = packages
        .iter()
        .map(|p| {
            let lv = p.lower_version();
            json!({
                "@id": urls.leaf(lid, &lv),
                "catalogEntry": catalog_entry(p, urls),
                "packageContent": urls.content(lid, &lv),
            })
        })
        .collect();
    let lower = packages.first().map(|p| p.nuspec.version.clone());
    let upper = packages.last().map(|p| p.nuspec.version.clone());
    let index = urls.registration_index(lid);
    json!({
        "count": 1,
        "items": [{
            "@id": format!(
                "{index}#page/{}/{}",
                lower.clone().unwrap_or_default(),
                upper.clone().unwrap_or_default()
            ),
            "count": packages.len(),
            "lower": lower,
            "upper": upper,
            "parent": index,
            "items": items,
        }],
    })
}

/// A registration leaf, as Nexus answers it.
pub fn leaf(url: &str) -> Value {
    json!({"listed": false, "@id": url})
}

/// The flat container version list.
pub fn versions_document(packages: &[Package]) -> Value {
    let v: Vec<String> = packages.iter().map(|p| p.lower_version()).collect();
    json!({"versions": v})
}

// ------------------------------------------------------------------- search ----

/// The terms of a search query, `Err` with the short-term text when one is
/// shorter than three characters. An empty query has no terms.
pub fn search_terms(q: &str) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    for term in q.split_whitespace() {
        let bare = term.trim_end_matches('*');
        if bare.chars().count() < 3 {
            return Err(SHORT_TERM);
        }
        out.push(bare.to_lowercase());
    }
    Ok(out)
}

/// Whether `n` matches every one of `terms` (id, title, description,
/// summary, tags or authors).
pub fn matches(n: &Nuspec, terms: &[String]) -> bool {
    let fields = [
        &n.id,
        &n.title,
        &n.description,
        &n.summary,
        &n.tags,
        &n.authors,
    ]
    .map(|f| f.to_lowercase());
    terms
        .iter()
        .all(|t| fields.iter().any(|f| f.contains(t.as_str())))
}

/// One package id's versions as a search hit sees them: `None` when no
/// version is left (pre-releases dropped without `prerelease`).
pub fn search_hit(
    versions: &[Package],
    prerelease: bool,
    terms: &[String],
    urls: &Urls,
) -> Option<Value> {
    let shown: Vec<&Package> = versions
        .iter()
        .filter(|p| prerelease || !is_prerelease(&p.nuspec.version))
        .collect();
    let latest = *shown.last()?;
    if !matches(&latest.nuspec, terms) {
        return None;
    }
    let lid = latest.lower_id();
    let n = &latest.nuspec;
    let list: Vec<Value> = shown
        .iter()
        .map(|p| {
            json!({
                "version": p.nuspec.version,
                "downloads": 0,
                "@id": urls.leaf(&lid, &p.lower_version()),
            })
        })
        .collect();
    Some(json!({
        "id": n.id,
        "version": n.version,
        "description": n.description,
        "versions": list,
        "authors": n.author_list(),
        "projectUrl": n.project_url,
        "registration": urls.registration_index(&lid),
        "summary": n.summary_or_description(),
        "tags": n.tag_list(),
        "title": n.title_or_id(),
        "totalDownloads": 0,
        "verified": false,
    }))
}

// ---------------------------------------------------------------------- V2 ----

/// The V2 service document.
pub const SERVICE_DOCUMENT: &str = r#"<?xml version="1.0" encoding="utf-8" standalone="yes"?>
  <service xmlns:atom="http://www.w3.org/2005/Atom"
           xmlns:app="http://www.w3.org/2007/app"
           xmlns="http://www.w3.org/2007/app">
   <workspace>
    <atom:title>Default</atom:title>
    <collection href="Packages">
     <atom:title>Packages</atom:title>
    </collection>
   </workspace>
  </service>
"#;

/// The answer to a retired unfiltered V2 query.
pub const DEPRECATED: &str = r#"<?xml version="1.0" encoding="utf-8"?><m:error xmlns:m="http://schemas.microsoft.com/ado/2007/08/dataservices/metadata"><m:code>NuGet.V2.Deprecated</m:code><m:message xml:lang="en-US">The combination of parameters provided to this OData endpoint is no longer supported. Please refer to the following URL for more information about this deprecation: https://aka.ms/nuget/odata-deprecation</m:message></m:error>"#;

/// An OData error document with `code` and `message`.
pub fn odata_error(code: u16, message: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?>\n\
         <error xmlns=\"http://schemas.microsoft.com/ado/2007/08/dataservices/metadata\">\n  \
         <code>{code}</code>\n  <message xml:lang=\"en-US\">{}</message>\n</error>\n",
        xml_escape(message)
    )
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// `<d:name>value</d:name>`, or the null form for an empty value.
fn d_string(name: &str, value: &str) -> String {
    if value.is_empty() {
        format!("      <d:{name} m:null=\"true\"></d:{name}>\n")
    } else {
        format!("      <d:{name}>{}</d:{name}>\n", xml_escape(value))
    }
}

fn d_typed(name: &str, ty: &str, value: &str) -> String {
    format!("      <d:{name} m:type=\"{ty}\">{value}</d:{name}>\n")
}

/// Which of a package id's versions is the latest stable / latest overall.
#[derive(Debug, Clone, Copy, Default)]
pub struct Latest {
    pub latest: bool,
    pub absolute: bool,
}

/// The `(latest stable, latest overall)` flags of every entry of one id
/// (`versions` sorted ascending).
pub fn latest_flags(versions: &[Package]) -> Vec<Latest> {
    let stable = versions
        .iter()
        .rposition(|p| !is_prerelease(&p.nuspec.version));
    (0..versions.len())
        .map(|i| Latest {
            latest: Some(i) == stable,
            absolute: i + 1 == versions.len(),
        })
        .collect()
}

/// One V2 Atom entry (indented like Nexus's; `ns` adds the namespaces of a
/// stand-alone entry document).
pub fn v2_entry(p: &Package, flags: Latest, rb: &str, ns: bool) -> String {
    let n = &p.nuspec;
    let key = format!(
        "Packages(Id='{}',Version='{}')",
        xml_escape(&n.id),
        xml_escape(&n.version)
    );
    let at = nuget_time(&p.published);
    let mut s = String::new();
    if ns {
        s.push_str("  <entry xmlns:d=\"http://schemas.microsoft.com/ado/2007/08/dataservices\" xmlns:m=\"http://schemas.microsoft.com/ado/2007/08/dataservices/metadata\" xmlns=\"http://www.w3.org/2005/Atom\">\n");
    } else {
        s.push_str("  <entry>\n");
    }
    s.push_str(&format!("    <id>{rb}/{key}</id>\n"));
    s.push_str(&format!(
        "    <title type=\"text\">{}</title>\n",
        xml_escape(&n.id)
    ));
    s.push_str(&format!(
        "    <summary type=\"text\">{}</summary>\n",
        xml_escape(n.summary_or_description())
    ));
    s.push_str(&format!("    <updated>{at}</updated>\n"));
    s.push_str(&format!(
        "    <author>\n      <name>{}</name>\n    </author>\n",
        xml_escape(&n.authors)
    ));
    s.push_str(&format!(
        "    <link rel=\"edit-media\" title=\"V2FeedPackage\" href=\"{key}/$value\" />\n"
    ));
    s.push_str(&format!(
        "    <link rel=\"edit\" title=\"V2FeedPackage\" href=\"{key}\" />\n"
    ));
    s.push_str("    <category term=\"NuGetGallery.V2FeedPackage\" scheme=\"http://schemas.microsoft.com/ado/2007/08/dataservices/scheme\" />\n");
    s.push_str(&format!(
        "    <content type=\"application/zip\" src=\"{rb}/{}/{}\" />\n",
        xml_escape(&n.id),
        xml_escape(&n.version)
    ));
    s.push_str("    <m:properties>\n");
    s.push_str(&format!(
        "      <d:Version>{}</d:Version>\n",
        xml_escape(&n.version)
    ));
    s.push_str(&d_string("Copyright", &n.copyright));
    s.push_str(&d_typed("Created", "Edm.DateTime", &at));
    s.push_str(&d_string("Dependencies", &n.v2_dependencies()));
    s.push_str(&d_string("Description", &n.description));
    s.push_str(&d_typed("DownloadCount", "Edm.Int32", "0"));
    s.push_str(&d_string("GalleryDetailsUrl", ""));
    s.push_str(&d_string("IconUrl", &n.icon_url));
    s.push_str(&d_typed(
        "IsLatestVersion",
        "Edm.Boolean",
        &flags.latest.to_string(),
    ));
    s.push_str(&d_typed(
        "IsAbsoluteLatestVersion",
        "Edm.Boolean",
        &flags.absolute.to_string(),
    ));
    s.push_str(&d_typed(
        "IsPrerelease",
        "Edm.Boolean",
        &is_prerelease(&n.version).to_string(),
    ));
    s.push_str(&d_typed("Published", "Edm.DateTime", &at));
    s.push_str(&d_string("Language", &n.language));
    s.push_str(&d_string("LicenseUrl", &n.license_url));
    s.push_str(&d_string("PackageHash", &p.sha512_b64));
    s.push_str(&d_string("PackageHashAlgorithm", "SHA512"));
    s.push_str(&d_typed("PackageSize", "Edm.Int64", &p.size.to_string()));
    s.push_str(&d_string("ProjectUrl", &n.project_url));
    s.push_str(&d_string("ReportAbuseUrl", ""));
    s.push_str(&d_string("ReleaseNotes", &n.release_notes));
    s.push_str(&d_typed(
        "RequireLicenseAcceptance",
        "Edm.Boolean",
        &n.require_license_acceptance.to_string(),
    ));
    s.push_str(&d_string("Tags", &n.tags));
    s.push_str(&d_string("Title", &n.title));
    s.push_str(&d_typed("VersionDownloadCount", "Edm.Int32", "0"));
    s.push_str("    </m:properties>\n  </entry>\n");
    s
}

/// A V2 Atom feed named `title` of `entries` (already rendered).
pub fn v2_feed(title: &str, rb: &str, now: &DateTime<Utc>, entries: &[String]) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?>\n");
    s.push_str(&format!(
        "<feed xml:base=\"{rb}/\" xmlns:d=\"http://schemas.microsoft.com/ado/2007/08/dataservices\" xmlns:m=\"http://schemas.microsoft.com/ado/2007/08/dataservices/metadata\" xmlns=\"http://www.w3.org/2005/Atom\">\n"
    ));
    s.push_str(&format!("  <title type=\"text\">{title}</title>\n"));
    s.push_str(&format!("  <id>{rb}/{title}</id>\n"));
    s.push_str(&format!("  <updated>{}</updated>\n", nuget_time(now)));
    s.push_str(&format!(
        "  <link rel=\"self\" title=\"{title}\" href=\"{title}\"/>\n"
    ));
    for e in entries {
        s.push_str(e);
    }
    s.push_str("</feed>");
    s
}

/// The value of OData parameter `name` in `query` (`id='Ep.Odata'` →
/// `Ep.Odata`), percent-decoded and unquoted.
pub fn odata_param(query: Option<&str>, name: &str) -> Option<String> {
    query?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        let k = urlencoding::decode(k).ok()?;
        if !k.eq_ignore_ascii_case(name) {
            return None;
        }
        let v = urlencoding::decode(&v.replace('+', " ")).ok()?.into_owned();
        let v = v.trim();
        let v = v
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .unwrap_or(v);
        Some(v.replace("''", "'"))
    })
}

/// `Packages(Id='x',Version='y')` → `(x, y)`.
pub fn packages_key(segment: &str) -> Option<(String, String)> {
    let inner = segment.strip_prefix("Packages(")?.strip_suffix(')')?;
    let mut id = None;
    let mut version = None;
    for part in inner.split(',') {
        let (k, v) = part.split_once('=')?;
        let v = v.trim().trim_matches('\'').to_string();
        match k.trim() {
            k if k.eq_ignore_ascii_case("Id") => id = Some(v),
            k if k.eq_ignore_ascii_case("Version") => version = Some(v),
            _ => return None,
        }
    }
    Some((id?, version?))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd"><metadata><id>Ep.Reg</id><version>1.0.0</version><authors>EpAuthor</authors><description>Ep description &amp; more</description><title>Ep Title</title><summary>Ep summary</summary><tags>ep test</tags><projectUrl>https://example.invalid/p</projectUrl><licenseUrl>https://example.invalid/l</licenseUrl><dependencies><group targetFramework="net8.0"><dependency id="Ep.Dep" version="1.2.3" /></group><group targetFramework="netstandard2.0" /></dependencies><packageTypes><packageType name="SymbolsPackage" /></packageTypes></metadata></package>"#;

    fn pkg(id: &str, v: &str) -> Package {
        Package {
            nuspec: Nuspec {
                id: id.into(),
                version: v.into(),
                authors: "A1, A2".into(),
                description: "desc".into(),
                ..Default::default()
            },
            published: DateTime::from_timestamp(1_700_000_000, 123_000_000).unwrap(),
            size: 10,
            sha512_b64: String::new(),
        }
    }

    fn urls() -> Urls {
        Urls {
            rb: "http://h/repository/r".into(),
            registration: "http://h/repository/r/v3/registration/".into(),
        }
    }

    #[test]
    fn a_full_nuspec_is_read() {
        let n = parse_nuspec(FULL).unwrap();
        assert_eq!(n.id, "Ep.Reg");
        assert_eq!(n.description, "Ep description & more");
        assert_eq!(n.title, "Ep Title");
        assert_eq!(n.tag_list(), vec!["ep", "test"]);
        assert_eq!(n.license_url, "https://example.invalid/l");
        assert_eq!(n.dependency_groups.len(), 2);
        assert_eq!(
            n.dependency_groups[0].dependencies,
            vec![("Ep.Dep".to_string(), "1.2.3".to_string())]
        );
        assert_eq!(
            n.dependency_groups[0].target_framework.as_deref(),
            Some("net8.0")
        );
        assert!(n.dependency_groups[1].dependencies.is_empty());
        assert!(n.is_symbols());
        assert_eq!(n.v2_dependencies(), "Ep.Dep:1.2.3:net8.0|::netstandard2.0");
    }

    #[test]
    fn ungrouped_dependencies_form_one_group() {
        let x = r#"<package><metadata><id>A</id><version>1.0</version><dependencies><dependency id="B" version="[1,2)"/></dependencies></metadata></package>"#;
        let n = parse_nuspec(x).unwrap();
        assert_eq!(n.dependency_groups.len(), 1);
        assert_eq!(n.dependency_groups[0].target_framework, None);
        assert!(!n.is_symbols());
        assert!(parse_nuspec("<package><metadata><id>A</id></metadata></package>").is_none());
        assert!(parse_nuspec("not xml <").is_none());
    }

    #[test]
    fn required_fields_only_fall_back() {
        let x = r#"<package><metadata><id>Ep.Min</id><version>0.1.0</version><authors>A1</authors><description>only required</description></metadata></package>"#;
        let n = parse_nuspec(x).unwrap();
        let p = Package {
            nuspec: n,
            ..pkg("x", "1")
        };
        let e = catalog_entry(&p, &urls());
        assert_eq!(e["title"], "Ep.Min");
        assert_eq!(e["summary"], "only required");
        assert_eq!(e["tags"], json!([]));
        assert_eq!(e["projectUrl"], "");
        assert_eq!(e["dependencyGroups"], json!([]));
        assert_eq!(e["published"], "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn versions_follow_nuget_order() {
        let mut v = vec![
            "2.0.0-beta",
            "1.10.0",
            "1.2.0",
            "2.0.0",
            "2.0.0-alpha.2",
            "1.2",
        ];
        v.sort_by(|a, b| compare_versions(a, b));
        assert_eq!(
            v,
            vec![
                "1.2.0",
                "1.2",
                "1.10.0",
                "2.0.0-alpha.2",
                "2.0.0-beta",
                "2.0.0"
            ]
        );
        assert!(is_prerelease("1.0.0-rc"));
        assert!(!is_prerelease("1.0.0+meta"));
        assert_eq!(
            compare_versions("1.0.0-Beta", "1.0.0-beta"),
            Ordering::Equal
        );
        assert_eq!(compare_versions("1.0.0-2", "1.0.0-a"), Ordering::Less);
    }

    #[test]
    fn the_registration_index_has_one_page() {
        let ps = vec![pkg("Ep.Reg", "1.0.0"), pkg("Ep.Reg", "2.0.0")];
        let d = registration_index("ep.reg", &ps, &urls());
        assert_eq!(d["count"], 1);
        let page = &d["items"][0];
        assert_eq!(page["count"], 2);
        assert_eq!(page["lower"], "1.0.0");
        assert_eq!(page["upper"], "2.0.0");
        assert_eq!(
            page["@id"],
            "http://h/repository/r/v3/registration/ep.reg/index.json#page/1.0.0/2.0.0"
        );
        assert_eq!(
            page["items"][1]["packageContent"],
            "http://h/repository/r/v3/content/ep.reg/2.0.0/ep.reg.2.0.0.nupkg"
        );
        assert_eq!(
            page["items"][0]["catalogEntry"]["@id"],
            "http://h/repository/r/v3/catalog/ep.reg.1.0.0.json"
        );
        assert_eq!(leaf("u"), json!({"listed": false, "@id": "u"}));
        assert_eq!(
            versions_document(&ps),
            json!({"versions": ["1.0.0", "2.0.0"]})
        );
    }

    #[test]
    fn frameworks_get_their_long_names() {
        assert_eq!(framework_name("net8.0"), ".NETFramework8.0");
        assert_eq!(framework_name("net472"), ".NETFramework4.7.2");
        assert_eq!(framework_name("netstandard2.0"), ".NETStandard2.0");
        assert_eq!(framework_name("netcoreapp3.1"), ".NETCoreApp3.1");
        assert_eq!(framework_name("uap10"), "uap10");
    }

    #[test]
    fn search_terms_need_three_characters() {
        assert_eq!(search_terms("").unwrap(), Vec::<String>::new());
        assert_eq!(search_terms("Ep.*").unwrap(), vec!["ep."]);
        assert_eq!(search_terms("Ep"), Err(SHORT_TERM));
        assert_eq!(search_terms("Ep*"), Err(SHORT_TERM));
        assert_eq!(search_terms("Ep Title"), Err(SHORT_TERM));
    }

    #[test]
    fn a_search_hit_shows_stable_versions_unless_asked() {
        let ps = vec![
            pkg("Ep.Q", "1.0.0"),
            pkg("Ep.Q", "1.1.0"),
            pkg("Ep.Q", "2.0.0-beta"),
        ];
        let terms = search_terms("ep.q").unwrap();
        let h = search_hit(&ps, false, &terms, &urls()).unwrap();
        assert_eq!(h["version"], "1.1.0");
        assert_eq!(h["versions"].as_array().unwrap().len(), 2);
        assert_eq!(h["authors"], json!(["A1", "A2"]));
        assert_eq!(
            h["versions"][0]["@id"],
            "http://h/repository/r/v3/registration/ep.q/1.0.0.json"
        );
        let h = search_hit(&ps, true, &terms, &urls()).unwrap();
        assert_eq!(h["version"], "2.0.0-beta");
        assert!(search_hit(&ps, true, &search_terms("nothing").unwrap(), &urls()).is_none());
        assert!(search_hit(&ps[2..], false, &[], &urls()).is_none());
    }

    #[test]
    fn v2_entries_carry_the_flags() {
        let ps = vec![
            pkg("Ep.O", "1.0.0"),
            pkg("Ep.O", "1.5.0"),
            pkg("Ep.O", "2.0.0-rc"),
        ];
        let f = latest_flags(&ps);
        assert!(!f[0].latest && !f[0].absolute);
        assert!(f[1].latest && !f[1].absolute);
        assert!(!f[2].latest && f[2].absolute);
        let e = v2_entry(&ps[1], f[1], "http://h/repository/r", true);
        assert!(e.contains("<id>http://h/repository/r/Packages(Id='Ep.O',Version='1.5.0')</id>"));
        assert!(e.contains("<d:IsLatestVersion m:type=\"Edm.Boolean\">true</d:IsLatestVersion>"));
        assert!(e.contains("<d:Copyright m:null=\"true\"></d:Copyright>"));
        assert!(e.contains("<name>A1, A2</name>"));
        let feed = v2_feed(
            "FindPackagesById",
            "http://h/repository/r",
            &ps[0].published,
            &[e],
        );
        assert!(feed.starts_with("<?xml"));
        assert!(feed.contains("<title type=\"text\">FindPackagesById</title>"));
        assert!(feed.ends_with("</feed>"));
    }

    #[test]
    fn odata_parameters_and_keys() {
        assert_eq!(
            odata_param(Some("id=%27Ep.Odata%27"), "id").as_deref(),
            Some("Ep.Odata")
        );
        assert_eq!(
            odata_param(
                Some("searchTerm='a+b'&includePrerelease=true"),
                "searchterm"
            )
            .as_deref(),
            Some("a b")
        );
        assert_eq!(odata_param(Some("x=1"), "id"), None);
        assert_eq!(
            packages_key("Packages(Id='Ep.O',Version='1.5.0')"),
            Some(("Ep.O".into(), "1.5.0".into()))
        );
        assert_eq!(packages_key("Packages()"), None);
        assert!(odata_error(400, "a<b").contains("<message xml:lang=\"en-US\">a&lt;b</message>"));
        assert_eq!(sha512_b64("00ff"), "AP8=");
    }
}
