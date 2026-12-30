//! Licences named by the licence file of a package (plan task 6.2;
//! REQ-XRAY-DATA-041/085). A package declares one licence in its metadata
//! (lodash: `MIT`), while its `LICENSE` file may grant more (lodash's waives
//! the sample code under CC0). Xray reports both; these pure functions find
//! the extra keys in the file text.

use std::io::Read;

/// The largest licence file read from a package.
pub const FILE_LIMIT: u64 = 256 * 1024;
/// The largest package archive opened for its licence file.
pub const ARCHIVE_LIMIT: i64 = 64 * 1024 * 1024;

/// The licence keys a licence text names, in a fixed order. Only
/// unambiguous markers count: the grant sentence of a licence or its name
/// together with its version.
pub fn text_keys(text: &str) -> Vec<String> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = t.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut add = |k: &str| {
        if !out.iter().any(|o: &String| o == k) {
            out.push(k.to_string());
        }
    };
    if lower.contains("permission is hereby granted, free of charge") {
        add("MIT");
    }
    if lower.contains("apache license") && lower.contains("version 2.0") {
        add("Apache-2.0");
    }
    if lower.contains(
        "permission to use, copy, modify, and/or distribute this software for any purpose",
    ) {
        add("ISC");
    }
    if lower.contains("redistribution and use in source and binary forms") {
        if lower.contains("neither the name") {
            add("BSD-3-Clause");
        } else {
            add("BSD-2-Clause");
        }
    }
    if t.contains("CC0") || lower.contains("creativecommons.org/publicdomain/zero") {
        add("CC0-1.0");
    }
    out
}

/// Whether an archive entry is a top-level licence file of an npm package
/// (`package/LICENSE`, `package/LICENSE.md`, `package/LICENCE.txt`, ...).
pub fn is_license_file(path: &str) -> bool {
    let mut parts = path.trim_start_matches("./").split('/');
    let (Some(_dir), Some(file), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let stem = file
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase()
        .replace(['-', '_'], "");
    matches!(
        stem.as_str(),
        "LICENSE" | "LICENCE" | "COPYING" | "LICENSEMIT"
    )
}

/// The texts of the licence files in an npm tarball (`.tgz`).
pub fn npm_license_texts(tgz: &[u8]) -> Vec<String> {
    let gz = flate2::read::GzDecoder::new(tgz);
    let mut archive = tar::Archive::new(gz);
    let Ok(entries) = archive.entries() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = match entry.path() {
            Ok(p) => p.to_string_lossy().into_owned(),
            Err(_) => continue,
        };
        if !is_license_file(&path) {
            continue;
        }
        let mut buf = Vec::new();
        if entry.take(FILE_LIMIT).read_to_end(&mut buf).is_ok() {
            out.push(String::from_utf8_lossy(&buf).into_owned());
        }
    }
    out
}

/// `declared` followed by the keys the licence files add.
pub fn merge(declared: Vec<String>, texts: &[String]) -> Vec<String> {
    let mut out = declared;
    for k in texts.iter().flat_map(|t| text_keys(t)) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(&k)) {
            out.push(k);
        }
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const LODASH: &str = "Copyright OpenJS Foundation and other contributors\n\n\
        Permission is hereby granted, free of charge, to any person obtaining\na copy of this software\n\
        ====\n\nCopyright and related rights for sample code are waived via CC0. Sample\n\
        code is defined as all source code displayed within the prose of the\ndocumentation.\n\n\
        CC0: http://creativecommons.org/publicdomain/zero/1.0/\n";

    #[test]
    fn lodash_license_names_mit_and_cc0() {
        assert_eq!(text_keys(LODASH), vec!["MIT", "CC0-1.0"]);
    }

    #[test]
    fn other_texts() {
        assert_eq!(
            text_keys("Apache License\n Version 2.0, January 2004"),
            vec!["Apache-2.0"]
        );
        assert_eq!(
            text_keys("Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee"),
            vec!["ISC"]
        );
        assert_eq!(
            text_keys("Redistribution and use in source and binary forms ... Neither the name"),
            vec!["BSD-3-Clause"]
        );
        assert_eq!(
            text_keys("Redistribution and use in source and binary forms"),
            vec!["BSD-2-Clause"]
        );
        assert!(text_keys("all rights reserved").is_empty());
        // "cc0" in lower case is not a marker (e.g. inside a hash)
        assert!(text_keys("abcc0de").is_empty());
    }

    #[test]
    fn licence_files_are_top_level() {
        assert!(is_license_file("package/LICENSE"));
        assert!(is_license_file("package/LICENSE.md"));
        assert!(is_license_file("./package/licence.txt"));
        assert!(is_license_file("package/COPYING"));
        assert!(is_license_file("package/LICENSE-MIT"));
        assert!(!is_license_file("package/lib/LICENSE"));
        assert!(!is_license_file("LICENSE"));
        assert!(!is_license_file("package/README.md"));
    }

    #[test]
    fn merge_keeps_declared_first() {
        let m = merge(vec!["MIT".into()], &[LODASH.to_string()]);
        assert_eq!(m, vec!["MIT", "CC0-1.0"]);
        assert_eq!(merge(vec![], &[]), Vec::<String>::new());
    }

    #[test]
    fn tarball_texts() {
        let mut tar_bytes = Vec::new();
        {
            let mut b = tar::Builder::new(&mut tar_bytes);
            for (p, body) in [
                ("package/LICENSE", LODASH),
                ("package/index.js", "module.exports = 1;"),
            ] {
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_mode(0o644);
                h.set_cksum();
                b.append_data(&mut h, p, body.as_bytes()).unwrap();
            }
            b.finish().unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &tar_bytes).unwrap();
        let tgz = gz.finish().unwrap();
        let texts = npm_license_texts(&tgz);
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("CC0"));
        assert!(npm_license_texts(b"not a tarball").is_empty());
    }
}
