//! NuGet symbol files as Nexus publishes them (N6.6, REQ-NEXUS-FMT-A-086):
//! the pure half.
//!
//! A symbol package (`.snupkg`, a `SymbolsPackage`, or a legacy
//! `.symbols.nupkg`) carries `.pdb` files. Each portable PDB is published at
//! `symbols/<pdb>/<guid><age>/<pdb>` (lower case, age `1`), the symbol server
//! key of the PDB id. A lookup takes the key case-insensitively and accepts
//! the portable-PDB form `<guid>FFFFFFFF` as well.

use std::io::Read;

/// The largest `.pdb` taken from a symbol package.
const MAX_PDB: u64 = 256 << 20;
/// The most `.pdb` files taken from one symbol package.
const MAX_PDBS: usize = 1024;

/// The 32 hex digits of a portable PDB's id (the GUID in its text form,
/// lower case), `None` when `bytes` is no portable PDB.
pub fn portable_pdb_guid(bytes: &[u8]) -> Option<String> {
    let u16_at = |o: usize| -> Option<u16> {
        Some(u16::from_le_bytes(bytes.get(o..o + 2)?.try_into().ok()?))
    };
    let u32_at = |o: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(o..o + 4)?.try_into().ok()?))
    };
    if bytes.get(0..4)? != b"BSJB" {
        return None;
    }
    let version_len = u32_at(12)? as usize;
    let header = 16usize.checked_add(version_len)?;
    let streams = u16_at(header + 2)?;
    let mut p = header + 4;
    for _ in 0..streams {
        let offset = u32_at(p)? as usize;
        p += 8;
        let name_start = p;
        while *bytes.get(p)? != 0 {
            p += 1;
        }
        let name = &bytes[name_start..p];
        p = (p + 4) & !3;
        if name == b"#Pdb" {
            let id = bytes.get(offset..offset.checked_add(16)?)?;
            let d1 = u32::from_le_bytes(id[0..4].try_into().ok()?);
            let d2 = u16::from_le_bytes(id[4..6].try_into().ok()?);
            let d3 = u16::from_le_bytes(id[6..8].try_into().ok()?);
            return Some(format!(
                "{d1:08x}{d2:04x}{d3:04x}{}",
                hex::encode(&id[8..16])
            ));
        }
    }
    None
}

/// Where a PDB named `file` (any case) with `guid` is published.
pub fn symbol_path(file: &str, guid: &str) -> String {
    let f = file.to_lowercase();
    format!("symbols/{f}/{}1/{f}", guid.to_lowercase())
}

/// The published path a lookup `symbols/<a>/<key>/<b>` asks for, `None`
/// when it is not one (`a` and `b` must name the same file).
pub fn lookup_path(path: &str) -> Option<String> {
    let rest = path.trim_start_matches('/').strip_prefix("symbols/")?;
    let mut segs = rest.split('/');
    let (a, key, b) = (segs.next()?, segs.next()?, segs.next()?);
    if segs.next().is_some() || a.is_empty() || !a.eq_ignore_ascii_case(b) {
        return None;
    }
    let key = key.to_lowercase();
    if key.len() <= 32 || !key.is_char_boundary(32) {
        return None;
    }
    let (guid, _age) = key.split_at(32);
    if !guid.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(symbol_path(a, guid))
}

/// The `(file name, bytes)` of every `.pdb` in the zip `bytes`.
pub fn pdbs_of(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let Ok(mut archive) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else {
        return Vec::new();
    };
    let names: Vec<String> = archive
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .filter(|n| n.to_ascii_lowercase().ends_with(".pdb"))
        .take(MAX_PDBS)
        .collect();
    let mut out = Vec::new();
    for name in names {
        let Ok(file) = archive.by_name(&name) else {
            continue;
        };
        let mut body = Vec::new();
        if file.take(MAX_PDB).read_to_end(&mut body).is_err() {
            continue;
        }
        let base = name.rsplit('/').next().unwrap_or(&name).to_string();
        out.push((base, body));
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A minimal portable PDB metadata root with a `#Pdb` stream.
    fn fake_pdb(guid: [u8; 16]) -> Vec<u8> {
        let version = b"PDB v1.0\0\0\0\0"; // 12 bytes, 4-aligned
        let mut d = Vec::new();
        d.extend_from_slice(b"BSJB");
        d.extend_from_slice(&[1, 0, 1, 0, 0, 0, 0, 0]);
        d.extend_from_slice(&(version.len() as u32).to_le_bytes());
        d.extend_from_slice(version);
        d.extend_from_slice(&[0, 0]); // flags
        d.extend_from_slice(&2u16.to_le_bytes());
        // stream headers: "#~" then "#Pdb"; the #Pdb data follows the headers
        let headers_len = 8 + 4 + 8 + 8;
        let pdb_offset = (d.len() + headers_len) as u32;
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(b"#~\0\0");
        d.extend_from_slice(&pdb_offset.to_le_bytes());
        d.extend_from_slice(&20u32.to_le_bytes());
        d.extend_from_slice(b"#Pdb\0\0\0\0");
        d.extend_from_slice(&guid);
        d.extend_from_slice(&[1, 2, 3, 4]);
        d
    }

    #[test]
    fn the_pdb_id_is_the_guid_text() {
        let g = [
            0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        assert_eq!(
            portable_pdb_guid(&fake_pdb(g)).as_deref(),
            Some("00112233445566778899aabbccddeeff")
        );
        assert_eq!(portable_pdb_guid(b"not-a-real-pdb"), None);
        assert_eq!(portable_pdb_guid(b"BSJB"), None);
    }

    #[test]
    fn lookups_are_case_insensitive_and_take_both_ages() {
        let g = "00112233445566778899aabbccddeeff";
        let want = format!("symbols/epsym.pdb/{g}1/epsym.pdb");
        assert_eq!(symbol_path("EpSym.pdb", g), want);
        assert_eq!(
            lookup_path(&format!("/symbols/epsym.pdb/{g}1/epsym.pdb")),
            Some(want.clone())
        );
        let upper = g.to_uppercase();
        assert_eq!(
            lookup_path(&format!("/symbols/EpSym.pdb/{upper}1/EpSym.pdb")),
            Some(want.clone())
        );
        assert_eq!(
            lookup_path(&format!("/symbols/EpSym.pdb/{g}FFFFFFFF/EpSym.pdb")),
            Some(want)
        );
        assert_eq!(lookup_path(&format!("/symbols/a.pdb/{g}1/b.pdb")), None);
        assert_eq!(lookup_path("/symbols/a.pdb/0011/a.pdb"), None);
        assert_eq!(lookup_path("/symbols/index.json"), None);
    }

    #[test]
    fn pdbs_are_taken_from_the_zip() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("lib/net8.0/A.pdb", o).unwrap();
            z.write_all(b"pdb").unwrap();
            z.start_file("lib/net8.0/readme.txt", o).unwrap();
            z.write_all(b"x").unwrap();
            z.finish().unwrap();
        }
        let got = pdbs_of(buf.get_ref());
        assert_eq!(got, vec![("A.pdb".to_string(), b"pdb".to_vec())]);
        assert!(pdbs_of(b"no zip").is_empty());
    }
}
