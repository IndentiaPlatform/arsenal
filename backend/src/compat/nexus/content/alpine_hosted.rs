//! Alpine repositories under `/repository/<r>/` as Nexus serves them (N7.6,
//! REQ-NEXUS-FMT-B-035, 036, 074..077).
//!
//! - `PUT <dir>/<pkg>.apk` (hosted) stores the package with its `APKINDEX`
//!   entry read from `.PKGINFO` (write policy applies) → `200`.
//! - `<dir>/APKINDEX.tar.gz` (`application/gzip`) is rendered from the rows of
//!   that directory. With `alpineSigning.keypair` it is two gzip streams: a
//!   `.SIGN.RSA.<key>.rsa.pub` RSA-SHA1 signature over the second stream, then
//!   the index tar; without it one unsigned gzip tar.
//! - `DELETE <dir>/<pkg>.apk` → `204`/`404`.
//! - A proxy serves upstream packages through the proxy cache and the
//!   upstream index re-signed with its own key; a group merges its members'
//!   indexes in member order (first entry per package and version wins),
//!   signs them with its own key and serves a package from the first member
//!   that has it. A key that is not a usable RSA key makes the index `503`.

use std::io::Read;

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

use super::nuget_hosted::{store_bytes, StoredFile};
use super::r_hosted::{
    bytes_answer, gzip_of, hosted_file, like_escape, members_of, proxy_bytes, proxy_file,
};

const FORMAT: &str = "alpine";
const GZIP: &str = "application/gzip";
const INDEX: &str = "APKINDEX.tar.gz";
/// The largest package an upload reads.
const MAX_PACKAGE: usize = 1 << 30;
/// The largest `.PKGINFO` / `APKINDEX` member read.
const MAX_METADATA: u64 = 256 << 20;
/// How deep groups of groups are followed.
const MAX_DEPTH: usize = 8;
/// `.PKGINFO` keys and the `APKINDEX` letter they become, in index order.
const FIELDS: [(&str, char); 15] = [
    ("pkgname", 'P'),
    ("pkgver", 'V'),
    ("arch", 'A'),
    ("size", 'I'),
    ("pkgdesc", 'T'),
    ("url", 'U'),
    ("license", 'L'),
    ("origin", 'o'),
    ("maintainer", 'm'),
    ("builddate", 't'),
    ("commit", 'c'),
    ("provider_priority", 'k'),
    ("depend", 'D'),
    ("provides", 'p'),
    ("install_if", 'i'),
];

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a crate::compat::nexus::auth::NexusPrincipal,
}

/// An alpine path below the repository (no leading `/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApkPath {
    /// `<dir>/APKINDEX.tar.gz`.
    Index { dir: String },
    /// `<dir>/<file>.apk`.
    Package { path: String },
    /// Anything else.
    Other,
}

/// Parses `path` (decoded).
pub fn parse(path: &str) -> ApkPath {
    let trimmed = path.trim_start_matches('/');
    let (dir, file) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
    if file == INDEX {
        ApkPath::Index {
            dir: dir.to_string(),
        }
    } else if file.len() > 4 && file.ends_with(".apk") {
        ApkPath::Package {
            path: trimmed.to_string(),
        }
    } else {
        ApkPath::Other
    }
}

/// The `APKINDEX` entry (without the trailing blank line) of a `.PKGINFO`
/// text for a package file of `size` bytes.
pub fn index_entry(pkginfo: &str, size: usize) -> String {
    let mut values: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in pkginfo.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match values.iter_mut().find(|(key, _)| *key == k) {
            Some((_, vs)) => vs.push(v),
            None => values.push((k, vec![v])),
        }
    }
    let mut out = String::new();
    for (key, letter) in FIELDS {
        if let Some((_, vs)) = values.iter().find(|(k, _)| *k == key) {
            out.push_str(&format!("{letter}:{}\n", vs.join(" ")));
        }
        if key == "arch" {
            out.push_str(&format!("S:{size}\n"));
        }
    }
    out
}

/// The entries of an `APKINDEX` text.
pub fn entries(text: &str) -> Vec<String> {
    text.split("\n\n")
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(|e| format!("{e}\n"))
        .collect()
}

fn field<'a>(entry: &'a str, letter: &str) -> Option<&'a str> {
    entry.lines().find_map(|l| l.strip_prefix(letter))
}

/// Merges member indexes: the first entry per package and version wins.
pub fn merge(docs: &[String]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = String::new();
    for doc in docs {
        for e in entries(doc) {
            if seen.insert((
                field(&e, "P:").map(str::to_string),
                field(&e, "V:").map(str::to_string),
            )) {
                out.push_str(&e);
                out.push('\n');
            }
        }
    }
    out
}

/// The first tar member named `name` across every gzip stream of `data`.
pub fn member(data: &[u8], name: &str) -> Option<Vec<u8>> {
    let gz = flate2::read::MultiGzDecoder::new(data).take(MAX_METADATA.saturating_mul(4));
    let mut archive = tar::Archive::new(gz);
    archive.set_ignore_zeros(true);
    for entry in archive.entries().ok()? {
        let mut entry = entry.ok()?;
        let path = entry.path().ok()?.to_string_lossy().into_owned();
        if path.trim_start_matches("./") == name {
            let mut out = Vec::new();
            entry
                .by_ref()
                .take(MAX_METADATA)
                .read_to_end(&mut out)
                .ok()?;
            return Some(out);
        }
    }
    None
}

/// One tar member (header and padded data), without an end-of-archive marker.
fn tar_member(name: &str, data: &[u8]) -> Vec<u8> {
    let mut h = tar::Header::new_ustar();
    let _ = h.set_path(name);
    h.set_size(data.len() as u64);
    h.set_mode(0o644);
    h.set_mtime(chrono::Utc::now().timestamp().max(0) as u64);
    h.set_cksum();
    let mut out = h.as_bytes().to_vec();
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
    out
}

/// The unsigned index stream: a gzip tar holding `APKINDEX`.
pub fn index_stream(text: &str) -> Vec<u8> {
    let mut tar = tar_member("APKINDEX", text.as_bytes());
    tar.extend_from_slice(&[0u8; 1024]);
    gzip_of(&tar)
}

/// The RSA private key of a PEM text (PKCS#8 or PKCS#1).
pub fn rsa_key(pem: &str) -> Option<rsa::RsaPrivateKey> {
    use rsa::pkcs1::DecodeRsaPrivateKey;
    use rsa::pkcs8::DecodePrivateKey;
    let pem = pem.trim();
    rsa::RsaPrivateKey::from_pkcs8_pem(pem)
        .or_else(|_| rsa::RsaPrivateKey::from_pkcs1_pem(pem).map_err(|_| ()))
        .ok()
}

/// `APKINDEX.tar.gz` of `text`: signed by `key` named `key_name`, unsigned
/// without a key.
pub fn index_file(text: &str, key: Option<&rsa::RsaPrivateKey>, key_name: &str) -> Option<Vec<u8>> {
    use sha1::{Digest, Sha1};
    let data = index_stream(text);
    let Some(key) = key else {
        return Some(data);
    };
    let digest = Sha1::digest(&data);
    let sig = key.sign(rsa::Pkcs1v15Sign::new::<Sha1>(), &digest).ok()?;
    let mut out = gzip_of(&tar_member(&format!(".SIGN.RSA.{key_name}.rsa.pub"), &sig));
    out.extend_from_slice(&data);
    Some(out)
}

// ---------------------------------------------------------------- answers ----

fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp
}

fn not_found() -> Response {
    NexusError::html(StatusCode::NOT_FOUND).into_response()
}

fn unavailable() -> Response {
    NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response()
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// Answers every alpine request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Response {
    let head = *method == Method::HEAD;
    match (method.clone(), ctx.repo.kind, parse(path)) {
        (Method::PUT, NexusType::Hosted, ApkPath::Package { path }) => {
            upload(ctx, &path, request).await
        }
        (Method::PUT, NexusType::Hosted, _) => NexusError::plain(
            StatusCode::BAD_REQUEST,
            "Only .apk packages can be uploaded",
        )
        .into_response(),
        (Method::DELETE, NexusType::Hosted, ApkPath::Package { path }) => delete(ctx, &path).await,
        (Method::GET | Method::HEAD, _, ApkPath::Index { dir }) => {
            index(ctx.state, ctx.repo, &dir, head).await
        }
        (Method::GET | Method::HEAD, _, ApkPath::Package { path }) => {
            match package(ctx.state, ctx.repo, &path, head, 0).await {
                Ok(Some(resp)) => resp,
                Ok(None) => not_found(),
                Err(resp) => resp,
            }
        }
        _ => not_found(),
    }
}

// ----------------------------------------------------------------- hosted ----

async fn upload(ctx: &Ctx<'_>, path: &str, request: Request) -> Response {
    let Some(user) = ctx.principal.user() else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let user_id = user.user_id;
    #[allow(clippy::disallowed_methods)]
    let body: Bytes = match axum::body::to_bytes(request.into_body(), MAX_PACKAGE).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let existed = match row(&ctx.state.db, ctx.repo.repo.id, path).await {
        Ok(r) => r.is_some(),
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        FORMAT,
        &ctx.repo.repo.key,
        path,
        existed,
    ) {
        return refusal;
    }
    let scan = body.clone();
    let pkginfo = tokio::task::spawn_blocking(move || member(&scan, ".PKGINFO"))
        .await
        .ok()
        .flatten()
        .and_then(|b| String::from_utf8(b).ok());
    let file = path.rsplit('/').next().unwrap_or(path);
    let entry = index_entry(pkginfo.as_deref().unwrap_or(""), body.len());
    let name = field(&entry, "P:")
        .map(str::to_string)
        .unwrap_or_else(|| file.trim_end_matches(".apk").to_string());
    let version = field(&entry, "V:").unwrap_or("").to_string();
    let stored = StoredFile {
        path,
        name: &name,
        version: Some(&version),
        content_type: GZIP,
    };
    let id = match store_bytes(ctx.state, ctx.repo, FORMAT, user_id, &stored, body).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let metadata = json!({"dir": dir, "entry": entry});
    let saved = arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'alpine', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(id)
    .bind(&metadata)
    .execute(&ctx.state.db)
    .await;
    match saved {
        Ok(_) => empty(StatusCode::OK),
        Err(e) => db_error(e),
    }
}

async fn delete(ctx: &Ctx<'_>, path: &str) -> Response {
    let Some(user) = ctx.principal.user().cloned().map(NexusUser) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let id = match row(&ctx.state.db, ctx.repo.repo.id, path).await {
        Ok(Some(id)) => id,
        Ok(None) => return not_found(),
        Err(e) => return db_error(e),
    };
    if let Err(resp) = super::assets::delete_rows(ctx.state, ctx.repo, &user, &[id]).await {
        return resp;
    }
    empty(StatusCode::NO_CONTENT)
}

async fn row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<Uuid>> {
    arsenal_store::query_scalar(
        "SELECT id FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
}

/// The `APKINDEX` text of the hosted directory `dir`, `None` without packages.
async fn hosted_index(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    dir: &str,
) -> arsenal_store::Result<Option<String>> {
    let rows: Vec<Option<Value>> = arsenal_store::query_scalar(
        "SELECT am.metadata \
         FROM artifacts a LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false \
           AND a.path LIKE $2 ESCAPE '\\' AND position('/' in substr(a.path, $3)) = 0 \
         ORDER BY a.path",
    )
    .bind(repository_id)
    .bind(format!("{}%.apk", dir_prefix(dir)))
    .bind(dir_prefix(dir).len() as i32 + 1)
    .fetch_all(db)
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut out = String::new();
    for m in rows.iter().flatten() {
        if let Some(e) = m.get("entry").and_then(Value::as_str) {
            out.push_str(e);
            out.push('\n');
        }
    }
    Ok(Some(out))
}

/// The escaped `LIKE` prefix of the files directly in `dir`.
fn dir_prefix(dir: &str) -> String {
    if dir.is_empty() {
        String::new()
    } else {
        format!("{}/", like_escape(dir))
    }
}

// ------------------------------------------------------------- every type ----

/// The `APKINDEX` text of `dir` on `repo`, `None` when it has none.
fn index_text<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    dir: &'a str,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<String>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_index(&state.db, repo.repo.id, dir)
                .await
                .map_err(db_error),
            NexusType::Proxy => {
                let path = if dir.is_empty() {
                    INDEX.to_string()
                } else {
                    format!("{dir}/{INDEX}")
                };
                let Some(bytes) = proxy_bytes(state, repo, &path).await? else {
                    return Ok(None);
                };
                Ok(
                    tokio::task::spawn_blocking(move || member(&bytes, "APKINDEX"))
                        .await
                        .ok()
                        .flatten()
                        .and_then(|b| String::from_utf8(b).ok()),
                )
            }
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut docs = Vec::new();
                for m in members_of(state, repo, FORMAT).await {
                    if let Ok(Some(d)) = index_text(state, &m, dir, depth + 1).await {
                        docs.push(d);
                    }
                }
                Ok((!docs.is_empty()).then(|| merge(&docs)))
            }
        }
    })
}

/// `APKINDEX.tar.gz` of `dir`, signed with the repository's key when it has one.
async fn index(state: &SharedState, repo: &Resolved, dir: &str, head: bool) -> Response {
    let key = match repo.block_str("alpineSigning", "keypair") {
        Some(pem) if !pem.trim().is_empty() => match rsa_key(&pem) {
            Some(k) => Some(k),
            None => return unavailable(),
        },
        _ => None,
    };
    let text = match index_text(state, repo, dir, 0).await {
        Ok(Some(t)) => t,
        Ok(None) => return not_found(),
        Err(resp) => return resp,
    };
    let name = repo.repo.key.clone();
    let built = tokio::task::spawn_blocking(move || index_file(&text, key.as_ref(), &name))
        .await
        .ok()
        .flatten();
    match built {
        Some(body) => bytes_answer(StatusCode::OK, body, GZIP, head),
        None => unavailable(),
    }
}

/// The package file at `path` on `repo`, `None` when it has none.
fn package<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    path: &'a str,
    head: bool,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<Response>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_file(state, repo, path, GZIP, head).await,
            NexusType::Proxy => proxy_file(state, repo, path, GZIP, head).await,
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for m in members_of(state, repo, FORMAT).await {
                    if let Ok(Some(resp)) = package(state, &m, path, head, depth + 1).await {
                        return Ok(Some(resp));
                    }
                }
                Ok(None)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PKGINFO: &str = "# generated\npkgname = fbapk\npkgver = 1.0-r0\npkgdesc = ep probe\narch = x86_64\nsize = 10\nlicense = MIT\norigin = fbapk\ndepend = so:libc.musl\ndepend = busybox\n";

    fn apk(pkginfo: &str) -> Vec<u8> {
        let mut tar = tar_member(".PKGINFO", pkginfo.as_bytes());
        tar.extend_from_slice(&[0u8; 1024]);
        gzip_of(&tar)
    }

    #[test]
    fn paths_are_parsed() {
        assert_eq!(
            parse("/v3/main/x86_64/APKINDEX.tar.gz"),
            ApkPath::Index {
                dir: "v3/main/x86_64".into()
            }
        );
        assert_eq!(parse("APKINDEX.tar.gz"), ApkPath::Index { dir: "".into() });
        assert_eq!(
            parse("/v3/main/x86_64/a-1.0-r0.apk"),
            ApkPath::Package {
                path: "v3/main/x86_64/a-1.0-r0.apk".into()
            }
        );
        assert_eq!(parse("/v3/.apk"), ApkPath::Other);
        assert_eq!(parse("/v3/x.txt"), ApkPath::Other);
    }

    #[test]
    fn pkginfo_becomes_an_index_entry() {
        assert_eq!(
            index_entry(PKGINFO, 123),
            "P:fbapk\nV:1.0-r0\nA:x86_64\nS:123\nI:10\nT:ep probe\nL:MIT\no:fbapk\nD:so:libc.musl busybox\n"
        );
    }

    #[test]
    fn pkginfo_is_read_from_the_package() {
        let body = apk(PKGINFO);
        let got = member(&body, ".PKGINFO").unwrap();
        assert_eq!(String::from_utf8(got).unwrap(), PKGINFO);
        assert_eq!(member(b"junk", ".PKGINFO"), None);
        assert_eq!(member(&body, "APKINDEX"), None);
    }

    #[test]
    fn merge_keeps_the_first_entry_per_version() {
        let a = "P:x\nV:1\nL:A\n\n".to_string();
        let b = "P:x\nV:1\nL:B\n\nP:y\nV:2\n\n".to_string();
        assert_eq!(merge(&[a, b]), "P:x\nV:1\nL:A\n\nP:y\nV:2\n\n");
        assert_eq!(entries("\n\n"), Vec::<String>::new());
    }

    #[test]
    fn unsigned_index_is_one_tar_stream() {
        let f = index_file("P:x\nV:1\n\n", None, "r").unwrap();
        assert_eq!(member(&f, "APKINDEX").unwrap(), b"P:x\nV:1\n\n");
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(&f[..]));
        let names: Vec<String> = tar
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["APKINDEX".to_string()]);
    }

    #[test]
    fn signed_index_carries_a_verifiable_signature() {
        use rsa::pkcs8::EncodePrivateKey;
        use sha1::{Digest, Sha1};
        let mut rng = rand08::thread_rng();
        let key = rsa::RsaPrivateKey::new(&mut rng, 1024).unwrap();
        let pem = key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap();
        let key = rsa_key(&pem).unwrap();
        let f = index_file("P:x\nV:1\n\n", Some(&key), "repo").unwrap();
        // first stream: the signature member; the rest: the signed index stream
        let mut z = flate2::bufread::GzDecoder::new(&f[..]);
        let mut first = Vec::new();
        z.read_to_end(&mut first).unwrap();
        let rest = z.into_inner();
        let mut h = [0u8; 512];
        h.copy_from_slice(&first[..512]);
        let header = tar::Header::from_byte_slice(&h);
        assert_eq!(
            header.path().unwrap().to_string_lossy(),
            ".SIGN.RSA.repo.rsa.pub"
        );
        let size = header.size().unwrap() as usize;
        let sig = &first[512..512 + size];
        assert_eq!(first.len() % 512, 0);
        rsa::RsaPublicKey::from(&key)
            .verify(rsa::Pkcs1v15Sign::new::<Sha1>(), &Sha1::digest(rest), sig)
            .unwrap();
        assert_eq!(member(&f, "APKINDEX").unwrap(), b"P:x\nV:1\n\n");
    }

    #[test]
    fn unusable_keys_are_refused() {
        assert!(rsa_key("not a key").is_none());
        assert!(rsa_key(
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\nx\n-----END PGP PRIVATE KEY BLOCK-----"
        )
        .is_none());
        assert_eq!(dir_prefix(""), "");
        assert_eq!(dir_prefix("v3/a_b"), "v3/a\\_b/");
    }
}
