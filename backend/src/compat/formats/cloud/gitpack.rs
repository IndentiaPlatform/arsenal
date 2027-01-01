//! A minimal read-only git repository over smart HTTP (plan C11): one
//! commit whose tree is a set of files, served as the `info/refs`
//! advertisement and a `git-upload-pack` answer carrying the whole pack.
//!
//! Everything is deterministic (fixed author and time), so the commit id of
//! a file set is stable and can be listed before anyone clones it. The
//! protocol is v0 without side-band: the client sends its `want` (and, for a
//! shallow clone, `deepen`), the answer is the shallow section when asked
//! for, `NAK` and the raw pack.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use sha1::{Digest, Sha1};

/// Git object types as packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Commit = 1,
    Tree = 2,
    Blob = 3,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Commit => "commit",
            Kind::Tree => "tree",
            Kind::Blob => "blob",
        }
    }
}

/// One loose object: its id and its body (without the `<type> <len>\0`
/// header).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub id: [u8; 20],
    pub kind: Kind,
    pub body: Vec<u8>,
}

impl Object {
    pub fn new(kind: Kind, body: Vec<u8>) -> Self {
        let mut h = Sha1::new();
        h.update(format!("{} {}\0", kind.name(), body.len()).as_bytes());
        h.update(&body);
        Self {
            id: h.finalize().into(),
            kind,
            body,
        }
    }

    pub fn hex(&self) -> String {
        hex::encode(self.id)
    }
}

/// A file of the tree: repository-relative path, executable bit, content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub executable: bool,
    pub data: Vec<u8>,
}

#[derive(Default)]
struct Dir {
    files: BTreeMap<String, (bool, [u8; 20])>,
    dirs: BTreeMap<String, Dir>,
}

impl Dir {
    fn insert(&mut self, parts: &[&str], executable: bool, id: [u8; 20]) {
        match parts {
            [] => {}
            [name] => {
                self.files.insert(name.to_string(), (executable, id));
            }
            [dir, rest @ ..] => self
                .dirs
                .entry(dir.to_string())
                .or_default()
                .insert(rest, executable, id),
        }
    }

    /// Write this tree (and its subtrees) into `out`; returns its id.
    fn write(&self, out: &mut Vec<Object>) -> [u8; 20] {
        // git orders entries by name, a tree's name compared as `name/`.
        let mut entries: Vec<(String, &'static str, [u8; 20])> = Vec::new();
        for (name, (exec, id)) in &self.files {
            let mode = if *exec { "100755" } else { "100644" };
            entries.push((name.clone(), mode, *id));
        }
        for (name, dir) in &self.dirs {
            entries.push((format!("{name}/"), "40000", dir.write(out)));
        }
        entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let mut body = Vec::new();
        for (name, mode, id) in entries {
            body.extend_from_slice(mode.as_bytes());
            body.push(b' ');
            body.extend_from_slice(name.trim_end_matches('/').as_bytes());
            body.push(0);
            body.extend_from_slice(&id);
        }
        let tree = Object::new(Kind::Tree, body);
        let id = tree.id;
        out.push(tree);
        id
    }
}

/// The objects of a one-commit repository holding `files`; the commit comes
/// first.
pub fn repository(files: &[File], message: &str) -> Vec<Object> {
    let mut blobs = Vec::with_capacity(files.len());
    let mut root = Dir::default();
    for f in files {
        let parts: Vec<&str> = f.path.split('/').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let blob = Object::new(Kind::Blob, f.data.clone());
        root.insert(&parts, f.executable, blob.id);
        blobs.push(blob);
    }
    let mut trees = Vec::new();
    let tree = root.write(&mut trees);
    let ident = "Arsenal <noreply@artifact-keeper.local> 0 +0000";
    let commit = Object::new(
        Kind::Commit,
        format!(
            "tree {}\nauthor {ident}\ncommitter {ident}\n\n{message}\n",
            hex::encode(tree)
        )
        .into_bytes(),
    );
    let mut out = vec![commit];
    out.extend(trees);
    // identical files share one blob
    blobs.sort_by_key(|b| b.id);
    blobs.dedup_by_key(|b| b.id);
    out.extend(blobs);
    out
}

/// One pkt-line.
pub fn pkt(line: &[u8]) -> Vec<u8> {
    let mut out = format!("{:04x}", line.len() + 4).into_bytes();
    out.extend_from_slice(line);
    out
}

/// The flush packet.
pub const FLUSH: &[u8] = b"0000";

/// The smart-HTTP `info/refs?service=git-upload-pack` body for a repository
/// whose `HEAD` (and `refs/heads/main`) is `commit`.
pub fn advertisement(commit: &str) -> Vec<u8> {
    let mut out = pkt(b"# service=git-upload-pack\n");
    out.extend_from_slice(FLUSH);
    let caps = "shallow no-progress symref=HEAD:refs/heads/main agent=artifact-keeper";
    out.extend(pkt(format!("{commit} HEAD\0{caps}\n").as_bytes()));
    out.extend(pkt(format!("{commit} refs/heads/main\n").as_bytes()));
    out.extend_from_slice(FLUSH);
    out
}

/// What an upload-pack request asks for.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Wants {
    pub wants: Vec<String>,
    pub deepen: bool,
    /// The client is done negotiating: the answer carries the pack.
    pub done: bool,
}

/// Parse the pkt-lines of an upload-pack request.
pub fn parse_request(body: &[u8]) -> Option<Wants> {
    let mut out = Wants::default();
    let mut rest = body;
    while rest.len() >= 4 {
        let len = usize::from_str_radix(std::str::from_utf8(&rest[..4]).ok()?, 16).ok()?;
        if len == 0 || len == 1 || len == 2 {
            rest = &rest[4..];
            continue;
        }
        if len < 4 || len > rest.len() {
            return None;
        }
        let line = String::from_utf8_lossy(&rest[4..len]);
        let line = line.trim_end_matches('\n');
        if let Some(w) = line.strip_prefix("want ") {
            out.wants
                .push(w.split([' ', '\0']).next().unwrap_or_default().to_string());
        } else if line.starts_with("deepen") {
            out.deepen = true;
        } else if line == "done" {
            out.done = true;
        }
        rest = &rest[len..];
    }
    Some(out)
}

/// A packfile (version 2) of `objects`.
pub fn pack(objects: &[Object]) -> Vec<u8> {
    let mut out = b"PACK".to_vec();
    out.extend_from_slice(&2u32.to_be_bytes());
    out.extend_from_slice(&(objects.len() as u32).to_be_bytes());
    for o in objects {
        let mut size = o.body.len();
        let mut byte = ((o.kind as u8) << 4) | (size & 0x0f) as u8;
        size >>= 4;
        while size > 0 {
            out.push(byte | 0x80);
            byte = (size & 0x7f) as u8;
            size >>= 7;
        }
        out.push(byte);
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = z.write_all(&o.body);
        out.extend(z.finish().unwrap_or_default());
    }
    let digest: [u8; 20] = Sha1::digest(&out).into();
    out.extend_from_slice(&digest);
    out
}

/// The upload-pack answer for `wants` on the repository `objects` (commit
/// first); `None` when a want names another commit. A stateless shallow
/// fetch takes two rounds: the first (no `done`) is answered with the
/// shallow list alone, the second with the shallow list, `NAK` and the pack.
pub fn upload_pack(wants: &Wants, objects: &[Object]) -> Option<Vec<u8>> {
    let head = objects.first()?.hex();
    if wants.wants.is_empty() || wants.wants.iter().any(|w| *w != head) {
        return None;
    }
    let mut out = Vec::new();
    if wants.deepen {
        out.extend(pkt(format!("shallow {head}\n").as_bytes()));
        out.extend_from_slice(FLUSH);
        if !wants.done {
            return Some(out);
        }
    }
    out.extend(pkt(b"NAK\n"));
    if wants.done {
        out.extend(pack(objects));
    }
    Some(out)
}

/// The files of a zip below `root` (a `"<dir>/"` prefix or `""`), at most
/// `max` bytes in all.
pub fn zip_files(bytes: &[u8], root: &str, max: u64) -> Result<Vec<File>, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("Invalid ZIP archive: {e}"))?;
    let mut budget = max;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        let Some(path) = name.strip_prefix(root).filter(|p| !p.is_empty()) else {
            continue;
        };
        if path.split('/').any(|s| s == ".." || s == ".git") || path.starts_with('/') {
            continue;
        }
        let path = path.to_string();
        let executable = entry.unix_mode().is_some_and(|m| m & 0o111 != 0);
        if entry.size() > budget {
            return Err(format!("ZIP archive expands to more than {max} bytes"));
        }
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry
            .take(budget + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        budget = budget
            .checked_sub(data.len() as u64)
            .ok_or_else(|| format!("ZIP archive expands to more than {max} bytes"))?;
        out.push(File {
            path,
            executable,
            data,
        });
    }
    Ok(out)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn file(p: &str, d: &str) -> File {
        File {
            path: p.into(),
            executable: false,
            data: d.as_bytes().to_vec(),
        }
    }

    #[test]
    fn blob_ids_match_git() {
        // `printf 'hello\n' | git hash-object --stdin`
        assert_eq!(
            Object::new(Kind::Blob, b"hello\n".to_vec()).hex(),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
        // the empty tree
        let objects = repository(&[], "m");
        assert_eq!(objects[1].hex(), "4b825dc642cb6eb9a060e54bf8d69288fbee4904");
    }

    #[test]
    fn trees_nest_and_sort_like_git() {
        let objects = repository(
            &[file("b.txt", "b"), file("a/x", "x"), file("a.txt", "a")],
            "m",
        );
        assert_eq!(objects[0].kind, Kind::Commit);
        let root = objects.iter().rev().find(|o| o.kind == Kind::Tree).unwrap();
        let names: Vec<&[u8]> = root
            .body
            .split(|b| *b == 0)
            .map(|chunk| chunk.rsplit(|b| *b == b' ').next().unwrap())
            .collect();
        // "a.txt" sorts before the tree "a/" ('.' < '/')
        assert_eq!(names[0], b"a.txt");
        assert_eq!(objects.iter().filter(|o| o.kind == Kind::Tree).count(), 2);
        // deterministic
        assert_eq!(
            repository(
                &[file("a/x", "x"), file("a.txt", "a"), file("b.txt", "b")],
                "m"
            )[0],
            objects[0]
        );
        assert_ne!(repository(&[file("a", "a")], "m")[0], objects[0]);
    }

    #[test]
    fn advertisement_and_request() {
        let sha = "0123456789012345678901234567890123456789";
        let adv = String::from_utf8(advertisement(sha)).unwrap();
        assert!(adv.starts_with("001e# service=git-upload-pack\n0000"));
        assert!(adv.contains(&format!("{sha} HEAD\0")));
        assert!(adv.ends_with("refs/heads/main\n0000"));

        let mut body = pkt(format!("want {sha} no-progress\n").as_bytes());
        body.extend(pkt(b"deepen 1\n"));
        body.extend_from_slice(FLUSH);
        body.extend(pkt(b"done\n"));
        let w = parse_request(&body).unwrap();
        assert_eq!(w.wants, vec![sha.to_string()]);
        assert!(w.deepen && w.done);
        let first_round = parse_request(&body[..body.len() - 9]).unwrap();
        assert!(first_round.deepen && !first_round.done);
        assert_eq!(parse_request(b"zzzz"), None);
        assert_eq!(parse_request(b"0fff"), None);
    }

    #[test]
    fn pack_and_upload_pack() {
        let objects = repository(&[file("big", &"x".repeat(5000))], "m");
        let p = pack(&objects);
        assert!(p.starts_with(b"PACK\0\0\0\x02\0\0\0\x03"));
        let (body, trailer) = p.split_at(p.len() - 20);
        assert_eq!(trailer, Sha1::digest(body).as_slice());

        let head = objects[0].hex();
        let mut shallow = Wants {
            wants: vec![head.clone()],
            deepen: true,
            done: false,
        };
        let list = format!("0035shallow {head}\n0000");
        assert_eq!(upload_pack(&shallow, &objects).unwrap(), list.as_bytes());
        shallow.done = true;
        let answer = upload_pack(&shallow, &objects).unwrap();
        assert!(answer.starts_with(format!("{list}0008NAK\nPACK").as_bytes()));
        let mut plain = Wants {
            wants: vec![head],
            deepen: false,
            done: true,
        };
        assert!(upload_pack(&plain, &objects)
            .unwrap()
            .starts_with(b"0008NAK\nPACK"));
        plain.done = false;
        assert_eq!(upload_pack(&plain, &objects).unwrap(), b"0008NAK\n");
        assert_eq!(upload_pack(&Wants::default(), &objects), None);
        let other = Wants {
            wants: vec!["f".repeat(40)],
            deepen: false,
            done: true,
        };
        assert_eq!(upload_pack(&other, &objects), None);
    }

    #[test]
    fn zip_files_strip_the_root() {
        let zip = crate::compat::formats::cloud::skills::tests::zip_of(&[
            ("p/.claude-plugin/plugin.json", "{}"),
            ("p/README.md", "r"),
            ("p/../evil", "e"),
        ]);
        let files = zip_files(&zip, "p/", 1 << 20).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec![".claude-plugin/plugin.json", "README.md"]);
        assert!(zip_files(&zip, "p/", 2).is_err());
        assert!(zip_files(b"nope", "", 10).is_err());
    }
}
