//! Repository layout path grammar (plan J2).
//!
//! Extracts module coordinates (organisation, module, revision) from a path
//! stored under one of the JVM layouts:
//!
//! - `maven-2-default`, `sbt-default`:
//!   `[orgPath]/[module]/[baseRev](-[folderItegRev])/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]`
//! - `maven-1-default`: `[org]/[type]s/[module]-[baseRev](-[fileItegRev]).[ext]`
//! - `ivy-default`: `[org]/[module]/[revision]/[type]s/[module](-[classifier])-[revision].[ext]`,
//!   descriptor `[org]/[module]/[revision]/ivys/ivy-[revision].xml`. Gradle's
//!   `ivy { url }` default (`[org]/[module]/[revision]/[artifact]-[revision].[ext]`)
//!   is accepted too: it is the same tree without the `[type]s` folder.
//! - `sbt-ivy-default`: `[org]/[module](/scala_[sv])(/sbt_[sbtv])/[revision]/[type]s/[module](-[classifier]).[ext]`,
//!   descriptor `.../[revision]/ivys/ivy.xml`.
//!
//! Every function is pure; the `latestVersion` search ([`super::search`])
//! applies the layout of each repository it scans.

use std::cmp::Ordering;

use crate::services::version_order::compare_digit_runs;

/// Coordinates of one artifact or descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coords {
    pub org: String,
    pub module: String,
    pub revision: String,
}

impl Coords {
    fn new(org: impl Into<String>, module: &str, revision: &str) -> Option<Self> {
        let org = org.into();
        (!org.is_empty() && !module.is_empty() && !revision.is_empty()).then(|| Self {
            org,
            module: module.to_string(),
            revision: revision.to_string(),
        })
    }
}

/// Parse `path` (no leading `/`) under `layout`. `None` when the path does
/// not match the layout or the layout is not a JVM one.
pub fn parse(layout: &str, path: &str) -> Option<Coords> {
    let segs: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    match layout {
        "maven-2-default" | "sbt-default" => maven2(&segs),
        "maven-1-default" => maven1(&segs),
        "ivy-default" => ivy(&segs),
        "sbt-ivy-default" => sbt_ivy(&segs),
        _ => None,
    }
}

/// `[orgPath]/[module]/[version]/[module]-....[ext]`
fn maven2(segs: &[&str]) -> Option<Coords> {
    let n = segs.len();
    if n < 4 {
        return None;
    }
    let (file, version, module) = (segs[n - 1], segs[n - 2], segs[n - 3]);
    if file == "maven-metadata.xml" || !file.starts_with(&format!("{module}-")) {
        return None;
    }
    // The file carries the base revision (a unique snapshot replaces
    // `SNAPSHOT` with its timestamp).
    let base = version.strip_suffix("-SNAPSHOT").unwrap_or(version);
    if !file[module.len() + 1..].starts_with(base) {
        return None;
    }
    Coords::new(segs[..n - 3].join("."), module, version)
}

/// `[org]/[type]s/[module]-[rev].[ext]`
fn maven1(segs: &[&str]) -> Option<Coords> {
    let [org, types, file] = segs else {
        return None;
    };
    if !types.ends_with('s') {
        return None;
    }
    let stem = strip_ext(file);
    // The revision starts at the first `-` followed by a digit.
    let cut = stem
        .match_indices('-')
        .map(|(i, _)| i)
        .find(|&i| stem[i + 1..].starts_with(|c: char| c.is_ascii_digit()))?;
    Coords::new(*org, &stem[..cut], &stem[cut + 1..])
}

/// `[org]/[module]/[rev]/[type]s/<file>` or `[org]/[module]/[rev]/<file>`.
fn ivy(segs: &[&str]) -> Option<Coords> {
    let (org, module, rev, file) = match segs {
        [org, module, rev, types, file] if types.ends_with('s') => (org, module, rev, file),
        [org, module, rev, file] => (org, module, rev, file),
        _ => return None,
    };
    let stem = strip_ext(file);
    let named = stem == format!("ivy-{rev}")
        || (stem.starts_with(*module) && stem.ends_with(&format!("-{rev}")));
    named.then_some(())?;
    Coords::new(*org, module, rev)
}

/// `[org]/[module](/scala_[sv])(/sbt_[sbtv])/[rev]/[type]s/<file>`.
fn sbt_ivy(segs: &[&str]) -> Option<Coords> {
    let n = segs.len();
    if !(5..=7).contains(&n) || !segs[n - 2].ends_with('s') {
        return None;
    }
    let (org, module, rev) = (segs[0], segs[1], segs[n - 3]);
    let cross = &segs[2..n - 3];
    let cross_ok = match cross {
        [] => true,
        [a] => a.starts_with("scala_") || a.starts_with("sbt_"),
        [a, b] => a.starts_with("scala_") && b.starts_with("sbt_"),
        _ => false,
    };
    let file = segs[n - 1];
    (cross_ok && (file == "ivy.xml" || file.starts_with(module))).then_some(())?;
    Coords::new(org, module, rev)
}

fn strip_ext(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(s, _)| s)
}

#[derive(Debug, PartialEq, Eq)]
enum Item<'a> {
    Num(&'a str),
    /// Qualifier rank (see [`qualifier_rank`]) and its lowercase text.
    Qual(u8, String),
}

/// Rank of a Maven qualifier: pre-releases below a release, `sp` and
/// unknown qualifiers above it.
fn qualifier_rank(q: &str) -> u8 {
    match q {
        "alpha" | "a" => 1,
        "beta" | "b" => 2,
        "milestone" | "m" => 3,
        "rc" | "cr" => 4,
        "snapshot" => 5,
        "" | "ga" | "final" | "release" => 6,
        "sp" => 7,
        _ => 8,
    }
}

fn items(v: &str) -> Vec<Item<'_>> {
    let mut out = Vec::new();
    let bytes = v.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'.' | b'-' | b'_' | b'+') {
            i += 1;
            continue;
        }
        let digit = bytes[i].is_ascii_digit();
        let start = i;
        while i < bytes.len()
            && !matches!(bytes[i], b'.' | b'-' | b'_' | b'+')
            && bytes[i].is_ascii_digit() == digit
        {
            i += 1;
        }
        let tok = &v[start..i];
        out.push(if digit {
            Item::Num(tok)
        } else {
            let q = tok.to_ascii_lowercase();
            Item::Qual(qualifier_rank(&q), q)
        });
    }
    out
}

fn compare_item(a: &Item<'_>, b: &Item<'_>) -> Ordering {
    match (a, b) {
        (Item::Num(x), Item::Num(y)) => compare_digit_runs(x, y),
        (Item::Num(_), Item::Qual(..)) => Ordering::Greater,
        (Item::Qual(..), Item::Num(_)) => Ordering::Less,
        (Item::Qual(ra, qa), Item::Qual(rb, qb)) => ra.cmp(rb).then_with(|| qa.cmp(qb)),
    }
}

/// Maven-style version order: numbers by value, `1.0-rc1 < 1.0 < 1.0.1`,
/// `1.0-SNAPSHOT < 1.0`. Equal-ranking spellings fall back to the raw
/// string so the order is total.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let (ia, ib) = (items(a), items(b));
    let zero = Item::Num("0");
    let release = Item::Qual(6, String::new());
    for i in 0..ia.len().max(ib.len()) {
        let ord = match (ia.get(i), ib.get(i)) {
            (Some(x), Some(y)) => compare_item(x, y),
            (Some(x), None) => compare_item(x, pad_for(x, &zero, &release)),
            (None, Some(y)) => compare_item(pad_for(y, &zero, &release), y),
            (None, None) => Ordering::Equal,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.cmp(b)
}

fn pad_for<'x, 'a>(other: &Item<'_>, zero: &'x Item<'a>, release: &'x Item<'a>) -> &'x Item<'a> {
    match other {
        Item::Num(_) => zero,
        Item::Qual(..) => release,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn c(org: &str, module: &str, rev: &str) -> Option<Coords> {
        Coords::new(org, module, rev)
    }

    #[test]
    fn maven2_paths() {
        assert_eq!(
            parse("maven-2-default", "org/ep/lib/1.0/lib-1.0.jar"),
            c("org.ep", "lib", "1.0")
        );
        assert_eq!(
            parse(
                "sbt-default",
                "org/ep/lib_2.13/1.0/lib_2.13-1.0-sources.jar"
            ),
            c("org.ep", "lib_2.13", "1.0")
        );
        assert_eq!(
            parse(
                "maven-2-default",
                "/o/m/1.0-SNAPSHOT/m-1.0-20260101.120000-1.jar"
            ),
            c("o", "m", "1.0-SNAPSHOT")
        );
        assert_eq!(parse("maven-2-default", "o/m/1.0/maven-metadata.xml"), None);
        assert_eq!(parse("maven-2-default", "o/m/1.0/other-1.0.jar"), None);
        assert_eq!(parse("maven-2-default", "o/m/1.0/m-2.0.jar"), None);
        assert_eq!(parse("maven-2-default", "m/1.0/m-1.0.jar"), None);
    }

    #[test]
    fn maven1_paths() {
        assert_eq!(
            parse("maven-1-default", "org.ep/jars/my-lib-1.2-beta.jar"),
            c("org.ep", "my-lib", "1.2-beta")
        );
        assert_eq!(parse("maven-1-default", "org.ep/jar/lib-1.0.jar"), None);
        assert_eq!(parse("maven-1-default", "org.ep/jars/lib.jar"), None);
    }

    #[test]
    fn ivy_paths() {
        let want = c("org.ep", "mod", "1.2");
        assert_eq!(
            parse("ivy-default", "org.ep/mod/1.2/ivys/ivy-1.2.xml"),
            want
        );
        assert_eq!(
            parse("ivy-default", "org.ep/mod/1.2/jars/mod-1.2.jar"),
            want
        );
        assert_eq!(
            parse("ivy-default", "org.ep/mod/1.2/jars/mod-src-1.2.jar"),
            want
        );
        // Gradle's ivy-publish default pattern.
        assert_eq!(parse("ivy-default", "org.ep/mod/1.2/ivy-1.2.xml"), want);
        assert_eq!(parse("ivy-default", "org.ep/mod/1.2/mod-1.2.jar"), want);
        assert_eq!(parse("ivy-default", "org.ep/mod/1.2/jars/other.jar"), None);
        assert_eq!(parse("ivy-default", "org.ep/mod/1.2/jar/mod-1.2.jar"), None);
        assert_eq!(parse("ivy-default", "org.ep/mod/ivy-1.2.xml"), None);
    }

    #[test]
    fn sbt_ivy_paths() {
        let want = c("org.ep", "plug", "1.0");
        let p = "org.ep/plug/scala_2.12/sbt_1.0/1.0";
        assert_eq!(parse("sbt-ivy-default", &format!("{p}/ivys/ivy.xml")), want);
        assert_eq!(
            parse("sbt-ivy-default", &format!("{p}/jars/plug.jar")),
            want
        );
        assert_eq!(
            parse(
                "sbt-ivy-default",
                "org.ep/plug/scala_2.12/1.0/jars/plug.jar"
            ),
            want
        );
        assert_eq!(
            parse("sbt-ivy-default", "org.ep/plug/1.0/ivys/ivy.xml"),
            want
        );
        assert_eq!(
            parse("sbt-ivy-default", "org.ep/plug/x/y/1.0/jars/plug.jar"),
            None
        );
        assert_eq!(
            parse("sbt-ivy-default", "org.ep/plug/1.0/jars/other.jar"),
            None
        );
        assert_eq!(parse("npm-default", "a/b/c/d/e"), None);
    }

    #[test]
    fn version_order() {
        let mut v = vec![
            "1.10",
            "1.2",
            "1.0",
            "1.0-SNAPSHOT",
            "1.0-rc1",
            "1.0.1",
            "1.0-alpha",
            "1.0-sp1",
        ];
        v.sort_by(|a, b| compare_versions(a, b));
        assert_eq!(
            v,
            [
                "1.0-alpha",
                "1.0-rc1",
                "1.0-SNAPSHOT",
                "1.0",
                "1.0-sp1",
                "1.0.1",
                "1.2",
                "1.10"
            ]
        );
        assert_eq!(compare_versions("1.0", "1.0.0"), Ordering::Less);
        assert_eq!(compare_versions("2", "10"), Ordering::Less);
        assert_eq!(compare_versions("1.0-xyz", "1.0"), Ordering::Greater);
        assert_eq!(compare_versions("1.0", "1.0"), Ordering::Equal);
    }
}
