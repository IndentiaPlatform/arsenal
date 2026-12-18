use std::io::Write;

use super::*;

/// A tarball of `files`, compressed by `kind`.
fn tarball(kind: Kind, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        b.append_data(&mut h, name, *data).unwrap();
    }
    let raw = b.into_inner().unwrap();
    match kind {
        Kind::Tar => raw,
        Kind::TarGz => {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(&raw).unwrap();
            e.finish().unwrap()
        }
        Kind::TarXz => {
            let mut e = xz2::write::XzEncoder::new(Vec::new(), 1);
            e.write_all(&raw).unwrap();
            e.finish().unwrap()
        }
        Kind::TarBz2 => {
            let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
            e.write_all(&raw).unwrap();
            e.finish().unwrap()
        }
        Kind::TarZst => zstd::stream::encode_all(&raw[..], 1).unwrap(),
        Kind::TarLzma | Kind::Zip => unreachable!(),
    }
}

fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        w.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

const MIT: &[u8] = b"Permission is hereby granted, free of charge, to any person. \
    Sample code is released under CC0.";

fn lodash() -> Vec<u8> {
    tarball(
        Kind::TarGz,
        &[
            (
                "package/package.json",
                br#"{"name":"lodash","version":"4.17.15","license":"MIT"}"#,
            ),
            ("package/LICENSE", MIT),
            ("package/lodash.js", b"module.exports = {}"),
        ],
    )
}

#[test]
fn kinds_follow_the_file_name() {
    assert_eq!(kind_of("a.zip"), Some(Kind::Zip));
    assert_eq!(kind_of("A.AAR"), Some(Kind::Zip));
    assert_eq!(kind_of("a.tar"), Some(Kind::Tar));
    assert_eq!(kind_of("a.tar.gz"), Some(Kind::TarGz));
    assert_eq!(kind_of("a.tgz"), Some(Kind::TarGz));
    assert_eq!(kind_of("a.tar.bz2"), Some(Kind::TarBz2));
    assert_eq!(kind_of("a.tar.xz"), Some(Kind::TarXz));
    assert_eq!(kind_of("a.tar.lzma"), Some(Kind::TarLzma));
    assert_eq!(kind_of("a.tar.zst"), Some(Kind::TarZst));
    for n in ["a.7z", "a.rar", "a.iso", "a.gz", "a.jar", "a.txt"] {
        assert_eq!(kind_of(n), None, "{n}");
    }
}

#[test]
fn an_npm_tarball_in_a_zip_and_a_tar_xz_is_found_with_its_licences() {
    let tgz = lodash();
    let files: [(&str, &[u8]); 2] = [("lodash-4.17.15.tgz", &tgz), ("README", b"x")];
    for (name, bytes) in [
        ("bundle.zip", zipped(&files)),
        ("bundle.tar.xz", tarball(Kind::TarXz, &files)),
    ] {
        let found = inventory(name, &bytes);
        assert_eq!(found.len(), 1, "{name}");
        let n = &found[0];
        assert_eq!(n.path, "lodash-4.17.15.tgz");
        assert_eq!(n.pkg_type, "npm");
        assert_eq!((n.name.as_str(), n.version.as_str()), ("lodash", "4.17.15"));
        assert_eq!(n.id.scheme, "npm://lodash:4.17.15");
        assert_eq!(n.id.purl, "pkg:npm/lodash@4.17.15");
        assert_eq!(n.licenses, vec!["MIT", "CC0-1.0"]);
    }
}

#[test]
fn archives_are_opened_recursively_with_the_path_through_them() {
    let inner = zipped(&[("lib/lodash-4.17.15.tgz", &lodash())]);
    let outer = tarball(Kind::TarGz, &[("./deep/inner.zip", &inner)]);
    let found = inventory("outer.tar.gz", &outer);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "deep/inner.zip/lib/lodash-4.17.15.tgz");
    for kind in [Kind::Tar, Kind::TarBz2, Kind::TarZst] {
        let name = match kind {
            Kind::Tar => "o.tar",
            Kind::TarBz2 => "o.tar.bz2",
            _ => "o.tar.zst",
        };
        let found = inventory(name, &tarball(kind, &[("in.zip", &inner)]));
        assert_eq!(found[0].path, "in.zip/lib/lodash-4.17.15.tgz", "{name}");
    }
}

#[test]
fn the_walk_stops_at_the_depth_limit() {
    let mut bytes = zipped(&[("lodash-4.17.15.tgz", &lodash())]);
    for _ in 0..MAX_DEPTH {
        bytes = zipped(&[("n.zip", &bytes)]);
    }
    assert!(inventory("top.zip", &bytes).is_empty());
    let mut bytes = zipped(&[("lodash-4.17.15.tgz", &lodash())]);
    for _ in 0..MAX_DEPTH - 1 {
        bytes = zipped(&[("n.zip", &bytes)]);
    }
    assert_eq!(inventory("top.zip", &bytes).len(), 1);
}

#[test]
fn a_tarball_that_is_no_npm_package_is_walked_as_an_archive() {
    let inner = tarball(Kind::TarGz, &[("x/lodash-4.17.15.tgz", &lodash())]);
    let found = inventory("b.zip", &zipped(&[("other.tar.gz", &inner)]));
    assert_eq!(found[0].path, "other.tar.gz/x/lodash-4.17.15.tgz");
}

#[test]
fn scoped_npm_packages_keep_their_scope() {
    let tgz = tarball(
        Kind::TarGz,
        &[(
            "package/package.json",
            br#"{"name":"@types/node","version":"1.0.0","licenses":[{"type":"MIT"}]}"#,
        )],
    );
    let found = inventory("b.zip", &zipped(&[("n.tgz", &tgz)]));
    assert_eq!(found[0].id.scheme, "npm://@types/node:1.0.0");
    assert_eq!(found[0].name, "@types/node");
    assert_eq!(found[0].licenses, vec!["MIT"]);
}

#[test]
fn wheels_and_jars_are_recognised() {
    let whl = zipped(&[(
        "urllib3-1.24.1.dist-info/METADATA",
        b"Metadata-Version: 2.1\nName: urllib3\nVersion: 1.24.1\nLicense: MIT\n\nbody",
    )]);
    let jar = zipped(&[
        (
            "META-INF/maven/commons-collections/commons-collections/pom.properties",
            b"#c\nversion=3.2.1\ngroupId=commons-collections\nartifactId=commons-collections\n",
        ),
        (
            "META-INF/maven/commons-collections/commons-collections/pom.xml",
            b"<project><licenses><license><name>The Apache Software License, Version 2.0</name></license></licenses></project>",
        ),
    ]);
    let found = inventory(
        "b.tar",
        &tarball(
            Kind::Tar,
            &[
                ("urllib3-1.24.1-py2.py3-none-any.whl", &whl),
                ("cc.jar", &jar),
            ],
        ),
    );
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].pkg_type, "pypi");
    assert_eq!(found[0].id.scheme, "pypi://urllib3:1.24.1");
    assert_eq!(found[0].licenses, vec!["MIT"]);
    assert_eq!(found[1].pkg_type, "maven");
    assert_eq!(found[1].name, "commons-collections:commons-collections");
    assert_eq!(
        found[1].id.scheme,
        "gav://commons-collections:commons-collections:3.2.1"
    );
    assert_eq!(found[1].licenses, vec!["Apache-2.0"]);
}

#[test]
fn unknown_or_broken_input_yields_nothing() {
    assert!(inventory("a.txt", b"hello").is_empty());
    assert!(inventory("a.zip", b"not a zip").is_empty());
    assert!(inventory("a.tar.xz", b"not xz").is_empty());
    let jar = zipped(&[("Main.class", b"\xca\xfe")]);
    assert!(inventory("a.zip", &zipped(&[("a.jar", &jar)])).is_empty());
}

#[test]
fn the_budget_refuses_oversized_entries() {
    let mut b = Budget {
        bytes: 10,
        entries: 2,
    };
    assert!(b.take(6));
    assert!(!b.take(6));
    assert!(b.take(4));
    assert!(!b.take(0));
    let mut b = Budget {
        bytes: u64::MAX,
        entries: 1,
    };
    assert!(!b.take(MAX_ENTRY + 1));
}
