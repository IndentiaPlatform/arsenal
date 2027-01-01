//! yum repodata as the Nexus layer renders it (N6.8, REQ-NEXUS-FMT-A-106,
//! 107): the header fields of one RPM ([`Rpm`]), the three `.xml.gz`
//! documents and the `repomd.xml` that indexes them, and the
//! re-serialisation of a proxied `repomd.xml` (108).

use std::io::Write;

use flate2::{write::GzEncoder, Compression};
use quick_xml::escape::escape;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::formats::rpm::{RpmHandler, RPM_SOURCE_ARCH};
use crate::services::curation_sync::{RpmEntry, RpmFileEntry};

/// The XML declaration Nexus writes on a `repomd.xml` it re-serialised.
pub const REWRITTEN_DECL: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>"#;

/// The header fields of one RPM that the repodata and the component show.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rpm {
    pub name: String,
    #[serde(default)]
    pub epoch: u64,
    pub version: String,
    pub release: String,
    pub arch: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub packager: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub buildhost: String,
    #[serde(default)]
    pub sourcerpm: String,
    #[serde(default)]
    pub build_time: u64,
    #[serde(default)]
    pub installed_size: u64,
    #[serde(default)]
    pub archive_size: u64,
    #[serde(default)]
    pub header_start: u64,
    #[serde(default)]
    pub header_end: u64,
    #[serde(default)]
    pub provides: Vec<RpmEntry>,
    #[serde(default)]
    pub requires: Vec<RpmEntry>,
    #[serde(default)]
    pub conflicts: Vec<RpmEntry>,
    #[serde(default)]
    pub obsoletes: Vec<RpmEntry>,
    #[serde(default)]
    pub files: Vec<RpmFileEntry>,
}

impl Rpm {
    /// The fields of the package `bytes`, `None` when it is not an RPM.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let head = RpmHandler::parse_rpm_header(bytes).ok()?;
        let info = RpmHandler::parse_rpm_repodata_info(bytes).ok()?;
        let arch = if info.source {
            RPM_SOURCE_ARCH.to_string()
        } else {
            head.arch
        };
        Some(Self {
            name: head.name,
            epoch: info.epoch.unwrap_or(0),
            version: head.version,
            release: head.release,
            arch,
            summary: head.summary.unwrap_or_default(),
            description: head.description.unwrap_or_default(),
            packager: info.packager.unwrap_or_default(),
            url: head.url.unwrap_or_default(),
            license: head.license.unwrap_or_default(),
            vendor: info.vendor.unwrap_or_default(),
            group: head.group.unwrap_or_default(),
            buildhost: info.buildhost.unwrap_or_default(),
            sourcerpm: head.source_rpm.unwrap_or_default(),
            build_time: info.build_time.unwrap_or(0),
            installed_size: info.installed_size.unwrap_or(0),
            archive_size: info.archive_size.unwrap_or(0),
            header_start: info.header_start,
            header_end: info.header_end,
            provides: info.provides,
            requires: info.requires,
            conflicts: info.conflicts,
            obsoletes: info.obsoletes,
            files: info.files,
        })
    }

    /// The component version, `<version>-<release>`.
    pub fn component_version(&self) -> String {
        format!("{}-{}", self.version, self.release)
    }

    fn version_element(&self) -> String {
        format!(
            r#"<version epoch="{}" ver="{}" rel="{}"/>"#,
            self.epoch,
            escape(&self.version),
            escape(&self.release)
        )
    }
}

/// One package of a repodata set: its fields, where it is listed and the
/// stored file's facts.
#[derive(Debug, Clone)]
pub struct Listed {
    pub rpm: Rpm,
    /// `<location href>`, relative to the repodata directory.
    pub location: String,
    pub sha256: String,
    pub size: u64,
    /// The file time (seconds).
    pub time: i64,
}

/// One generated document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    pub kind: &'static str,
    pub gz: Vec<u8>,
    pub sha256: String,
    pub open_sha256: String,
    pub open_size: usize,
}

impl Doc {
    fn of(kind: &'static str, xml: &str) -> Self {
        let gz = gzip(xml.as_bytes());
        Self {
            kind,
            sha256: sha256_hex(&gz),
            open_sha256: sha256_hex(xml.as_bytes()),
            open_size: xml.len(),
            gz,
        }
    }

    /// `repodata/<sha256>-<kind>.xml.gz`.
    pub fn location(&self) -> String {
        format!("repodata/{}-{}.xml.gz", self.sha256, self.kind)
    }
}

/// A rendered repodata directory.
#[derive(Debug, Clone)]
pub struct Repodata {
    pub repomd: String,
    pub docs: Vec<Doc>,
}

impl Repodata {
    /// The bytes of `file` below `repodata/` (`repomd.xml` or a document).
    pub fn file(&self, file: &str) -> Option<Vec<u8>> {
        if file == "repomd.xml" {
            return Some(self.repomd.clone().into_bytes());
        }
        self.docs
            .iter()
            .find(|d| d.location().strip_prefix("repodata/") == Some(file))
            .map(|d| d.gz.clone())
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// gzip without a file time, so equal input gives equal bytes.
pub fn gzip(data: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    // Writes to a Vec cannot fail.
    let _ = gz.write_all(data);
    gz.finish().unwrap_or_default()
}

fn entries(tag: &str, list: &[RpmEntry], out: &mut String) {
    if list.is_empty() {
        return;
    }
    out.push_str(&format!("      <rpm:{tag}>\n"));
    for e in list {
        out.push_str(&format!(r#"        <rpm:entry name="{}""#, escape(&e.name)));
        let attrs = [
            ("flags", &e.flags),
            ("epoch", &e.epoch),
            ("ver", &e.ver),
            ("rel", &e.rel),
        ];
        for (k, v) in attrs {
            if let Some(v) = v {
                out.push_str(&format!(r#" {k}="{}""#, escape(v)));
            }
        }
        if e.pre.as_deref() == Some("1") {
            out.push_str(r#" pre="1""#);
        }
        out.push_str("/>\n");
    }
    out.push_str(&format!("      </rpm:{tag}>\n"));
}

fn file_element(f: &RpmFileEntry) -> String {
    match &f.kind {
        Some(k) => format!(r#"<file type="{}">{}</file>"#, escape(k), escape(&f.path)),
        None => format!("<file>{}</file>", escape(&f.path)),
    }
}

/// `primary.xml`.
pub fn primary(packages: &[Listed]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<metadata xmlns=\"http://linux.duke.edu/metadata/common\" xmlns:rpm=\"http://linux.duke.edu/metadata/rpm\" packages=\"{}\">\n",
        packages.len()
    );
    for p in packages {
        let r = &p.rpm;
        out.push_str("<package type=\"rpm\">\n");
        out.push_str(&format!("  <name>{}</name>\n", escape(&r.name)));
        out.push_str(&format!("  <arch>{}</arch>\n", escape(&r.arch)));
        out.push_str(&format!("  {}\n", r.version_element()));
        out.push_str(&format!(
            "  <checksum type=\"sha256\" pkgid=\"YES\">{}</checksum>\n",
            p.sha256
        ));
        out.push_str(&format!("  <summary>{}</summary>\n", escape(&r.summary)));
        out.push_str(&format!(
            "  <description>{}</description>\n",
            escape(&r.description)
        ));
        out.push_str(&format!("  <packager>{}</packager>\n", escape(&r.packager)));
        out.push_str(&format!("  <url>{}</url>\n", escape(&r.url)));
        out.push_str(&format!(
            "  <time file=\"{}\" build=\"{}\"/>\n",
            p.time, r.build_time
        ));
        out.push_str(&format!(
            "  <size package=\"{}\" installed=\"{}\" archive=\"{}\"/>\n",
            p.size, r.installed_size, r.archive_size
        ));
        out.push_str(&format!("  <location href=\"{}\"/>\n", escape(&p.location)));
        out.push_str("  <format>\n");
        for (tag, v) in [
            ("license", &r.license),
            ("vendor", &r.vendor),
            ("group", &r.group),
            ("buildhost", &r.buildhost),
            ("sourcerpm", &r.sourcerpm),
        ] {
            out.push_str(&format!("      <rpm:{tag}>{}</rpm:{tag}>\n", escape(v)));
        }
        out.push_str(&format!(
            "      <rpm:header-range start=\"{}\" end=\"{}\"/>\n",
            r.header_start, r.header_end
        ));
        entries("provides", &r.provides, &mut out);
        entries("requires", &r.requires, &mut out);
        entries("conflicts", &r.conflicts, &mut out);
        entries("obsoletes", &r.obsoletes, &mut out);
        for f in r
            .files
            .iter()
            .filter(|f| crate::formats::rpm::is_primary_file(&f.path))
        {
            out.push_str(&format!("      {}\n", file_element(f)));
        }
        out.push_str("  </format>\n</package>\n");
    }
    out.push_str("</metadata>\n");
    out
}

fn package_open(p: &Listed) -> String {
    format!(
        "<package pkgid=\"{}\" name=\"{}\" arch=\"{}\">\n  {}\n",
        p.sha256,
        escape(&p.rpm.name),
        escape(&p.rpm.arch),
        p.rpm.version_element()
    )
}

/// `filelists.xml`.
pub fn filelists(packages: &[Listed]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<filelists xmlns=\"http://linux.duke.edu/metadata/filelists\" packages=\"{}\">\n",
        packages.len()
    );
    for p in packages {
        out.push_str(&package_open(p));
        for f in &p.rpm.files {
            out.push_str(&format!("  {}\n", file_element(f)));
        }
        out.push_str("</package>\n");
    }
    out.push_str("</filelists>\n");
    out
}

/// `other.xml`.
pub fn other(packages: &[Listed]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<otherdata xmlns=\"http://linux.duke.edu/metadata/other\" packages=\"{}\">\n",
        packages.len()
    );
    for p in packages {
        out.push_str(&package_open(p));
        out.push_str("</package>\n");
    }
    out.push_str("</otherdata>\n");
    out
}

/// The repodata of `packages`, revision and timestamps `at` (seconds).
pub fn render(packages: &[Listed], at: i64) -> Repodata {
    let docs = vec![
        Doc::of("primary", &primary(packages)),
        Doc::of("filelists", &filelists(packages)),
        Doc::of("other", &other(packages)),
    ];
    let mut repomd = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<repomd xmlns=\"http://linux.duke.edu/metadata/repo\" xmlns:rpm=\"http://linux.duke.edu/metadata/rpm\">\n",
    );
    repomd.push_str(&format!("  <revision>{at}</revision>\n"));
    // One line per entry: clients and tests read an entry as one line.
    for d in &docs {
        repomd.push_str(&format!(
            "  <data type=\"{}\"><checksum type=\"sha256\">{}</checksum><open-checksum type=\"sha256\">{}</open-checksum><location href=\"{}\"/><timestamp>{at}</timestamp><size>{}</size><open-size>{}</open-size></data>\n",
            d.kind,
            d.sha256,
            d.open_sha256,
            d.location(),
            d.gz.len(),
            d.open_size
        ));
    }
    repomd.push_str("</repomd>\n");
    Repodata { repomd, docs }
}

/// A proxied `repomd.xml` parsed and written out again with the Nexus XML
/// declaration; `None` when it is not XML.
pub fn reserialize(upstream: &[u8]) -> Option<Vec<u8>> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(upstream);
    let mut writer = quick_xml::Writer::new(Vec::with_capacity(upstream.len() + 64));
    let mut root = false;
    let mut depth = 0usize;
    loop {
        match reader.read_event().ok()? {
            Event::Eof => break,
            // The declaration is Nexus's own.
            Event::Decl(_) => {}
            e => {
                match &e {
                    Event::Start(_) => {
                        root = true;
                        depth += 1;
                    }
                    Event::End(_) => depth = depth.checked_sub(1)?,
                    Event::Empty(_) => root = true,
                    _ => {}
                }
                writer.write_event(e).ok()?;
            }
        }
    }
    if !root || depth != 0 {
        return None;
    }
    let mut out = REWRITTEN_DECL.as_bytes().to_vec();
    out.extend_from_slice(&writer.into_inner());
    Some(out)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn listed(name: &str, location: &str) -> Listed {
        Listed {
            rpm: Rpm {
                name: name.into(),
                version: "1.0".into(),
                release: "1".into(),
                arch: "noarch".into(),
                summary: "a <b> & c".into(),
                provides: vec![RpmEntry {
                    name: name.into(),
                    flags: Some("EQ".into()),
                    epoch: Some("0".into()),
                    ver: Some("1.0".into()),
                    rel: Some("1".into()),
                    pre: None,
                }],
                files: vec![RpmFileEntry {
                    path: "/usr/bin/x".into(),
                    kind: None,
                }],
                ..Rpm::default()
            },
            location: location.into(),
            sha256: "ab".repeat(32),
            size: 10,
            time: 5,
        }
    }

    #[test]
    fn primary_lists_each_package() {
        let xml = primary(&[listed("a", "a-1.0-1.noarch.rpm"), listed("b", "sub/b.rpm")]);
        assert!(xml.contains(r#"packages="2""#));
        assert!(xml.contains(r#"<version epoch="0" ver="1.0" rel="1"/>"#));
        assert!(xml.contains(r#"<location href="sub/b.rpm"/>"#));
        assert!(xml.contains("<summary>a &lt;b&gt; &amp; c</summary>"));
        assert!(xml.contains(&format!(
            r#"<checksum type="sha256" pkgid="YES">{}</checksum>"#,
            "ab".repeat(32)
        )));
        assert!(xml.contains(r#"<rpm:entry name="a" flags="EQ" epoch="0" ver="1.0" rel="1"/>"#));
        assert!(xml.contains("<file>/usr/bin/x</file>"));
    }

    #[test]
    fn filelists_and_other_are_their_documents() {
        let p = [listed("a", "a.rpm")];
        assert!(filelists(&p).contains("<filelists xmlns="));
        assert!(filelists(&p).contains("<file>/usr/bin/x</file>"));
        assert!(other(&p).contains("<otherdata xmlns="));
    }

    #[test]
    fn repomd_indexes_the_documents_by_their_digests() {
        let md = render(&[listed("a", "a.rpm")], 1234);
        assert!(md.repomd.contains("<revision>1234</revision>"));
        assert!(md
            .repomd
            .contains(r#"<repomd xmlns="http://linux.duke.edu/metadata/repo""#));
        for d in &md.docs {
            let line = md
                .repomd
                .lines()
                .find(|l| l.contains(&format!(r#"<data type="{}">"#, d.kind)))
                .unwrap();
            assert_eq!(d.sha256, sha256_hex(&d.gz));
            assert!(line.contains(&format!(
                "<checksum type=\"sha256\">{}</checksum>",
                d.sha256
            )));
            assert!(line.contains(&format!("<size>{}</size>", d.gz.len())));
            assert!(line.contains(&format!("<open-size>{}</open-size>", d.open_size)));
            assert!(line.contains(&format!(r#"<location href="{}"/>"#, d.location())));
            let file = d.location().trim_start_matches("repodata/").to_string();
            assert_eq!(md.file(&file), Some(d.gz.clone()));
        }
        assert_eq!(md.file("repomd.xml"), Some(md.repomd.clone().into_bytes()));
        assert_eq!(md.file("nope.xml.gz"), None);
        // stable bytes for equal input
        assert_eq!(render(&[listed("a", "a.rpm")], 1234).repomd, md.repomd);
    }

    #[test]
    fn proxied_repomd_is_rewritten() {
        let up = br#"<?xml version="1.0"?><repomd xmlns="http://linux.duke.edu/metadata/repo"><revision>7</revision><data type="primary"><location href="repodata/abc-primary.xml"/></data></repomd>
"#;
        let out = String::from_utf8(reserialize(up).unwrap()).unwrap();
        assert!(out.starts_with(REWRITTEN_DECL));
        assert!(out.contains("<revision>7</revision>"));
        assert!(out.contains(r#"href="repodata/abc-primary.xml""#));
        assert!(out.contains(r#"xmlns="http://linux.duke.edu/metadata/repo""#));
        assert_eq!(reserialize(b"not xml at all"), None);
        assert_eq!(reserialize(b"<a><b></a>"), None);
    }

    #[test]
    fn non_rpms_are_not_read() {
        assert_eq!(Rpm::read(b"hello"), None);
    }
}
