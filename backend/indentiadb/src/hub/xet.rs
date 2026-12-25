//! Xet upload token and CAS surfaces (write path). Whole LFS objects remain the
//! canonical stored bytes; xorbs are kept as the upload cache and shards are
//! validated and reassembled into SHA-256 addressed LFS objects.
use super::store::{load, save};
use super::{now, optional_auth, persist_bytes, require_read_meta, require_write_meta};
use crate::db::{unavailable, ApiResult, Db};
use crate::models::storage;
use crate::{json, Code, Extension, Identity, Json, Router, State, Value};
use axum::body::{Body, Bytes};
use axum::extract::{OriginalUri, Path, Query};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use tokio::io::AsyncWriteExt;

type HmacSha256 = Hmac<Sha256>;
const XORBS: &str = "hubXetXorbs";
const FILES: &str = "hubXetFiles";

pub(super) fn router() -> Router<Db> {
    Router::new().route("/api/hub/xet/tokens", get(list_tokens))
}

pub(crate) fn secret() -> Vec<u8> {
    std::env::var("ARSENAL_HUB_SECRET")
        .or_else(|_| std::env::var("JWT_SECRET"))
        .or_else(|_| std::env::var("INDENTIADB_TOKEN"))
        .unwrap_or_else(|_| "arsenal-hub".into())
        .into_bytes()
}

pub(crate) fn sign_token(claims: &Value) -> String {
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let mut mac = HmacSha256::new_from_slice(&secret()).expect("hmac key");
    mac.update(payload.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    format!("{payload}.{sig}")
}

pub(crate) fn verify_token(token: &str) -> Option<Value> {
    let (payload, sig) = token.split_once('.')?;
    let mut mac = HmacSha256::new_from_slice(&secret()).ok()?;
    mac.update(payload.as_bytes());
    let expected = hex::encode(mac.finalize().into_bytes());
    if sig != expected {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    if claims["exp"].as_i64().unwrap_or(0) <= chrono::Utc::now().timestamp() {
        return None;
    }
    Some(claims)
}

fn public_url(headers: &HeaderMap) -> String {
    std::env::var("ARSENAL_PUBLIC_URL")
        .or_else(|_| std::env::var("ARSENAL_MODEL_PUBLIC_URL"))
        .ok()
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .unwrap_or_else(|| {
            let host = headers
                .get("host")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("localhost:8080");
            let proto = headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .filter(|s| *s == "http" || *s == "https")
                .unwrap_or("http");
            format!("{proto}://{host}")
        })
        .trim_end_matches('/')
        .to_string()
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
        })
}

pub(super) async fn write_token(
    State(db): State<Db>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    Path((ns, name, rev)): Path<(String, String, String)>,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Response> {
    let rtype = if uri.path().starts_with("/api/datasets/") {
        "dataset"
    } else {
        "model"
    };
    let user = optional_auth(&db, &headers)
        .await?
        .ok_or(Code::UNAUTHORIZED)?;
    let create_pr = q.get("create_pr").is_some_and(|v| v == "1" || v == "true");
    if create_pr {
        let _ = require_read_meta(&db, Some(&user), rtype, &ns, &name).await?;
    } else {
        let _ = require_write_meta(&db, &user, rtype, &ns, &name).await?;
    }
    let exp = chrono::Utc::now().timestamp() + 3600;
    let cas_url = format!("{}/xet-cas", public_url(&headers));
    let claims = json!({
        "sub": user.name,
        "repo_type": rtype, "ns": ns, "name": name,
        "scope": "write", "exp": exp, "rev": if rev == "None" { "main" } else { &rev },
    });
    let token = sign_token(&claims);
    let body = json!({"accessToken": token, "exp": exp, "casUrl": cas_url});
    let mut res = Json(body).into_response();
    if let Ok(v) = cas_url.parse() {
        res.headers_mut().insert("x-xet-cas-url", v);
    }
    if let Ok(v) = token.parse() {
        res.headers_mut().insert("x-xet-access-token", v);
    }
    if let Ok(v) = exp.to_string().parse() {
        res.headers_mut().insert("x-xet-token-expiration", v);
    }
    Ok(res)
}

pub(super) async fn read_token() -> Response {
    super::hf_error(
        Code::NOT_FOUND,
        "XetReadNotSupported",
        "Xet downloads are not supported",
    )
}

fn require_xet(headers: &HeaderMap) -> ApiResult<Value> {
    let token = bearer(headers).ok_or(Code::UNAUTHORIZED)?;
    let claims = verify_token(token).ok_or(Code::UNAUTHORIZED)?;
    if claims["scope"] != "write" {
        return Err(Code::FORBIDDEN);
    }
    Ok(claims)
}

pub(super) async fn chunks(Path((_prefix, _hash)): Path<(String, String)>) -> Response {
    Code::NOT_FOUND.into_response()
}

// ------------------------------------------------------------ xorb format

const DATA_KEY: [u8; 32] = [
    102, 151, 245, 119, 91, 149, 80, 222, 49, 53, 203, 172, 165, 151, 24, 28, 157, 228, 33, 16,
    155, 235, 43, 88, 180, 208, 176, 75, 147, 173, 242, 41,
];
const INTERNAL_NODE_KEY: [u8; 32] = [
    1, 126, 197, 199, 165, 71, 41, 150, 253, 148, 102, 102, 180, 138, 2, 230, 93, 221, 83, 111, 55,
    199, 109, 210, 248, 99, 82, 230, 74, 83, 113, 63,
];
const VERIFICATION_KEY: [u8; 32] = [
    127, 24, 87, 214, 206, 86, 237, 102, 18, 127, 249, 19, 231, 165, 195, 243, 164, 205, 38, 213,
    181, 219, 73, 230, 65, 36, 152, 127, 40, 251, 148, 195,
];
const MAX_XORB_BYTES: usize = 64 * 1024 * 1024;
const MAX_CHUNK: usize = 128 * 1024;
const MAX_CHUNKS: usize = 8192;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ChunkMeta {
    /// Compressed payload offset inside the stored xorb body.
    off: usize,
    comp_len: usize,
    raw_len: usize,
    scheme: u8,
    /// Raw BLAKE3 chunk hash (hex of 32 raw bytes).
    hash: String,
}

fn api_hex(raw: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for i in 0..4 {
        let mut g = [0u8; 8];
        g.copy_from_slice(&raw[i * 8..i * 8 + 8]);
        out.push_str(&format!("{:016x}", u64::from_le_bytes(g)));
    }
    out
}

fn merkle_next_cut(nodes: &[([u8; 32], u64)]) -> usize {
    let len = nodes.len();
    if len <= 2 {
        return len;
    }
    let end = len.min(9);
    for (i, node) in nodes.iter().enumerate().take(end).skip(2) {
        let mut g = [0u8; 8];
        g.copy_from_slice(&node.0[24..32]);
        if u64::from_le_bytes(g) % 4 == 0 {
            return i + 1;
        }
    }
    end
}

fn merkle_root(nodes_in: &[([u8; 32], u64)]) -> [u8; 32] {
    if nodes_in.is_empty() {
        return [0u8; 32];
    }
    let mut nodes: Vec<([u8; 32], u64)> = nodes_in.to_vec();
    while nodes.len() > 1 {
        let mut out = Vec::new();
        let mut i = 0;
        while i < nodes.len() {
            let cut = merkle_next_cut(&nodes[i..]);
            let group = &nodes[i..i + cut];
            let mut buf = String::new();
            for (h, size) in group {
                buf.push_str(&api_hex(h));
                buf.push_str(" : ");
                buf.push_str(&size.to_string());
                buf.push('\n');
            }
            let hash = blake3::keyed_hash(&INTERNAL_NODE_KEY, buf.as_bytes());
            let sum = group.iter().map(|(_, s)| *s).sum();
            out.push((*hash.as_bytes(), sum));
            i += cut;
        }
        nodes = out;
    }
    nodes[0].0
}

fn decompress_chunk(scheme: u8, payload: &[u8], raw_len: usize) -> Result<Vec<u8>, ()> {
    let out = match scheme {
        0 => {
            if payload.len() != raw_len {
                return Err(());
            }
            payload.to_vec()
        }
        1 => lz4_decompress(payload, raw_len)?,
        2 => {
            let grouped = lz4_decompress(payload, raw_len)?;
            let n = grouped.len();
            let s = n / 4;
            let r = n % 4;
            let lens = [
                s + usize::from(r > 0),
                s + usize::from(r > 1),
                s + usize::from(r > 2),
                s,
            ];
            if lens.iter().sum::<usize>() != n {
                return Err(());
            }
            let mut offsets = [0usize; 4];
            let mut acc = 0;
            for k in 0..4 {
                offsets[k] = acc;
                acc += lens[k];
            }
            let mut out = vec![0u8; n];
            for i in 0..s {
                for k in 0..4 {
                    out[4 * i + k] = grouped[offsets[k] + i];
                }
            }
            for k in 0..r {
                out[4 * s + k] = grouped[offsets[k] + s];
            }
            out
        }
        _ => return Err(()),
    };
    if out.len() != raw_len {
        return Err(());
    }
    Ok(out)
}

fn lz4_decompress(payload: &[u8], raw_len: usize) -> Result<Vec<u8>, ()> {
    use std::io::Read;
    let mut decoder = lz4_flex::frame::FrameDecoder::new(payload);
    let mut out = Vec::with_capacity(raw_len.min(MAX_CHUNK));
    let mut buf = [0u8; 8192];
    loop {
        let n = decoder.read(&mut buf).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        if out.len() + n > raw_len {
            return Err(());
        }
        out.extend_from_slice(&buf[..n]);
    }
    if out.len() != raw_len {
        return Err(());
    }
    Ok(out)
}

fn u24le(b: &[u8]) -> usize {
    b[0] as usize | (b[1] as usize) << 8 | (b[2] as usize) << 16
}

type ChunkNode = ([u8; 32], u64);
type ParsedXorb = (Vec<ChunkMeta>, Vec<ChunkNode>);

/// Parse and verify a serialized xorb body, returning its chunk index and
/// `(raw_hash, raw_len)` list.
fn parse_xorb(body: &[u8]) -> Result<ParsedXorb, ()> {
    if body.is_empty() || body.len() > MAX_XORB_BYTES {
        return Err(());
    }
    let mut pos = 0usize;
    let mut chunks = Vec::new();
    let mut nodes = Vec::new();
    while pos < body.len() {
        if body.len() - pos >= 8 && &body[pos..pos + 8] == b"XETBLOB" {
            // Optional footer: accepted and ignored.
            break;
        }
        if body.len() - pos < 8 {
            return Err(());
        }
        if chunks.len() >= MAX_CHUNKS {
            return Err(());
        }
        let h = &body[pos..pos + 8];
        if h[0] != 0 {
            return Err(());
        }
        let comp_len = u24le(&h[1..4]);
        let scheme = h[4];
        let raw_len = u24le(&h[5..8]);
        if comp_len > 2 * MAX_CHUNK || raw_len > MAX_CHUNK || !matches!(scheme, 0..=2) {
            return Err(());
        }
        let off = pos + 8;
        if off + comp_len > body.len() {
            return Err(());
        }
        let payload = &body[off..off + comp_len];
        let raw = decompress_chunk(scheme, payload, raw_len)?;
        let hash = *blake3::keyed_hash(&DATA_KEY, &raw).as_bytes();
        nodes.push((hash, raw_len as u64));
        chunks.push(ChunkMeta {
            off,
            comp_len,
            raw_len,
            scheme,
            hash: hex::encode(hash),
        });
        pos = off + comp_len;
    }
    if chunks.is_empty() {
        return Err(());
    }
    Ok((chunks, nodes))
}

async fn load_xorb_record(db: &Db, hash: &str) -> ApiResult<Option<(String, Value)>> {
    load(db, XORBS, hash).await
}

async fn xorb_chunks(rec: &Value) -> Result<Vec<ChunkMeta>, ()> {
    let chunks: Vec<ChunkMeta> = serde_json::from_value(rec["chunks"].clone()).map_err(|_| ())?;
    Ok(chunks)
}

pub(super) async fn xorb(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((_prefix, hash)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    match xorb_inner(&db, &headers, &hash, &body).await {
        Ok(v) => Json(v).into_response(),
        Err(c) => super::hf_error(c, "XET_ERROR", "Xorb upload rejected"),
    }
}

async fn xorb_inner(db: &Db, headers: &HeaderMap, hash: &str, body: &[u8]) -> ApiResult<Value> {
    let _ = require_xet(headers)?;
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(Code::BAD_REQUEST);
    }
    if body.len() > MAX_XORB_BYTES {
        return Err(Code::PAYLOAD_TOO_LARGE);
    }
    let (chunks, nodes) = parse_xorb(body).map_err(|_| Code::BAD_REQUEST)?;
    let root = api_hex(&merkle_root(&nodes));
    if root != hash {
        return Err(Code::BAD_REQUEST);
    }
    if load_xorb_record(db, hash).await?.is_some() {
        return Ok(json!({"was_inserted": false}));
    }
    let stored_sha = persist_bytes(db, body).await?;
    let rec = json!({
        "repository": "xet", "path": hash, "sha256": stored_sha,
        "hash": hash, "size": body.len(), "chunks": chunks, "created": now()
    });
    save(db, XORBS, hash, &rec).await?;
    Ok(json!({"was_inserted": true}))
}

// ------------------------------------------------------------- shard format

const SHARD_TAG_HEAD: &[u8; 15] = b"HFRepoMetaData\0";
const SHARD_TAG_TAIL: [u8; 17] = [
    85, 105, 103, 69, 106, 123, 129, 87, 131, 165, 189, 217, 92, 205, 209, 74, 169,
];

#[derive(Clone, Debug)]
struct Term {
    xorb_raw: [u8; 32],
    unpacked: u32,
    start: u32,
    end: u32,
}

#[derive(Clone, Debug)]
struct FileBlock {
    file_hash: [u8; 32],
    flags: u32,
    entries: Vec<Term>,
    range_hashes: Vec<[u8; 32]>,
    sha256_raw: Option<[u8; 32]>,
}

#[derive(Clone, Debug)]
struct CasBlock {
    xorb_raw: [u8; 32],
    entries: Vec<([u8; 32], u32, u32)>, // chunk hash raw, cumulative start, length
}

fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}
fn read_u64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}
fn raw32(b: &[u8], off: usize) -> [u8; 32] {
    b[off..off + 32].try_into().unwrap()
}
fn is_bookend(b: &[u8]) -> bool {
    b.len() >= 48 && b[..32].iter().all(|x| *x == 0xFF) && b[32..48].iter().all(|x| *x == 0)
}

fn parse_shard(body: &[u8]) -> Result<(Vec<FileBlock>, Vec<CasBlock>), ()> {
    if body.len() > MAX_XORB_BYTES || body.len() < 48 {
        return Err(());
    }
    if &body[..15] != SHARD_TAG_HEAD || body[15..32] != SHARD_TAG_TAIL {
        return Err(());
    }
    let version = read_u64(body, 32);
    if version != 2 {
        return Err(());
    }
    let footer_size = read_u64(body, 40);
    let mut pos = 48usize;
    let mut files = Vec::new();
    loop {
        if body.len().saturating_sub(pos) < 48 {
            return Err(());
        }
        if is_bookend(&body[pos..pos + 48]) {
            pos += 48;
            break;
        }
        let file_hash = raw32(body, pos);
        let flags = read_u32(body, pos + 32);
        let num_entries = read_u32(body, pos + 36) as usize;
        pos += 48;
        let need = num_entries.checked_mul(48).ok_or(())?;
        if num_entries > body.len() / 48 || body.len().saturating_sub(pos) < need {
            return Err(());
        }
        // Entry layout: xorb_hash[32], cas_flags u32, unpacked u32,
        // chunk_index_start u32, chunk_index_end u32.
        let mut entries = Vec::with_capacity(num_entries);
        for i in 0..num_entries {
            let o = pos + i * 48;
            entries.push(Term {
                xorb_raw: raw32(body, o),
                unpacked: read_u32(body, o + 36),
                start: read_u32(body, o + 40),
                end: read_u32(body, o + 44),
            });
        }
        pos += need;
        let mut range_hashes = Vec::new();
        if flags & 0x8000_0000 != 0 {
            let need = num_entries.checked_mul(48).ok_or(())?;
            if body.len().saturating_sub(pos) < need {
                return Err(());
            }
            for i in 0..num_entries {
                range_hashes.push(raw32(body, pos + i * 48));
            }
            pos += need;
        }
        let mut sha256_raw = None;
        if flags & 0x4000_0000 != 0 {
            if body.len().saturating_sub(pos) < 48 {
                return Err(());
            }
            sha256_raw = Some(raw32(body, pos));
            pos += 48;
        }
        files.push(FileBlock {
            file_hash,
            flags,
            entries,
            range_hashes,
            sha256_raw,
        });
        if files.len() > 100_000 {
            return Err(());
        }
    }
    let mut cas = Vec::new();
    loop {
        if body.len().saturating_sub(pos) < 48 {
            return Err(());
        }
        if is_bookend(&body[pos..pos + 48]) {
            pos += 48;
            break;
        }
        let xorb_raw = raw32(body, pos);
        let num_entries = read_u32(body, pos + 36) as usize;
        pos += 48;
        let need = num_entries.checked_mul(48).ok_or(())?;
        if body.len().saturating_sub(pos) < need {
            return Err(());
        }
        let mut entries = Vec::with_capacity(num_entries);
        for i in 0..num_entries {
            let o = pos + i * 48;
            entries.push((
                raw32(body, o),
                read_u32(body, o + 32),
                read_u32(body, o + 36),
            ));
        }
        pos += need;
        cas.push(CasBlock { xorb_raw, entries });
        if cas.len() > 100_000 {
            return Err(());
        }
    }
    let remaining = body.len() - pos;
    if footer_size > 0 {
        if remaining < footer_size as usize || remaining > (footer_size as usize).saturating_add(0)
        {
            return Err(());
        }
    } else if remaining != 0 {
        return Err(());
    }
    Ok((files, cas))
}

async fn load_xorb_for_term(
    db: &Db,
    cache: &mut HashMap<String, (Vec<u8>, Vec<ChunkMeta>)>,
    xorb_raw: &[u8; 32],
) -> ApiResult<(String, Vec<u8>, Vec<ChunkMeta>)> {
    let key = api_hex(xorb_raw);
    if let Some((bytes, chunks)) = cache.get(&key) {
        return Ok((key, bytes.clone(), chunks.clone()));
    }
    let (_, rec) = load_xorb_record(db, &key).await?.ok_or(Code::BAD_REQUEST)?;
    let chunks = xorb_chunks(&rec).await.map_err(|_| Code::BAD_REQUEST)?;
    let stored_sha = rec["sha256"].as_str().ok_or(Code::BAD_REQUEST)?;
    let size = rec["size"].as_u64().ok_or(Code::BAD_REQUEST)?;
    use tokio::io::AsyncReadExt;
    let mut file = storage::checked(db, stored_sha, size).await?;
    let mut bytes = Vec::with_capacity(size as usize);
    file.read_to_end(&mut bytes).await.map_err(unavailable)?;
    cache.insert(key.clone(), (bytes.clone(), chunks.clone()));
    Ok((key, bytes, chunks))
}

async fn shard_inner(db: &Db, headers: &HeaderMap, body: &[u8]) -> ApiResult<Value> {
    let claims = require_xet(headers)?;
    let (files, cas) = parse_shard(body).map_err(|_| Code::BAD_REQUEST)?;
    let ns = claims["ns"].as_str().unwrap_or("");
    let name = claims["name"].as_str().unwrap_or("");
    let rtype = claims["repo_type"].as_str().unwrap_or("model");
    let repo = if ns.is_empty() && name.is_empty() {
        "xet".to_string()
    } else {
        format!("{rtype}:{ns}/{name}")
    };
    let mut cache: HashMap<String, (Vec<u8>, Vec<ChunkMeta>)> = HashMap::new();
    for file in &files {
        if file.flags & 0x8000_0000 == 0 || file.range_hashes.len() != file.entries.len() {
            return Err(Code::BAD_REQUEST);
        }
        let sha_raw = file.sha256_raw.ok_or(Code::BAD_REQUEST)?;
        let sha_hex = api_hex(&sha_raw);
        let mut all_nodes: Vec<([u8; 32], u64)> = Vec::new();
        for (i, term) in file.entries.iter().enumerate() {
            let (_, _, chunks) = load_xorb_for_term(db, &mut cache, &term.xorb_raw).await?;
            let start = term.start as usize;
            let end = term.end as usize;
            if start >= end || end > chunks.len() {
                return Err(Code::BAD_REQUEST);
            }
            let sum: u64 = chunks[start..end].iter().map(|c| c.raw_len as u64).sum();
            if sum != term.unpacked as u64 {
                return Err(Code::BAD_REQUEST);
            }
            let mut vh = blake3::Hasher::new_keyed(&VERIFICATION_KEY);
            for c in &chunks[start..end] {
                let raw = hex::decode(&c.hash).map_err(|_| Code::BAD_REQUEST)?;
                if raw.len() != 32 {
                    return Err(Code::BAD_REQUEST);
                }
                vh.update(&raw);
                all_nodes.push((raw.try_into().unwrap(), c.raw_len as u64));
            }
            if *vh.finalize().as_bytes() != file.range_hashes[i] {
                return Err(Code::BAD_REQUEST);
            }
        }
        let root = merkle_root(&all_nodes);
        let fh = blake3::keyed_hash(&[0u8; 32], &root);
        if *fh.as_bytes() != file.file_hash {
            return Err(Code::BAD_REQUEST);
        }
        // Reassemble, streaming into a temp file and hashing SHA-256.
        let temp = tempfile::NamedTempFile::new_in(&db.root).map_err(unavailable)?;
        let mut out = tokio::fs::File::from_std(temp.reopen().map_err(unavailable)?);
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        for term in &file.entries {
            let (_, bytes, chunks) = load_xorb_for_term(db, &mut cache, &term.xorb_raw).await?;
            for c in &chunks[term.start as usize..term.end as usize] {
                let payload = &bytes[c.off..c.off + c.comp_len];
                let raw = decompress_chunk(c.scheme, payload, c.raw_len)
                    .map_err(|_| Code::BAD_REQUEST)?;
                hasher.update(&raw);
                out.write_all(&raw).await.map_err(unavailable)?;
                total += raw.len() as u64;
            }
        }
        out.flush().await.map_err(unavailable)?;
        out.sync_all().await.map_err(unavailable)?;
        drop(out);
        let actual = hex::encode(hasher.finalize());
        if actual != sha_hex {
            return Err(Code::BAD_REQUEST);
        }
        storage::persist(db, temp, &sha_hex).await?;
        if let Some(sub) = claims["sub"].as_str() {
            if let Ok(Some(rec)) = db.read("accounts", sub).await {
                if let Ok(user) = crate::identity(sub, &rec) {
                    let _ = super::record_lfs_uploader(db, &sha_hex, &user).await;
                }
            }
        }
        let xet_hash = api_hex(&file.file_hash);
        let _ = save(
            db,
            FILES,
            &format!("{xet_hash}/{sha_hex}"),
            &json!({
                "repository": repo, "path": actual, "sha256": actual,
                "xet_hash": xet_hash, "size": total, "actor": claims["sub"],
                "created": now()
            }),
        )
        .await;
    }
    // Validate CAS info blocks against the stored xorbs.
    for block in &cas {
        let key = api_hex(&block.xorb_raw);
        let (_, rec) = load_xorb_record(db, &key).await?.ok_or(Code::BAD_REQUEST)?;
        let chunks = xorb_chunks(&rec).await.map_err(|_| Code::BAD_REQUEST)?;
        if chunks.len() != block.entries.len() {
            return Err(Code::BAD_REQUEST);
        }
        let mut cumulative = 0u32;
        for (i, (raw_hash, start, len)) in block.entries.iter().enumerate() {
            let stored_raw = hex::decode(&chunks[i].hash).map_err(|_| Code::BAD_REQUEST)?;
            if stored_raw.len() != 32
                || stored_raw.as_slice() != raw_hash.as_slice()
                || chunks[i].raw_len as u32 != *len
                || cumulative != *start
            {
                return Err(Code::BAD_REQUEST);
            }
            cumulative = cumulative.saturating_add(*len);
        }
    }
    Ok(json!({"result": 1, "files": files.len()}))
}

pub(super) async fn shards(State(db): State<Db>, headers: HeaderMap, body: Bytes) -> Response {
    match shard_inner(&db, &headers, &body).await {
        Ok(v) => Json(json!({"result": v["result"].as_u64().unwrap_or(1)})).into_response(),
        Err(c) => super::hf_error(c, "XET_ERROR", "Shard upload rejected"),
    }
}

pub(super) async fn shards_v2(State(db): State<Db>, headers: HeaderMap, body: Bytes) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    tokio::spawn(async move {
        let _ = tx
            .send(Ok(Bytes::from(
                "{\"type\":\"validating\",\"verified\":0,\"total\":0}\n",
            )))
            .await;
        let _ = tx
            .send(Ok(Bytes::from(
                "{\"type\":\"committing\",\"stage\":\"uploading\"}\n",
            )))
            .await;
        let outcome = shard_inner(&db, &headers, &body).await;
        let line = match outcome {
            Ok(_) => "{\"type\":\"result\",\"result\":1}\n".to_string(),
            Err(c) => format!(
                "{}\n",
                json!({"type":"error","message": format!("Shard rejected ({})", c.as_u16()), "retryable": c.is_server_error()})
            ),
        };
        let _ = tx.send(Ok(Bytes::from(line))).await;
    });
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/x-ndjson")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| Code::SERVICE_UNAVAILABLE.into_response())
}

async fn list_tokens(Extension(user): Extension<Identity>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"tokens": [], "user": user.name})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_chunk(version: u8, scheme: u8, raw: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut h = vec![version, 0, 0, 0, scheme, 0, 0, 0];
        let comp = payload.len();
        h[1] = (comp & 0xFF) as u8;
        h[2] = ((comp >> 8) & 0xFF) as u8;
        h[3] = ((comp >> 16) & 0xFF) as u8;
        let n = raw.len();
        h[5] = (n & 0xFF) as u8;
        h[6] = ((n >> 8) & 0xFF) as u8;
        h[7] = ((n >> 16) & 0xFF) as u8;
        let mut out = h;
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn api_hex_reverses_each_u64_group() {
        let mut raw = [0u8; 32];
        raw[0] = 0x01;
        assert!(api_hex(&raw).starts_with("0000000000000001"));
    }

    #[test]
    fn parses_uncompressed_xorb_and_rejects_corruption() {
        let raw = b"hello xet chunk";
        let body = encode_chunk(0, 0, raw, raw);
        let (chunks, nodes) = parse_xorb(&body).expect("valid xorb");
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].raw_len, raw.len());
        assert_eq!(nodes.len(), 1);
        assert_eq!(merkle_root(&nodes), nodes[0].0);
        let mut bad = body.clone();
        bad[0] = 1;
        assert!(parse_xorb(&bad).is_err());
    }

    fn raw_from_api_hex(hex_str: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, group) in hex_str.as_bytes().chunks(16).enumerate() {
            let s = std::str::from_utf8(group).unwrap();
            let v = u64::from_str_radix(s, 16).unwrap();
            out[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        out
    }

    #[test]
    fn parses_a_minimal_valid_shard() {
        let raw1 = b"hello xet";
        let raw2 = b"second chunk";
        let mut body = Vec::new();
        body.extend_from_slice(&encode_chunk(0, 0, raw1, raw1));
        body.extend_from_slice(&encode_chunk(0, 0, raw2, raw2));
        let (chunks, nodes) = parse_xorb(&body).unwrap();
        let xorb_raw = merkle_root(&nodes);
        let file_hash = *blake3::keyed_hash(&[0u8; 32], &xorb_raw).as_bytes();
        let mut vh = blake3::Hasher::new_keyed(&VERIFICATION_KEY);
        for c in &chunks {
            vh.update(&hex::decode(&c.hash).unwrap());
        }
        let range_hash = *vh.finalize().as_bytes();
        let content = [raw1.as_slice(), raw2.as_slice()].concat();
        let digest = hex::encode(Sha256::digest(&content));
        let sha_raw = raw_from_api_hex(&digest);

        let mut shard = Vec::new();
        shard.extend_from_slice(SHARD_TAG_HEAD);
        shard.extend_from_slice(&SHARD_TAG_TAIL);
        shard.extend_from_slice(&2u64.to_le_bytes());
        shard.extend_from_slice(&0u64.to_le_bytes());
        // file header
        shard.extend_from_slice(&file_hash);
        shard.extend_from_slice(&0xC000_0000u32.to_le_bytes());
        shard.extend_from_slice(&1u32.to_le_bytes());
        shard.extend_from_slice(&[0u8; 8]);
        // one term
        shard.extend_from_slice(&xorb_raw);
        shard.extend_from_slice(&0u32.to_le_bytes());
        shard.extend_from_slice(&((raw1.len() + raw2.len()) as u32).to_le_bytes());
        shard.extend_from_slice(&0u32.to_le_bytes());
        shard.extend_from_slice(&2u32.to_le_bytes());
        // verification entry
        shard.extend_from_slice(&range_hash);
        shard.extend_from_slice(&[0u8; 16]);
        // metadata ext
        shard.extend_from_slice(&sha_raw);
        shard.extend_from_slice(&[0u8; 16]);
        shard.extend_from_slice(&[0xFFu8; 32]);
        shard.extend_from_slice(&[0u8; 16]);
        // cas info block
        shard.extend_from_slice(&xorb_raw);
        shard.extend_from_slice(&0u32.to_le_bytes());
        shard.extend_from_slice(&2u32.to_le_bytes());
        shard.extend_from_slice(&((raw1.len() + raw2.len()) as u32).to_le_bytes());
        shard.extend_from_slice(&0u32.to_le_bytes());
        for (i, c) in chunks.iter().enumerate() {
            let raw_hash: [u8; 32] = hex::decode(&c.hash).unwrap().try_into().unwrap();
            shard.extend_from_slice(&raw_hash);
            let start = if i == 0 { 0 } else { raw1.len() as u32 };
            shard.extend_from_slice(&start.to_le_bytes());
            shard.extend_from_slice(&(c.raw_len as u32).to_le_bytes());
            shard.extend_from_slice(&[0u8; 8]);
        }
        shard.extend_from_slice(&[0xFFu8; 32]);
        shard.extend_from_slice(&[0u8; 16]);

        let (files, cas) = parse_shard(&shard).expect("valid shard");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].file_hash, file_hash);
        assert_eq!(files[0].entries.len(), 1);
        assert_eq!(files[0].entries[0].start, 0);
        assert_eq!(files[0].entries[0].end, 2);
        assert_eq!(files[0].range_hashes[0], range_hash);
        assert_eq!(api_hex(&files[0].sha256_raw.unwrap()), digest);
        assert_eq!(cas.len(), 1);
        assert_eq!(cas[0].entries.len(), 2);
        // Corruption and truncation are rejected.
        assert!(parse_shard(&shard[..shard.len() - 1]).is_err());
        let mut bad = shard.clone();
        bad[0] = b'X';
        assert!(parse_shard(&bad).is_err());
    }

    #[test]
    fn parses_lz4_frame_chunk() {
        use std::io::Write;
        let raw = vec![b'a'; 4096];
        let mut enc = lz4_flex::frame::FrameEncoder::new(Vec::new());
        enc.write_all(&raw).unwrap();
        let compressed = enc.finish().unwrap();
        let body = encode_chunk(0, 1, &raw, &compressed);
        let (chunks, _) = parse_xorb(&body).unwrap();
        assert_eq!(chunks[0].raw_len, raw.len());
        assert_eq!(decompress_chunk(1, &compressed, raw.len()).unwrap(), raw);
    }
}
