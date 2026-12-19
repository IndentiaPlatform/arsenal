//! Ollama registry compatibility for GGUF model repositories, plus Ollama
//! public-key registration.
use super::index::{find_snapshots, group_quants};
use super::store::{list, load, remove, save, valid_part};
use super::xet::{sign_token as sign_token_claims, verify_token as verify_token_claims};
use super::{hf_error, persist_bytes};
use crate::db::{digest, sha, ApiResult, Db};
use crate::models::storage;
use crate::{json, Code, Extension, Identity, Json, Router, State, Value};
use axum::body::Body;
use axum::extract::Path;
use axum::extract::Request;
use axum::http::HeaderMap;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

const KEYS: &str = "hubOllamaKeys";
const BLOBS: &str = "hubOllamaBlobs";

pub(super) fn router() -> Router<Db> {
    Router::new().route("/api/hub/ollama/keys", get(keys_for_ui))
}

pub(super) async fn keys(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
) -> ApiResult<Json<Value>> {
    let mut out = Vec::new();
    for (_, k) in list(&db, KEYS).await? {
        if k["user"] == user.name {
            out.push(json!({"id": k["id"], "name": k["name"], "public_key": k["public_key"], "created": k["created"]}));
        }
    }
    Ok(Json(json!({"keys": out})))
}

async fn keys_for_ui(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
) -> ApiResult<Json<Value>> {
    keys(State(db), Extension(user)).await
}

pub(super) async fn key_add(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let raw = body["public_key"]
        .as_str()
        .or_else(|| body["key"].as_str())
        .unwrap_or("");
    let normalized = decode_pubkey(raw).ok_or(Code::BAD_REQUEST)?;
    let key = STANDARD.encode(normalized);
    let name = body["name"]
        .as_str()
        .unwrap_or("ollama")
        .chars()
        .take(80)
        .collect::<String>();
    let id = uuid::Uuid::new_v4().simple().to_string();
    let data = json!({
        "repository": user.name, "path": id, "sha256": sha(format!("{}/{}", user.name, id)),
        "id": id, "user": user.name, "public_key": key, "name": name, "created": super::now()
    });
    save(&db, KEYS, &format!("{}/{}", user.name, id), &data).await?;
    Ok(Json(
        json!({"id": id, "name": data["name"], "public_key": key, "created": data["created"]}),
    ))
}

fn decode_pubkey(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    let s = s.strip_prefix("ssh-ed25519 ").unwrap_or(s);
    let b64 = s.split_whitespace().next().unwrap_or("");
    let bytes = STANDARD.decode(b64).ok()?;
    if bytes.len() == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        return Some(out);
    }
    // OpenSSH wire format: u32 len("ssh-ed25519"), "ssh-ed25519", u32 32, raw key.
    if bytes.len() >= 51 && bytes[0..4] == [0, 0, 0, 11] && &bytes[4..15] == b"ssh-ed25519" {
        let n = u32::from_be_bytes(bytes[15..19].try_into().ok()?) as usize;
        if n == 32 && bytes.len() >= 51 {
            let mut out = [0u8; 32];
            out.copy_from_slice(&bytes[19..51]);
            return Some(out);
        }
    }
    None
}

pub(super) async fn key_remove(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(id): Path<String>,
) -> ApiResult<Code> {
    if !valid_part(&id, 80) {
        return Err(Code::NOT_FOUND);
    }
    remove(&db, KEYS, &format!("{}/{}", user.name, id)).await?;
    Ok(Code::NO_CONTENT)
}

fn repo_model(ns: &str, name: &str) -> String {
    format!("{ns}/{name}")
}

fn looks_like(path: &str) -> bool {
    path == "/v2/token"
        || (path.starts_with("/v2/") && (path.contains("/manifests/") || path.contains("/blobs/")))
}

fn parse_v2(path: &str) -> Option<(String, String, &'static str, String)> {
    let rest = path.strip_prefix("/v2/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() >= 4 && parts[2] == "manifests" {
        return Some((
            parts[0].into(),
            parts[1].into(),
            "manifest",
            parts[3..].join("/"),
        ));
    }
    if parts.len() >= 4 && parts[2] == "blobs" {
        return Some((
            parts[0].into(),
            parts[1].into(),
            "blob",
            parts[3..].join("/"),
        ));
    }
    None
}

async fn snapshot_by_model(db: &Db, ns: &str, name: &str) -> ApiResult<Option<Value>> {
    let snaps = find_snapshots(db, ns, name).await?;
    Ok(snaps.into_iter().find(|s| s["state"] == "released"))
}

pub(crate) async fn wants(db: &Db, method: &Method, path: &str) -> bool {
    if path == "/v2/token" {
        return *method == Method::GET;
    }
    if !looks_like(path) {
        return false;
    }
    let Some((ns, name, _, _)) = parse_v2(path) else {
        return false;
    };
    snapshot_by_model(db, &ns, &name)
        .await
        .ok()
        .flatten()
        .is_some()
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

fn basic(headers: &HeaderMap) -> Option<(String, String)> {
    let raw = headers.get("authorization")?.to_str().ok()?;
    let b64 = raw.strip_prefix("Basic ")?;
    let bytes = STANDARD.decode(b64.trim()).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let (u, k) = text.split_once(':')?;
    Some((u.to_string(), k.to_string()))
}

async fn caller(db: &Db, headers: &HeaderMap, repo: &str) -> Option<Identity> {
    if let Some((u, k)) = basic(headers) {
        return crate::check_key(db, &u, &k).await.ok();
    }
    let token = bearer(headers)?;
    if let Some((u, k)) = token.split_once(':') {
        return crate::check_key(db, u, k).await.ok();
    }
    let claims = verify_token_claims(token)?;
    if claims["scope"] == "ollama" && claims["repo"] == repo {
        let sub = claims["sub"].as_str()?;
        let rec = db.read("accounts", sub).await.ok()??;
        return crate::identity(sub, &rec).ok();
    }
    None
}

pub(crate) async fn handle_http(db: &Db, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let headers = req.headers().clone();
    if path == "/v2/token" {
        return token_endpoint(db, &headers, &query)
            .await
            .unwrap_or_else(|c| c.into_response());
    }
    let Some((ns, name, kind, tail)) = parse_v2(&path) else {
        return hf_error(Code::NOT_FOUND, "NAME_UNKNOWN", "Unknown Ollama repository");
    };
    let repo = repo_model(&ns, &name);
    let user = caller(db, &headers, &repo).await;
    let snap = match snapshot_by_model(db, &ns, &name).await {
        Ok(Some(s)) => s,
        _ => return hf_error(Code::NOT_FOUND, "NAME_UNKNOWN", "Model not found"),
    };
    // Visibility: when hub metadata marks the repo public, anonymous reads work;
    // otherwise require a caller that can read the snapshot repository.
    let meta = super::repo_meta(db, "model", &ns, &name)
        .await
        .ok()
        .flatten();
    let public = meta.as_ref().is_some_and(|m| m["visibility"] == "public");
    let visibility_ok = public
        || user.as_ref().is_some_and(|u| {
            u.admin || u.allows(snap["repository"].as_str().unwrap_or_default(), "read")
        });
    if !visibility_ok {
        let mut res = hf_error(
            Code::UNAUTHORIZED,
            "UNAUTHORIZED",
            "authentication required",
        )
        .into_response();
        let realm = format!("{}/v2/token", public_url(&headers));
        let host = headers
            .get("host")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("localhost");
        res.headers_mut().insert(
            "www-authenticate",
            format!("Bearer realm=\"{realm}\",service=\"{host}\",scope=\"repository:{repo}:pull\"")
                .parse()
                .unwrap(),
        );
        return res;
    }
    let gate_ok = match &meta {
        Some(m) => super::gated_ok(db, m, user.as_ref()).await.unwrap_or(false),
        None => true,
    };
    if !gate_ok {
        return hf_error(
            Code::FORBIDDEN,
            "GatedRepo",
            "Gated repository; request access",
        );
    }
    match kind {
        "manifest" => match method {
            Method::GET | Method::HEAD => {
                manifest_response(db, &snap, &ns, &name, &tail, &method).await
            }
            _ => hf_error(
                Code::METHOD_NOT_ALLOWED,
                "UNSUPPORTED",
                "Method not allowed",
            ),
        },
        "blob" => match method {
            Method::GET | Method::HEAD => {
                blob_response(db, &snap, &ns, &name, &tail, &method, &headers).await
            }
            _ => hf_error(
                Code::METHOD_NOT_ALLOWED,
                "UNSUPPORTED",
                "Method not allowed",
            ),
        },
        _ => hf_error(Code::NOT_FOUND, "NAME_UNKNOWN", "Not found"),
    }
}

async fn token_endpoint(db: &Db, headers: &HeaderMap, query: &str) -> ApiResult<Response> {
    let params: BTreeMap<String, String> = query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| {
            (
                k.to_string(),
                urlencoding::decode(v)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| v.to_string()),
            )
        })
        .collect();
    let scope = params.get("scope").cloned().unwrap_or_default();
    let Some(rest) = scope.strip_prefix("repository:") else {
        return Err(Code::BAD_REQUEST);
    };
    let Some((repo, _)) = rest.rsplit_once(':') else {
        return Err(Code::BAD_REQUEST);
    };
    let Some((ns, name)) = repo.split_once('/') else {
        return Err(Code::BAD_REQUEST);
    };
    let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        return Err(Code::UNAUTHORIZED);
    };
    let Some((pubb64, sigb64)) = auth.split_once(':') else {
        return Err(Code::UNAUTHORIZED);
    };
    let pub_arr = decode_pubkey(pubb64).ok_or(Code::UNAUTHORIZED)?;
    let sig_bytes = STANDARD.decode(sigb64).map_err(|_| Code::UNAUTHORIZED)?;
    let key = VerifyingKey::from_bytes(&pub_arr).map_err(|_| Code::UNAUTHORIZED)?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| Code::UNAUTHORIZED)?;
    let ts = params
        .get("ts")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if (chrono::Utc::now().timestamp() - ts).abs() > 300 {
        return Err(Code::UNAUTHORIZED);
    }
    if let Some(nonce) = params.get("nonce").filter(|n| !n.is_empty()) {
        let nonce_key = sha(format!("nonce:{nonce}"));
        if load(db, "hubOllamaNonces", &nonce_key).await?.is_some() {
            return Err(Code::UNAUTHORIZED);
        }
        let _ = save(
            db,
            "hubOllamaNonces",
            &nonce_key,
            &json!({
                "repository": "ollama", "path": nonce_key, "sha256": nonce_key,
                "expires": chrono::Utc::now().timestamp() + 600, "created": super::now()
            }),
        )
        .await;
    }
    let realm = format!("{}/v2/token?{}", public_url(headers), query);
    let empty_hex = hex::encode(Sha256::digest(b""));
    let body_b64 = STANDARD.encode(empty_hex.as_bytes());
    let signed = format!("GET,{realm},{body_b64}");
    key.verify(signed.as_bytes(), &sig)
        .map_err(|_| Code::UNAUTHORIZED)?;
    let pubkey = STANDARD.encode(pub_arr);
    let mut owner = None;
    for (_, k) in list(db, KEYS).await? {
        if k["public_key"] == pubkey.as_str() {
            owner = k["user"].as_str().map(String::from);
            break;
        }
    }
    let Some(owner) = owner else {
        return Err(Code::UNAUTHORIZED);
    };
    // verify owner can read
    let user = db
        .read("accounts", &owner)
        .await
        .ok()
        .flatten()
        .and_then(|rec| crate::identity(&owner, &rec).ok());
    let snap = snapshot_by_model(db, ns, name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    let meta = super::repo_meta(db, "model", ns, name).await.ok().flatten();
    let public = meta.as_ref().is_some_and(|m| m["visibility"] == "public");
    let allowed = public
        || user.as_ref().is_some_and(|u| {
            u.admin || u.allows(snap["repository"].as_str().unwrap_or_default(), "read")
        });
    if !allowed {
        return Err(Code::FORBIDDEN);
    }
    if let Some(m) = &meta {
        if !super::gated_ok(db, m, user.as_ref()).await.unwrap_or(false) {
            return Err(Code::FORBIDDEN);
        }
    }
    let exp = chrono::Utc::now().timestamp() + 300;
    let token =
        sign_token_claims(&json!({"sub": owner, "scope": "ollama", "repo": repo, "exp": exp}));
    Ok(Json(json!({"token": token})).into_response())
}

const QUANT_PREFERENCE: &[&str] = &[
    "Q4_K_M", "Q4_K_S", "Q5_K_M", "Q4_0", "Q5_K_S", "Q6_K", "Q8_0", "IQ4_XS", "Q3_K_M", "BF16",
    "F16",
];

fn select_quant(files: &[Value], tag: &str) -> Option<(String, Vec<Value>)> {
    let groups = group_quants(files);
    if groups.is_empty() {
        return None;
    }
    let tag_clean = tag.trim().trim_start_matches(':');
    if !tag_clean.is_empty() && !tag_clean.eq_ignore_ascii_case("latest") {
        for (q, fs) in &groups {
            if q.eq_ignore_ascii_case(tag_clean) {
                return Some((q.clone(), fs.clone()));
            }
        }
        // full file name match
        for f in files {
            if let Some(path) = f["path"].as_str() {
                let base = path.rsplit('/').next().unwrap_or(path);
                if base.eq_ignore_ascii_case(tag_clean) || path.eq_ignore_ascii_case(tag_clean) {
                    let q = super::index::quant_from_path(path).unwrap_or_else(|| "GGUF".into());
                    return Some((q, vec![f.clone()]));
                }
            }
        }
        // case-insensitive substring tag (e.g. quant with tag suffix)
        for (q, fs) in &groups {
            if tag_clean
                .to_ascii_uppercase()
                .contains(&q.to_ascii_uppercase())
            {
                return Some((q.clone(), fs.clone()));
            }
        }
        return None;
    }
    for pref in QUANT_PREFERENCE {
        if let Some(fs) = groups.get(*pref) {
            return Some((pref.to_string(), fs.clone()));
        }
    }
    let mut by_size: Vec<_> = groups.into_iter().collect();
    by_size.sort_by_key(|(_, fs)| fs.iter().filter_map(|f| f["size"].as_u64()).sum::<u64>());
    by_size.into_iter().next()
}

fn layer_media(path: &str) -> Option<&'static str> {
    let base = path.rsplit('/').next().unwrap_or(path);
    if base.eq_ignore_ascii_case("template") {
        Some("application/vnd.ollama.image.template")
    } else if base.eq_ignore_ascii_case("system") {
        Some("application/vnd.ollama.image.system")
    } else if base.eq_ignore_ascii_case("params") {
        Some("application/vnd.ollama.image.params")
    } else if base.eq_ignore_ascii_case("license") || base.eq_ignore_ascii_case("licence") {
        Some("application/vnd.ollama.image.license")
    } else {
        None
    }
}

async fn manifest_response(
    db: &Db,
    snap: &Value,
    ns: &str,
    name: &str,
    tag: &str,
    method: &Method,
) -> Response {
    let files = snap["manifest"]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let Some((quant, selected)) = select_quant(&files, tag) else {
        return hf_error(Code::NOT_FOUND, "MANIFEST_UNKNOWN", "manifest unknown");
    };
    let mut layers = Vec::new();
    let mut diff_ids = Vec::new();
    let mut model_size = 0u64;
    for f in &selected {
        let Some(hash) = f["sha256"].as_str().filter(|s| digest(s)) else {
            continue;
        };
        let size = f["size"].as_u64().unwrap_or(0);
        model_size += size;
        diff_ids.push(format!("sha256:{hash}"));
        layers.push(json!({
            "mediaType": "application/vnd.ollama.image.model",
            "digest": format!("sha256:{hash}"),
            "size": size,
        }));
    }
    // Projector and repository metadata files.
    let mut has_template = false;
    for f in &files {
        let Some(path) = f["path"].as_str() else {
            continue;
        };
        let base = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        let media = if base.starts_with("mmproj") && base.ends_with(".gguf") {
            Some("application/vnd.ollama.image.projector")
        } else {
            layer_media(path)
        };
        let Some(media) = media else { continue };
        if media == "application/vnd.ollama.image.template" {
            has_template = true;
        }
        let Some(hash) = f["sha256"].as_str().filter(|s| digest(s)) else {
            continue;
        };
        let size = f["size"].as_u64().unwrap_or(0);
        diff_ids.push(format!("sha256:{hash}"));
        layers.push(json!({"mediaType": media, "digest": format!("sha256:{hash}"), "size": size}));
    }
    // Read GGUF metadata (best effort) to fill config fields and derive a
    // template layer when the repository does not carry a `template` file.
    let mut arch = Value::Null;
    let mut params = Value::Null;
    let mut model_type = Value::Null;
    if let Some(first) = selected.first() {
        if let Ok(g) = super::index::inspect_gguf(db, first).await {
            arch = g["architecture"].clone();
            params = g["parameter_count"].clone();
            if let Some(label) = g["metadata"]["general.size_label"].as_str() {
                model_type = json!(label);
            } else if let Some(n) = params.as_u64() {
                model_type = json!(format_params(n));
            }
            if !has_template {
                if let Some(tpl) = g["metadata"]["tokenizer.chat_template"].as_str() {
                    if !tpl.is_empty() && tpl.len() < 256 * 1024 {
                        if let Ok(hash) = persist_bytes(db, tpl.as_bytes()).await {
                            let size = tpl.len();
                            diff_ids.push(format!("sha256:{hash}"));
                            layers.push(json!({
                                "mediaType": "application/vnd.ollama.image.template",
                                "digest": format!("sha256:{hash}"), "size": size
                            }));
                            let _ = save(
                                db,
                                BLOBS,
                                &format!("{ns}/{name}/{hash}"),
                                &json!({"repository": format!("{ns}/{name}"), "path": hash, "sha256": hash, "ns": ns, "name": name, "size": size, "created": super::now()}),
                            )
                            .await;
                        }
                    }
                }
            }
        }
    }
    let _ = params;
    let families: Vec<Value> = if arch.is_null() {
        vec![]
    } else {
        vec![arch.clone()]
    };
    let config = json!({
        "architecture": "amd64",
        "os": "linux",
        "model_format": "gguf",
        "model_family": arch,
        "model_families": families,
        "model_type": model_type,
        "file_type": quant,
        "rootfs": {"type": "layers", "diff_ids": diff_ids},
    });
    let config_bytes = config.to_string().into_bytes();
    let config_hash = match persist_bytes(db, &config_bytes).await {
        Ok(h) => h,
        Err(c) => return c.into_response(),
    };
    let _ = save(
        db,
        BLOBS,
        &format!("{ns}/{name}/{config_hash}"),
        &json!({"repository": format!("{ns}/{name}"), "path": config_hash, "sha256": config_hash, "ns": ns, "name": name, "size": config_bytes.len(), "created": super::now()}),
    )
    .await;
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.docker.distribution.manifest.v2+json",
        "config": {
            "mediaType": "application/vnd.docker.container.image.v1+json",
            "digest": format!("sha256:{config_hash}"),
            "size": config_bytes.len()
        },
        "layers": layers,
    });
    let bytes = manifest.to_string().into_bytes();
    let manifest_hash = hex::encode(Sha256::digest(&bytes));
    let mut res = Response::builder()
        .status(StatusCode::OK)
        .header(
            "content-type",
            "application/vnd.docker.distribution.manifest.v2+json",
        )
        .header("docker-content-digest", format!("sha256:{manifest_hash}"))
        .header("content-length", bytes.len().to_string())
        .body(if *method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(bytes)
        })
        .unwrap_or_else(|_| Code::SERVICE_UNAVAILABLE.into_response());
    res.headers_mut().insert(
        "x-ollama-model-size",
        model_size.to_string().parse().unwrap(),
    );
    res
}

fn format_params(n: u64) -> String {
    if n >= 1_000_000_000 {
        let v = (n as f64 / 1_000_000_000.0 * 10.0).round() / 10.0;
        if v.fract() == 0.0 {
            format!("{v:.0}B")
        } else {
            format!("{v:.1}B")
        }
    } else if n >= 1_000_000 {
        format!("{:.0}M", n as f64 / 1_000_000.0)
    } else {
        n.to_string()
    }
}

async fn find_blob(
    db: &Db,
    snap: &Value,
    ns: &str,
    name: &str,
    hex: &str,
) -> ApiResult<Option<(String, u64)>> {
    if !digest(hex) {
        return Ok(None);
    }
    if let Some((_, b)) = load(db, BLOBS, &format!("{ns}/{name}/{hex}")).await? {
        if let (Some(hash), Some(size)) = (b["sha256"].as_str(), b["size"].as_u64()) {
            return Ok(Some((hash.to_string(), size)));
        }
    }
    for f in snap["manifest"]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        if f["sha256"] == hex {
            if let (Some(hash), Some(size)) = (f["sha256"].as_str(), f["size"].as_u64()) {
                return Ok(Some((hash.to_string(), size)));
            }
        }
    }
    Ok(None)
}

async fn blob_response(
    db: &Db,
    snap: &Value,
    ns: &str,
    name: &str,
    digest_str: &str,
    method: &Method,
    headers: &HeaderMap,
) -> Response {
    let Some(hex) = digest_str
        .strip_prefix("sha256:")
        .or_else(|| digest_str.strip_prefix("sha256%3A"))
    else {
        return hf_error(
            Code::BAD_REQUEST,
            "DIGEST_INVALID",
            "digest must use sha256",
        );
    };
    let blob = match find_blob(db, snap, ns, name, hex).await {
        Ok(Some(b)) => b,
        Ok(None) => return hf_error(Code::NOT_FOUND, "BLOB_UNKNOWN", "blob unknown"),
        Err(c) => return c.into_response(),
    };
    let (hash, size) = blob;
    let mut file = match storage::checked(db, &hash, size).await {
        Ok(f) => f,
        Err(c) => return c.into_response(),
    };
    let range = headers
        .get("range")
        .and_then(|v| v.to_str().ok())
        .and_then(|r| r.strip_prefix("bytes="))
        .and_then(|r| r.split_once('-'))
        .and_then(|(a, b)| {
            let start: u64 = a.parse().ok()?;
            let end: u64 = if b.is_empty() {
                size.saturating_sub(1)
            } else {
                b.parse().ok()?
            };
            (start <= end && end < size).then_some((start, end))
        });
    let (start, end) = range.unwrap_or((0, size.saturating_sub(1)));
    let len = if size == 0 { 0 } else { end - start + 1 };
    let _ = file.seek(std::io::SeekFrom::Start(start)).await;
    let stream = ReaderStream::new(file.take(len));
    let body = if *method == Method::HEAD {
        Body::empty()
    } else {
        Body::from_stream(stream)
    };
    let status = if range.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let mut res = Response::builder()
        .status(status)
        .header("content-type", "application/octet-stream")
        .header("content-length", len.to_string())
        .header("accept-ranges", "bytes")
        .header("docker-content-digest", format!("sha256:{hex}"))
        .body(body)
        .unwrap_or_else(|_| Code::SERVICE_UNAVAILABLE.into_response());
    if let Some((a, b)) = range {
        let _ = res.headers_mut().insert(
            "content-range",
            format!("bytes {a}-{b}/{size}").parse().unwrap(),
        );
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pubkey_decoder_accepts_raw_and_openssh_wire_formats() {
        let raw = [7u8; 32];
        let b64 = STANDARD.encode(raw);
        assert_eq!(decode_pubkey(&b64), Some(raw));
        assert_eq!(
            decode_pubkey(&format!("ssh-ed25519 {b64} laptop")),
            Some(raw)
        );
        // OpenSSH wire blob: u32 11, "ssh-ed25519", u32 32, raw key.
        let mut wire = Vec::new();
        wire.extend_from_slice(&11u32.to_be_bytes());
        wire.extend_from_slice(b"ssh-ed25519");
        wire.extend_from_slice(&32u32.to_be_bytes());
        wire.extend_from_slice(&raw);
        let wire_b64 = STANDARD.encode(&wire);
        assert_eq!(decode_pubkey(&format!("ssh-ed25519 {wire_b64}")), Some(raw));
        assert_eq!(decode_pubkey("not-a-key"), None);
    }

    #[test]
    fn latest_quant_prefers_q4_k_m_then_falls_back() {
        let files = vec![
            json!({"path": "m-Q8_0.gguf", "size": 30, "sha256": "c".repeat(64)}),
            json!({"path": "m-Q4_K_M.gguf", "size": 10, "sha256": "a".repeat(64)}),
            json!({"path": "m-Q6_K.gguf", "size": 20, "sha256": "b".repeat(64)}),
        ];
        let (quant, selected) = select_quant(&files, "latest").unwrap();
        assert_eq!(quant, "Q4_K_M");
        assert_eq!(selected.len(), 1);
        let (quant2, _) = select_quant(&files, "q8_0").unwrap();
        assert_eq!(quant2, "Q8_0");
        assert!(select_quant(&files, "Q2_K").is_none());
    }

    #[test]
    fn parameter_sizes_are_formatted() {
        assert_eq!(format_params(3_200_000_000), "3.2B");
        assert_eq!(format_params(7_000_000_000), "7B");
        assert_eq!(format_params(350_000_000), "350M");
    }
}
