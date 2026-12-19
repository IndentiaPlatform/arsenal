//! Model indexing, metadata, GGUF/safetensors header viewers, quants and the
//! read side of the Hugging Face model API.
use super::store::{list, load, save};
use super::{can_read, hf_error, now, optional_auth, repo_meta, require_read_meta};
use crate::db::{digest, sha, unavailable, ApiResult, Db};
use crate::models::storage;
use crate::{json, Code, Extension, Identity, Json, Router, State, Value};
use axum::extract::{Path, Query};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use std::collections::BTreeMap;
use tokio::io::AsyncReadExt;

const INDEX: &str = "hubIndex";

pub(super) fn router() -> Router<Db> {
    Router::new()
        .route("/api/hub/models/{ns}/{name}/index", get(hub_index))
        .route("/api/hub/models/{ns}/{name}/quants", get(hub_quants))
        .route("/api/hub/models/{ns}/{name}/header", get(hub_header))
        .route("/api/hub/models/{ns}/{name}/dependencies", get(hub_deps))
        .route("/api/hub/models/{ns}/{name}/stats", get(hub_stats))
}

pub(super) async fn all_snapshots(db: &Db) -> ApiResult<Vec<Value>> {
    Ok(list(db, "modelSnapshots")
        .await?
        .into_iter()
        .map(|(_, v)| v)
        .collect())
}

pub(super) async fn find_snapshots(db: &Db, ns: &str, name: &str) -> ApiResult<Vec<Value>> {
    let model = format!("{ns}/{name}");
    let mut out: Vec<_> = all_snapshots(db)
        .await?
        .into_iter()
        .filter(|s| s["path"] == model.as_str())
        .collect();
    out.sort_by(|a, b| {
        b["created"]
            .as_str()
            .unwrap_or("")
            .cmp(a["created"].as_str().unwrap_or(""))
    });
    Ok(out)
}

pub(super) async fn readable_snapshot(
    db: &Db,
    user: Option<&Identity>,
    ns: &str,
    name: &str,
    rev: Option<&str>,
) -> ApiResult<Option<Value>> {
    let snaps = find_snapshots(db, ns, name).await?;
    for s in snaps {
        if s["state"] != "released" && !user.is_some_and(|u| u.admin) {
            continue;
        }
        if let Some(r) = rev {
            let commit = s["manifest"]["commit"].as_str().unwrap_or_default();
            if r != "main" && r != commit && r != s["id"].as_str().unwrap_or_default() {
                continue;
            }
        }
        let ok = match repo_meta(db, "model", ns, name).await? {
            Some(meta) => {
                can_read(db, user, &meta).await? && super::gated_ok(db, &meta, user).await?
            }
            None => user.is_some_and(|u| {
                u.admin || u.allows(s["repository"].as_str().unwrap_or_default(), "read")
            }),
        };
        if ok {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

fn model_summary(meta: &Value) -> Value {
    json!({
        "id": meta["model"], "modelId": meta["model"], "author": meta["model"].as_str().and_then(|m| m.split_once('/')).map(|(a,_)| a),
        "sha": meta["commit"], "lastModified": meta["created"],
        "private": meta["private"].as_bool().unwrap_or(true), "gated": meta["gated"].as_bool().unwrap_or(false),
        "downloads": meta["downloads"], "likes": meta["likes"], "tags": meta["tags"],
        "pipeline_tag": meta["task"], "library_name": meta["library"],
        "safetensors": meta["safetensors"], "gguf": meta["gguf"],
    })
}

pub(super) async fn model_meta(db: &Db, snap: &Value) -> ApiResult<Value> {
    let model = snap["path"].as_str().unwrap_or_default();
    let commit = snap["manifest"]["commit"].as_str().unwrap_or_default();
    let key = format!("{model}/{commit}");
    let files = snap["manifest"]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut out = json!({
        "repository": snap["repository"], "path": model, "sha256": sha(&key),
        "model": model, "commit": commit, "created": snap["created"],
        "tags": [], "license": Value::Null, "task": Value::Null, "library": Value::Null,
        "datasets": [], "architecture": Value::Null, "dtype": Value::Null,
        "quantization": Value::Null, "context_length": Value::Null, "chat_template": false,
        "parameter_count": Value::Null, "tensor_count": Value::Null, "weights": 0,
        "formats": [], "safetensors": Value::Null, "gguf": Value::Null,
        "files": files.len(), "downloads": 0, "likes": 0, "gated": false, "private": true,
    });
    let mut formats = std::collections::BTreeSet::new();
    let mut weights = 0u64;
    let mut total_params = 0u64;
    let mut tensor_count = 0u64;
    let mut has_safetensors = false;
    let mut gguf_meta: Option<Value> = None;
    for f in &files {
        let Some(path) = f["path"].as_str() else {
            continue;
        };
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".safetensors") {
            formats.insert("safetensors");
            has_safetensors = true;
            weights += 1;
            if let Ok(st) = inspect_safetensors(db, f).await {
                total_params += st["total_parameters"].as_u64().unwrap_or(0);
                tensor_count += st["tensor_count"].as_u64().unwrap_or(0);
                if out["dtype"].is_null() {
                    out["dtype"] = st["dtype"].clone();
                }
            }
        } else if lower.ends_with(".gguf") {
            formats.insert("gguf");
            weights += 1;
            if let Ok(g) = inspect_gguf(db, f).await {
                if gguf_meta.is_none() {
                    gguf_meta = Some(g.clone());
                    for field in [
                        "architecture",
                        "quantization",
                        "context_length",
                        "chat_template",
                        "parameter_count",
                        "dtype",
                    ] {
                        if !g[field].is_null() && out[field].is_null() {
                            out[field] = g[field].clone();
                        }
                    }
                    if let Some(pc) = g["parameter_count"].as_u64() {
                        total_params = total_params.max(pc);
                    }
                    if let Some(tc) = g["tensor_count"].as_u64() {
                        tensor_count = tensor_count.max(tc);
                    }
                }
            }
        } else if lower == "config.json" {
            if let Ok(cfg) = read_json_file(db, f).await {
                out["architecture"] = json!(cfg["model_type"]
                    .as_str()
                    .or_else(|| cfg["architectures"][0].as_str()));
                if out["dtype"].is_null() {
                    out["dtype"] = cfg
                        .get("dtype")
                        .or_else(|| cfg.get("torch_dtype"))
                        .cloned()
                        .unwrap_or(Value::Null);
                }
                if let Some(q) = cfg["quantization_config"]["quant_method"].as_str() {
                    out["quantization"] = json!(q);
                }
                if let Some(n) = cfg["max_position_embeddings"]
                    .as_u64()
                    .or_else(|| cfg["context_length"].as_u64())
                {
                    out["context_length"] = json!(n);
                }
            }
        } else if lower == "readme.md" {
            if let Ok(bytes) = read_file(db, f, 512 * 1024).await {
                let text = String::from_utf8_lossy(&bytes);
                let card = parse_card(&text);
                out["license"] = card["license"].clone();
                out["task"] = card["task"].clone();
                out["library"] = card["library"].clone();
                out["datasets"] = card["datasets"].clone();
                out["tags"] = card["tags"].clone();
                out["card"] = card["card"].clone();
            }
        } else if lower.ends_with(".safetensors.index.json") {
            if let Ok(bytes) = read_file(db, f, 1024 * 1024).await {
                if let Ok(idx) = serde_json::from_slice::<Value>(&bytes) {
                    if total_params == 0 {
                        if let Some(n) = idx["metadata"]["total_size"].as_u64() {
                            let _ = n;
                        }
                    }
                }
            }
        }
    }
    let formats_arr: Vec<_> = formats.into_iter().map(|s| json!(s)).collect();
    out["formats"] = json!(formats_arr);
    out["weights"] = json!(weights);
    if total_params > 0 {
        out["parameter_count"] = json!(total_params);
    }
    if tensor_count > 0 {
        out["tensor_count"] = json!(tensor_count);
    }
    if has_safetensors {
        out["safetensors"] = json!({"parameters": {"BF16": total_params}, "total": total_params});
    }
    if let Some(g) = gguf_meta {
        out["gguf"] = g;
    }
    // Repository metadata overrides / enrichments.
    if let Some((ns, name)) = model.split_once('/') {
        if let Some(meta) = repo_meta(db, "model", ns, name).await? {
            out["license"] = if out["license"].is_null() {
                meta["license"].clone()
            } else {
                out["license"].clone()
            };
            out["task"] = if out["task"].is_null() {
                meta["task"].clone()
            } else {
                out["task"].clone()
            };
            out["library"] = if out["library"].is_null() {
                meta["library"].clone()
            } else {
                out["library"].clone()
            };
            out["tags"] = if out["tags"].as_array().is_some_and(|a| a.is_empty()) {
                meta["tags"].clone()
            } else {
                out["tags"].clone()
            };
            out["gated"] = json!(meta["gated"].is_object());
            out["private"] = json!(meta["visibility"] == "private");
            out["downloads"] = meta["downloads"].clone();
            out["likes"] = meta["likes"].clone();
        }
    }
    let _ = save(db, INDEX, &key, &out).await;
    Ok(out)
}

async fn read_file(db: &Db, f: &Value, max: usize) -> ApiResult<Vec<u8>> {
    let hash = f["sha256"]
        .as_str()
        .filter(|s| digest(s))
        .ok_or(Code::SERVICE_UNAVAILABLE)?;
    let size = f["size"].as_u64().ok_or(Code::SERVICE_UNAVAILABLE)?;
    let mut file = storage::checked(db, hash, size).await?;
    let mut buf = Vec::new();
    let mut take = (&mut file).take(max as u64);
    take.read_to_end(&mut buf).await.map_err(unavailable)?;
    Ok(buf)
}

async fn read_json_file(db: &Db, f: &Value) -> ApiResult<Value> {
    let bytes = read_file(db, f, 2 * 1024 * 1024).await?;
    serde_json::from_slice(&bytes).map_err(|_| Code::UNPROCESSABLE_ENTITY)
}

pub(super) async fn inspect_safetensors(db: &Db, f: &Value) -> ApiResult<Value> {
    let bytes = read_file(db, f, 16 * 1024 * 1024).await?;
    if bytes.len() < 8 {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    let header_len = u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
    if header_len > 16 * 1024 * 1024 || bytes.len() < 8 + header_len {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    let header: Value = serde_json::from_slice(&bytes[8..8 + header_len])
        .map_err(|_| Code::UNPROCESSABLE_ENTITY)?;
    let obj = header.as_object().ok_or(Code::UNPROCESSABLE_ENTITY)?;
    let width = |dtype: &str| -> Option<u64> {
        match dtype {
            "I8" | "U8" | "BOOL" | "F8_E4M3" | "F8_E5M2" | "F8_E8M0" => Some(1),
            "I16" | "U16" | "F16" | "BF16" => Some(2),
            "I32" | "U32" | "F32" => Some(4),
            "I64" | "U64" | "F64" => Some(8),
            _ => None,
        }
    };
    let mut total = 0u64;
    let mut tensors = serde_json::Map::new();
    let mut dtypes = serde_json::Map::new();
    let mut max_end = 0u64;
    for (name, t) in obj {
        if name == "__metadata__" {
            continue;
        }
        let dtype = t["dtype"].as_str().unwrap_or("");
        let shape = t["shape"].as_array().cloned().unwrap_or_default();
        let count = shape
            .iter()
            .try_fold(1u64, |acc, d| acc.checked_mul(d.as_u64()?))
            .unwrap_or(0);
        total += count;
        if let Some(w) = width(dtype) {
            let entry = dtypes.entry(dtype.to_string()).or_insert_with(|| json!(0));
            *entry = json!(entry.as_u64().unwrap_or(0) + count * w);
        }
        if let Some(end) = t["data_offsets"][1].as_u64() {
            max_end = max_end.max(end);
        }
        tensors.insert(name.clone(), json!({"dtype": dtype, "shape": shape}));
    }
    Ok(json!({
        "format": "safetensors", "tensor_count": tensors.len(), "total_parameters": total,
        "dtype": dtypes.keys().next().cloned(), "dtypes": dtypes, "header_size": header_len,
        "data_size": max_end, "tensors": tensors,
    }))
}

struct Cursor<'a> {
    b: &'a [u8],
    i: usize,
}
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> ApiResult<&'a [u8]> {
        if self.i.checked_add(n).is_none_or(|e| e > self.b.len()) {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        let s = &self.b[self.i..self.i + n];
        self.i += n;
        Ok(s)
    }
    fn u8(&mut self) -> ApiResult<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> ApiResult<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> ApiResult<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> ApiResult<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> ApiResult<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> ApiResult<f32> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f64(&mut self) -> ApiResult<f64> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn string(&mut self) -> ApiResult<String> {
        let n = self.u64()? as usize;
        if n > 8 * 1024 * 1024 {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn value(&mut self, ty: u32, depth: u32) -> ApiResult<Value> {
        if depth > 8 {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        Ok(match ty {
            0 => json!(self.u8()? != 0),
            1 => json!(self.u8()? as i8),
            2 => json!(self.u16()? as i16),
            3 => json!(self.u16()?),
            4 => json!(self.u32()? as i32),
            5 => json!(self.u32()?),
            6 => json!(self.f32()?),
            7 => json!(self.u8()? != 0),
            8 => json!(self.string()?),
            9 => {
                let item_ty = self.u32()?;
                let len = self.u64()? as usize;
                if len > 4 * 1024 * 1024 {
                    return Err(Code::UNPROCESSABLE_ENTITY);
                }
                let mut arr = Vec::new();
                for _ in 0..len {
                    match self.value(item_ty, depth + 1)? {
                        Value::String(s) if s.len() > 4096 => {
                            arr.push(json!(format!("{}…", &s[..4096])))
                        }
                        v => arr.push(v),
                    }
                }
                // avoid retaining giant token arrays in metadata
                if arr.len() > 256 {
                    json!({"array_length": arr.len()})
                } else {
                    Value::Array(arr)
                }
            }
            10 => json!(self.u64()?),
            11 => json!(self.i64()?),
            12 => json!(self.f64()?),
            _ => return Err(Code::UNPROCESSABLE_ENTITY),
        })
    }
}

pub(super) async fn inspect_gguf(db: &Db, f: &Value) -> ApiResult<Value> {
    let bytes = read_file(db, f, 16 * 1024 * 1024).await?;
    let mut c = Cursor { b: &bytes, i: 0 };
    if c.take(4)? != b"GGUF" {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    let version = c.u32()?;
    if version != 2 && version != 3 {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    let tensor_count = c.u64()?;
    let kv_count = c.u64()?;
    let mut meta = serde_json::Map::new();
    for _ in 0..kv_count.min(100_000) {
        let key = c.string()?;
        let ty = c.u32()?;
        let val = c.value(ty, 0)?;
        if meta.len() < 2000 {
            meta.insert(key, val);
        }
    }
    let arch = meta
        .get("general.architecture")
        .and_then(Value::as_str)
        .map(String::from);
    let file_type = meta.get("general.file_type").and_then(Value::as_u64);
    let quant = file_type.map(|n| gguf_quant_name(n).to_string());
    let chat_template = meta
        .keys()
        .any(|k| k.starts_with("tokenizer.chat_template"));
    let context = arch
        .as_deref()
        .and_then(|a| {
            meta.get(&format!("{a}.context_length"))
                .and_then(Value::as_u64)
        })
        .or_else(|| meta.get("general.context_length").and_then(Value::as_u64));
    let params = meta
        .get("general.parameter_count")
        .and_then(Value::as_u64)
        .or_else(|| {
            arch.as_deref().and_then(|a| {
                meta.get(&format!("{a}.parameter_count"))
                    .and_then(Value::as_u64)
            })
        });
    let name = meta.get("general.name").cloned().unwrap_or(Value::Null);
    // Skip tensor infos lightly; capture names and dtypes for the viewer.
    let mut tensors = Vec::new();
    for _ in 0..tensor_count.min(10_000) {
        let name = match c.string() {
            Ok(s) => s,
            Err(_) => break,
        };
        let dims = match c.u32() {
            Ok(n) if n <= 4 => n,
            _ => break,
        };
        let mut shape = Vec::new();
        for _ in 0..dims {
            match c.u64() {
                Ok(v) => shape.push(v),
                Err(_) => break,
            }
        }
        let ty = match c.u32() {
            Ok(v) => v,
            Err(_) => break,
        };
        let off = c.u64().ok();
        if tensors.len() < 256 {
            tensors.push(json!({"name": name, "shape": shape, "type": ty, "offset": off}));
        }
    }
    Ok(json!({
        "format": "gguf", "version": version, "tensor_count": tensor_count,
        "metadata_count": kv_count, "architecture": arch, "name": name,
        "quantization": quant, "file_type": file_type, "context_length": context,
        "parameter_count": params, "chat_template": chat_template,
        "metadata": meta, "tensors": tensors,
    }))
}

fn gguf_quant_name(ft: u64) -> &'static str {
    match ft {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        _ => "unknown",
    }
}

fn parse_card(text: &str) -> Value {
    let mut license = Value::Null;
    let mut task = Value::Null;
    let mut library = Value::Null;
    let mut datasets = Vec::new();
    let mut tags = Vec::new();
    let mut in_front = false;
    let mut current_list: Option<&str> = None;
    let mut lines = text.lines();
    if lines.clone().next() != Some("---") {
        return json!({"license": license, "task": task, "library": library, "datasets": datasets, "tags": tags, "card": text});
    }
    lines.next();
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("- ") {
            let v = rest.trim().trim_matches('\'').trim_matches('"').to_string();
            match current_list {
                Some("tags") => tags.push(json!(v)),
                Some("datasets") => datasets.push(json!(v)),
                Some("task_categories") => task = json!(v),
                _ => {}
            }
            continue;
        }
        current_list = None;
        if let Some((k, v)) = trimmed.split_once(':') {
            let k = k.trim();
            let v = v.trim().trim_matches('\'').trim_matches('"');
            if v.is_empty() {
                current_list = Some(match k {
                    "datasets" => "datasets",
                    "tags" => "tags",
                    "task_categories" => "task_categories",
                    _ => "",
                });
                if current_list == Some("task_categories") {
                    in_front = true;
                }
                continue;
            }
            match k {
                "license" => license = json!(v),
                "library_name" => library = json!(v),
                "pipeline_tag" => task = json!(v),
                "tags" => tags.push(json!(v)),
                "datasets" => datasets.push(json!(v)),
                _ => {
                    let _ = in_front;
                }
            }
        }
    }
    json!({"license": license, "task": task, "library": library, "datasets": datasets, "tags": tags, "card": text})
}

pub(super) fn quant_from_path(path: &str) -> Option<String> {
    let known = [
        "Q4_K_M", "Q4_K_S", "Q5_K_M", "Q4_0", "Q5_K_S", "Q6_K", "Q8_0", "IQ4_XS", "Q3_K_M",
        "Q3_K_S", "Q3_K_L", "Q2_K", "Q5_0", "Q5_1", "Q4_1", "BF16", "F16", "F32", "IQ2_XXS",
        "IQ2_XS", "IQ3_XS", "IQ3_XXS", "IQ4_NL", "IQ2_S", "IQ2_M", "IQ1_M", "Q8_K",
    ];
    let upper = path.to_ascii_uppercase();
    for q in known {
        let needle = format!("-{q}");
        let needle2 = format!("_{q}");
        let needle3 = format!(".{q}");
        if upper.contains(&needle) || upper.contains(&needle2) || upper.contains(&needle3) {
            return Some(q.to_string());
        }
    }
    None
}

pub(super) fn group_quants(files: &[Value]) -> BTreeMap<String, Vec<Value>> {
    let mut groups: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for f in files {
        let Some(path) = f["path"].as_str() else {
            continue;
        };
        if !path.to_ascii_lowercase().ends_with(".gguf") {
            continue;
        }
        let q = quant_from_path(path).unwrap_or_else(|| "GGUF".into());
        groups.entry(q).or_default().push(f.clone());
    }
    groups
}

pub(super) async fn models_list(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Response> {
    let user = optional_auth(&db, &headers).await?;
    let needles = q.get("search").map(|s| s.to_ascii_lowercase());
    let author = q.get("author").cloned();
    let limit = q
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(100)
        .min(1000);
    let mut seen = BTreeMap::<String, Value>::new();
    for s in all_snapshots(&db).await? {
        if s["state"] != "released" && !user.as_ref().is_some_and(|u| u.admin) {
            continue;
        }
        let model = s["path"].as_str().unwrap_or_default().to_string();
        if author
            .as_deref()
            .is_some_and(|a| !model.starts_with(&format!("{a}/")))
        {
            continue;
        }
        if needles
            .as_deref()
            .is_some_and(|n| !model.to_ascii_lowercase().contains(n))
        {
            continue;
        }
        let Some((ns, name)) = model.split_once('/') else {
            continue;
        };
        let ok = match repo_meta(&db, "model", ns, name).await? {
            Some(meta) => can_read(&db, user.as_ref(), &meta).await?,
            None => user.as_ref().is_some_and(|u| {
                u.admin || u.allows(s["repository"].as_str().unwrap_or_default(), "read")
            }),
        };
        if !ok {
            continue;
        }
        seen.entry(model).or_insert(s);
    }
    let mut out = Vec::new();
    for (_, s) in seen.into_iter().take(limit) {
        let meta = model_meta(&db, &s).await?;
        let mut m = model_summary(&meta);
        m["id"] = json!(meta["model"]);
        m["modelId"] = json!(meta["model"]);
        out.push(m);
    }
    Ok(Json(out).into_response())
}

pub(super) async fn model_info(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name)): Path<(String, String)>,
) -> Response {
    model_info_impl(&db, &headers, &ns, &name, None).await
}

pub(super) async fn model_info_rev(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev)): Path<(String, String, String)>,
) -> Response {
    model_info_impl(&db, &headers, &ns, &name, Some(&rev)).await
}

async fn model_info_impl(
    db: &Db,
    headers: &HeaderMap,
    ns: &str,
    name: &str,
    rev: Option<&str>,
) -> Response {
    let user = match optional_auth(db, headers).await {
        Ok(u) => u,
        Err(c) => return c.into_response(),
    };
    let snap = match readable_snapshot(db, user.as_ref(), ns, name, rev).await {
        Ok(Some(s)) => s,
        Ok(None) => return hf_error(Code::NOT_FOUND, "RevisionNotFound", "Model not found"),
        Err(c) => return c.into_response(),
    };
    let meta = match model_meta(db, &snap).await {
        Ok(m) => m,
        Err(c) => return c.into_response(),
    };
    let files = snap["manifest"]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let siblings: Vec<_> = files
        .iter()
        .map(|f| json!({"rfilename": f["path"], "size": f["size"], "blobId": f["oid"]}))
        .collect();
    let commit = snap["manifest"]["commit"].as_str().unwrap_or_default();
    let body = json!({
        "id": meta["model"], "modelId": meta["model"], "author": ns,
        "sha": commit, "lastModified": snap["created"],
        "private": meta["private"], "gated": meta["gated"], "disabled": false,
        "downloads": meta["downloads"], "likes": meta["likes"], "tags": meta["tags"],
        "pipeline_tag": meta["task"], "library_name": meta["library"],
        "cardData": {"license": meta["license"], "task_categories": meta["task"], "datasets": meta["datasets"]},
        "siblings": siblings,
        "safetensors": meta["safetensors"], "gguf": meta["gguf"],
        "config": {"architectures": [meta["architecture"]], "model_type": meta["architecture"], "torch_dtype": meta["dtype"]},
        "usedStorage": files.iter().filter_map(|f| f["size"].as_u64()).sum::<u64>(),
    });
    let mut res = Json(body).into_response();
    if let Ok(v) = commit.parse() {
        res.headers_mut().insert("x-repo-commit", v);
    }
    if let Ok(v) = format!("\"{commit}\"").parse() {
        res.headers_mut().insert("etag", v);
    }
    res
}

pub(super) async fn model_tree(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev)): Path<(String, String, String)>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Response {
    model_tree_impl(&db, &headers, &ns, &name, &rev, "", &q).await
}

pub(super) async fn model_tree_sub(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev, path)): Path<(String, String, String, String)>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Response {
    model_tree_impl(&db, &headers, &ns, &name, &rev, &path, &q).await
}

async fn model_tree_impl(
    db: &Db,
    headers: &HeaderMap,
    ns: &str,
    name: &str,
    rev: &str,
    sub: &str,
    q: &BTreeMap<String, String>,
) -> Response {
    let user = match optional_auth(db, headers).await {
        Ok(u) => u,
        Err(c) => return c.into_response(),
    };
    let snap = match readable_snapshot(db, user.as_ref(), ns, name, Some(rev)).await {
        Ok(Some(s)) => s,
        Ok(None) => return hf_error(Code::NOT_FOUND, "RevisionNotFound", "Revision not found"),
        Err(c) => return c.into_response(),
    };
    let recursive = q.get("recursive").is_some_and(|v| v == "true" || v == "1");
    let prefix = if sub.is_empty() {
        String::new()
    } else {
        format!("{}/", sub.trim_matches('/'))
    };
    let mut entries = Vec::new();
    let mut dirs = std::collections::BTreeSet::new();
    for f in snap["manifest"]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let path = f["path"].as_str().unwrap_or_default();
        if !path.starts_with(&prefix) {
            continue;
        }
        let rest = &path[prefix.len()..];
        if recursive || !rest.contains('/') {
            entries.push(json!({"type": "file", "path": path, "size": f["size"], "oid": f["oid"], "lfs": f["lfs"]}));
        } else if let Some(dir) = rest.split('/').next() {
            dirs.insert(format!("{prefix}{dir}"));
        }
    }
    for d in dirs {
        entries.push(json!({"type": "directory", "path": d}));
    }
    Json(entries).into_response()
}

// Native UI endpoints

async fn hub_index(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let snap = readable_snapshot(&db, Some(&user), &ns, &name, None)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    Ok(Json(model_meta(&db, &snap).await?))
}

async fn hub_quants(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let snap = readable_snapshot(&db, Some(&user), &ns, &name, None)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    let files = snap["manifest"]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let groups = group_quants(&files);
    let out: Vec<_> = groups
        .into_iter()
        .map(|(q, fs)| json!({"quant": q, "files": fs.iter().map(|f| json!({"path": f["path"], "size": f["size"], "sha256": f["sha256"]})).collect::<Vec<_>>(), "total_bytes": fs.iter().filter_map(|f| f["size"].as_u64()).sum::<u64>()}))
        .collect();
    Ok(Json(json!({"quants": out})))
}

#[derive(serde::Deserialize)]
struct HeaderQuery {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    file: Option<String>,
}

async fn hub_header(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((ns, name)): Path<(String, String)>,
    Query(q): Query<HeaderQuery>,
) -> ApiResult<Json<Value>> {
    let snap = readable_snapshot(&db, Some(&user), &ns, &name, None)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    let path = q.path.or(q.file).ok_or(Code::BAD_REQUEST)?;
    let files = snap["manifest"]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let f = files
        .iter()
        .find(|f| f["path"] == path.as_str())
        .cloned()
        .ok_or(Code::NOT_FOUND)?;
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".safetensors") {
        Ok(Json(inspect_safetensors(&db, &f).await?))
    } else if lower.ends_with(".gguf") {
        Ok(Json(inspect_gguf(&db, &f).await?))
    } else {
        Err(Code::UNSUPPORTED_MEDIA_TYPE)
    }
}

async fn hub_deps(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let snap = readable_snapshot(&db, Some(&user), &ns, &name, None)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    let files = snap["manifest"]["files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut deps = Vec::new();
    if let Some(cfg) = files.iter().find(|f| f["path"] == "config.json") {
        if let Ok(v) = read_json_file(&db, cfg).await {
            if let Some(auto) = v["auto_map"].as_object() {
                for (k, val) in auto {
                    if let Some(s) = val.as_str() {
                        if let Some((repo, _)) = s.split_once('.') {
                            if repo.contains('/') && repo != format!("{ns}/{name}") {
                                deps.push(json!({"repo": repo, "kind": "code", "source": format!("auto_map.{k}"), "auto_pull": true}));
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(ad) = files.iter().find(|f| f["path"] == "adapter_config.json") {
        if let Ok(v) = read_json_file(&db, ad).await {
            if let Some(base) = v["base_model_name_or_path"].as_str() {
                if base != format!("{ns}/{name}") {
                    deps.push(json!({"repo": base, "kind": "adapter_base", "source": "base_model_name_or_path", "auto_pull": false}));
                }
            }
        }
    }
    Ok(Json(json!({"needs": deps, "needed_by": []})))
}

async fn hub_stats(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let meta = require_read_meta(&db, Some(&user), "model", &ns, &name).await?;
    Ok(Json(
        json!({"downloads": meta["downloads"].as_u64().unwrap_or(0), "likes": 0, "by_day": []}),
    ))
}

// ---------------------------------------------------------- commit / resolve

use super::{persist_bytes, require_write_meta};
use crate::files;
use axum::body::{Body, Bytes};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha1::{Digest as Sha1Digest, Sha1};
use tokio_util::io::ReaderStream;

fn model_oid(bytes: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(format!("blob {}\0", bytes.len()));
    h.update(bytes);
    hex::encode(h.finalize())
}

pub(super) async fn model_refs(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name)): Path<(String, String)>,
) -> Response {
    let user = match optional_auth(&db, &headers).await {
        Ok(u) => u,
        Err(c) => return c.into_response(),
    };
    let snap = match readable_snapshot(&db, user.as_ref(), &ns, &name, None).await {
        Ok(Some(s)) => s,
        Ok(None) => return hf_error(Code::NOT_FOUND, "RepoNotFound", "Repository not found"),
        Err(c) => return c.into_response(),
    };
    let commit = snap["manifest"]["commit"].as_str().unwrap_or_default();
    Json(json!({
        "branches": [{"name":"main","ref":"refs/heads/main","targetCommit": commit}],
        "tags": [], "converts": []
    }))
    .into_response()
}

#[derive(serde::Deserialize)]
pub(super) struct ModelPreupload {
    files: Vec<ModelPreFile>,
}
#[derive(serde::Deserialize)]
pub(super) struct ModelPreFile {
    path: String,
    #[serde(default)]
    size: Option<u64>,
}

pub(super) async fn model_preupload(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, _rev)): Path<(String, String, String)>,
    Json(input): Json<ModelPreupload>,
) -> Response {
    match model_preupload_inner(&db, &headers, &ns, &name, input).await {
        Ok(v) => Json(v).into_response(),
        Err(c) => hf_error(c, "BadRequest", "Invalid preupload request"),
    }
}

async fn model_preupload_inner(
    db: &Db,
    headers: &HeaderMap,
    ns: &str,
    name: &str,
    input: ModelPreupload,
) -> ApiResult<Value> {
    let user = optional_auth(db, headers)
        .await?
        .ok_or(Code::UNAUTHORIZED)?;
    let _ = require_write_meta(db, &user, "model", ns, name).await?;
    if input.files.len() > 10_000 {
        return Err(Code::PAYLOAD_TOO_LARGE);
    }
    let mut files = Vec::new();
    for f in input.files {
        if !files::valid_path(&f.path) {
            return Err(Code::BAD_REQUEST);
        }
        let lower = f.path.to_ascii_lowercase();
        let lfs = f.size.unwrap_or(0) > 10 * 1024 * 1024
            || lower.ends_with(".safetensors")
            || lower.ends_with(".gguf")
            || lower.ends_with(".bin")
            || lower.ends_with(".pt")
            || lower.ends_with(".pth")
            || lower.ends_with(".onnx");
        files.push(json!({"path": f.path, "uploadMode": if lfs { "lfs" } else { "regular" }, "shouldIgnore": false}));
    }
    Ok(json!({"files": files}))
}

pub(super) async fn model_commit(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev)): Path<(String, String, String)>,
    body: Bytes,
) -> Response {
    match model_commit_inner(&db, &headers, &ns, &name, &rev, &body).await {
        Ok(v) => Json(v).into_response(),
        Err(c @ Code::CONFLICT) => hf_error(c, "Conflict", "Parent commit does not match"),
        Err(c) => hf_error(c, "CommitFailed", "Commit failed"),
    }
}

async fn model_commit_inner(
    db: &Db,
    headers: &HeaderMap,
    ns: &str,
    name: &str,
    rev: &str,
    body: &[u8],
) -> ApiResult<Value> {
    let user = optional_auth(db, headers)
        .await?
        .ok_or(Code::UNAUTHORIZED)?;
    let meta = require_write_meta(db, &user, "model", ns, name).await?;
    let branch = rev.strip_prefix("refs/heads/").unwrap_or(rev);
    if branch != "main" && rev != "main" {
        return Err(Code::BAD_REQUEST);
    }
    let model = format!("{ns}/{name}");
    let parent_snap = readable_snapshot(db, Some(&user), ns, name, None).await?;
    let parent = parent_snap
        .as_ref()
        .and_then(|s| s["manifest"]["commit"].as_str().map(String::from));
    let mut entries: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(p) = parent_snap.as_ref() {
        for f in p["manifest"]["files"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            if let Some(path) = f["path"].as_str() {
                entries.insert(path.to_string(), f);
            }
        }
    }
    let mut lines = body
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice::<Value>(l).map_err(|_| Code::BAD_REQUEST));
    let header = lines.next().ok_or(Code::BAD_REQUEST)??;
    if header["key"] != "header" {
        return Err(Code::BAD_REQUEST);
    }
    if let Some(expected) = header["value"]["parentCommit"].as_str() {
        if parent.as_deref() != Some(expected) {
            return Err(Code::CONFLICT);
        }
    }
    let mut seen = 0usize;
    for line in lines {
        let line = line?;
        let op = line["key"].as_str().ok_or(Code::BAD_REQUEST)?;
        let v = &line["value"];
        let path = v["path"].as_str().ok_or(Code::BAD_REQUEST)?.to_string();
        if !files::valid_path(&path) || path.contains('%') {
            return Err(Code::BAD_REQUEST);
        }
        seen += 1;
        if seen > 50_000 {
            return Err(Code::PAYLOAD_TOO_LARGE);
        }
        match op {
            "deletedFile" => {
                entries.remove(&path).ok_or(Code::NOT_FOUND)?;
            }
            "file" => {
                let content = v["content"].as_str().ok_or(Code::BAD_REQUEST)?;
                let bytes = match v["encoding"].as_str().unwrap_or("utf-8") {
                    "base64" => STANDARD.decode(content).map_err(|_| Code::BAD_REQUEST)?,
                    "utf-8" => content.as_bytes().to_vec(),
                    _ => return Err(Code::BAD_REQUEST),
                };
                if bytes.len() > 1024 * 1024 {
                    return Err(Code::PAYLOAD_TOO_LARGE);
                }
                let hash = persist_bytes(db, &bytes).await?;
                entries.insert(
                    path.clone(),
                    json!({"path": path, "size": bytes.len(), "sha256": hash, "oid": model_oid(&bytes)}),
                );
            }
            "lfsFile" => {
                if v["algo"].as_str() != Some("sha256") {
                    return Err(Code::BAD_REQUEST);
                }
                let oid = v["oid"]
                    .as_str()
                    .filter(|s| digest(s))
                    .ok_or(Code::BAD_REQUEST)?;
                let size = v["size"].as_u64().ok_or(Code::BAD_REQUEST)?;
                let repo_meta_val = repo_meta(db, "model", ns, name)
                    .await?
                    .ok_or(Code::NOT_FOUND)?;
                if !super::can_reference_lfs(db, Some(&user), &repo_meta_val, oid).await? {
                    return Err(Code::UNPROCESSABLE_ENTITY);
                }
                let file = storage::checked(db, oid, size).await?;
                drop(file);
                let pointer = format!(
                    "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n"
                );
                entries.insert(
                    path.clone(),
                    json!({
                        "path": path, "size": size, "sha256": oid,
                        "oid": model_oid(pointer.as_bytes()),
                        "lfs": {"oid": oid, "size": size, "pointerSize": pointer.len()}
                    }),
                );
            }
            _ => return Err(Code::BAD_REQUEST),
        }
    }
    if seen == 0 {
        return Err(Code::BAD_REQUEST);
    }
    let files: Vec<Value> = entries.into_values().collect();
    let data = json!([
        &model,
        &parent,
        &files,
        &user.name,
        header["value"]["summary"]
    ]);
    let commit = hex::encode(Sha1::digest(data.to_string().as_bytes()));
    let git_files = files.clone();
    let manifest = json!({
        "schema": "arsenal.model/1",
        "endpoint": format!("/{model}"),
        "model": model,
        "commit": commit,
        "files": files,
    });
    let manifest_bytes = serde_json::to_vec(&manifest).map_err(unavailable)?;
    let manifest_hash = sha(&manifest_bytes);
    let id = sha(format!("hub/{model}/{commit}"));
    if let Some(existing) = load(db, "modelSnapshots", &id).await? {
        if existing.1["sha256"] != manifest_hash.as_str() {
            return Err(Code::CONFLICT);
        }
    } else {
        let at = now();
        let snapshot = json!({
            "repository": format!("hub/{model}"),
            "path": model,
            "sha256": manifest_hash,
            "id": id,
            "manifest": manifest,
            "metadata": {},
            "state": "released",
            "created": at,
            "published": at,
            "imported_by": user.name,
            "decisions": [],
            "evidence": [],
        });
        save(db, "modelSnapshots", &id, &snapshot).await?;
    }
    // Touch repository updated timestamp and commit pointer.
    let _ = super::store::update(
        db,
        super::REPOS,
        &super::repo_key("model", ns, name),
        |old| {
            let mut m = old.unwrap_or(meta.clone());
            m["updated"] = json!(now());
            m["commit"] = json!(commit);
            Ok(m)
        },
    )
    .await;
    let summary = header["value"]["summary"].as_str().unwrap_or("commit");
    let _ =
        super::git::sync_snapshot_to_git(db, "model", ns, name, branch, &git_files, summary).await;
    let base = super::public_url(headers);
    Ok(json!({
        "commitOid": commit,
        "commitUrl": format!("{base}/{model}/commit/{commit}"),
        "hubUrl": format!("{base}/models/{model}"),
        "snapshot": id,
    }))
}

pub(super) async fn model_resolve(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev, path)): Path<(String, String, String, String)>,
    method: axum::http::Method,
) -> Response {
    match model_resolve_inner(&db, &headers, &ns, &name, &rev, &path, &method).await {
        Ok(r) => r,
        Err(c) => hf_error(c, "EntryNotFound", "File not found"),
    }
}

async fn model_resolve_inner(
    db: &Db,
    headers: &HeaderMap,
    ns: &str,
    name: &str,
    rev: &str,
    path: &str,
    method: &axum::http::Method,
) -> ApiResult<Response> {
    let user = optional_auth(db, headers).await?;
    let snap = readable_snapshot(db, user.as_ref(), ns, name, Some(rev))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    let f = snap["manifest"]["files"]
        .as_array()
        .and_then(|a| a.iter().find(|f| f["path"] == path))
        .cloned()
        .ok_or(Code::NOT_FOUND)?;
    let commit = snap["manifest"]["commit"].as_str().unwrap_or_default();
    let hash = f["sha256"]
        .as_str()
        .filter(|h| digest(h))
        .ok_or(Code::NOT_FOUND)?;
    let size = f["size"].as_u64().ok_or(Code::NOT_FOUND)?;
    let link_etag = if f["lfs"].is_object() {
        hash.to_string()
    } else {
        f["oid"].as_str().unwrap_or(hash).to_string()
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
    let (start, end) = match (range, headers.contains_key("range")) {
        (Some(r), _) => r,
        (None, true) => {
            let mut res = Response::builder()
                .status(Code::RANGE_NOT_SATISFIABLE)
                .header("content-range", format!("bytes */{size}"))
                .body(Body::empty())
                .map_err(unavailable)?;
            res.headers_mut()
                .insert("x-repo-commit", commit.parse().unwrap());
            return Ok(res);
        }
        (None, false) => (0, size.saturating_sub(1)),
    };
    let len = if size == 0 { 0 } else { end - start + 1 };
    let mut res = Response::builder()
        .status(if range.is_some() {
            Code::PARTIAL_CONTENT
        } else {
            Code::OK
        })
        .header("content-type", "application/octet-stream")
        .header(
            "content-disposition",
            format!(
                "attachment; filename=\"{}\"",
                path.rsplit('/').next().unwrap_or(path)
            ),
        )
        .header("content-length", len.to_string())
        .header("accept-ranges", "bytes")
        .header("x-repo-commit", commit)
        .header("etag", format!("\"{}\"", f["oid"].as_str().unwrap_or(hash)))
        .header("x-linked-etag", format!("\"{link_etag}\""))
        .header("x-linked-size", size.to_string())
        .header("x-checksum-sha256", hash);
    if let Some((a, b)) = range {
        res = res.header("content-range", format!("bytes {a}-{b}/{size}"));
    }
    let body = if *method == axum::http::Method::HEAD {
        Body::empty()
    } else {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let mut file = storage::checked(db, hash, size).await?;
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(unavailable)?;
        Body::from_stream(ReaderStream::with_capacity(file.take(len), 256 * 1024))
    };
    res.body(body).map_err(unavailable)
}

/// Persist a model snapshot built from files imported by a Git push.
pub(super) async fn sync_snapshot_files(
    db: &Db,
    ns: &str,
    name: &str,
    user: Option<&Identity>,
    files: Vec<Value>,
    summary: &str,
) -> ApiResult<String> {
    let model = format!("{ns}/{name}");
    let actor = user
        .map(|u| u.name.clone())
        .unwrap_or_else(|| ns.to_string());
    let data = json!([&model, &files, &actor, summary]);
    let commit = hex::encode(Sha1::digest(data.to_string().as_bytes()));
    let manifest = json!({
        "schema": "arsenal.model/1",
        "endpoint": format!("/{model}"),
        "model": model,
        "commit": commit,
        "files": files,
    });
    let manifest_hash = sha(serde_json::to_vec(&manifest).map_err(unavailable)?);
    let id = sha(format!("hub/{model}/{commit}"));
    if let Some(existing) = load(db, "modelSnapshots", &id).await? {
        if existing.1["sha256"] != manifest_hash.as_str() {
            return Err(Code::CONFLICT);
        }
    } else {
        let at = now();
        let snapshot = json!({
            "repository": format!("hub/{model}"),
            "path": model,
            "sha256": manifest_hash,
            "id": id,
            "manifest": manifest,
            "metadata": {},
            "state": "released",
            "created": at,
            "published": at,
            "imported_by": actor,
            "decisions": [],
            "evidence": [],
        });
        save(db, "modelSnapshots", &id, &snapshot).await?;
    }
    let _ = super::store::update(
        db,
        super::REPOS,
        &super::repo_key("model", ns, name),
        |old| {
            let mut m = old.unwrap_or_else(|| {
                json!({
                    "repository": format!("model/{ns}/{name}"), "path": format!("{ns}/{name}"),
                    "sha256": sha(super::repo_key("model", ns, name)), "type": "model",
                    "namespace": ns, "name": name, "visibility": "public", "owner": ns,
                    "created": now(), "tags": [], "gated": null
                })
            });
            m["updated"] = json!(now());
            m["commit"] = json!(commit);
            Ok(m)
        },
    )
    .await;
    Ok(commit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quant_names_are_recognised_in_paths() {
        assert_eq!(
            quant_from_path("tiny-llama-Q4_K_M.gguf").as_deref(),
            Some("Q4_K_M")
        );
        assert_eq!(quant_from_path("model.Q8_0.gguf").as_deref(), Some("Q8_0"));
        assert_eq!(quant_from_path("model-f16.gguf").as_deref(), Some("F16"));
        assert_eq!(quant_from_path("model.gguf"), None);
    }

    #[test]
    fn quants_group_files_by_quant() {
        let files = vec![
            json!({"path": "model-Q4_K_M-00001-of-00002.gguf", "size": 10}),
            json!({"path": "model-Q4_K_M-00002-of-00002.gguf", "size": 20}),
            json!({"path": "model-Q8_0.gguf", "size": 30}),
            json!({"path": "README.md", "size": 1}),
        ];
        let groups = group_quants(&files);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups["Q4_K_M"].len(), 2);
        assert_eq!(groups["Q8_0"].len(), 1);
    }

    #[test]
    fn model_card_front_matter_is_parsed() {
        let card = parse_card("---\nlicense: apache-2.0\nlibrary_name: transformers\npipeline_tag: text-generation\ntags:\n- chat\n- dutch\ndatasets:\n- acme/qa\n---\n# Title\n");
        assert_eq!(card["license"], "apache-2.0");
        assert_eq!(card["library"], "transformers");
        assert_eq!(card["task"], "text-generation");
        assert!(card["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == "dutch"));
        assert_eq!(card["datasets"][0], "acme/qa");
    }

    #[test]
    fn gguf_file_types_map_to_quant_names() {
        assert_eq!(gguf_quant_name(15), "Q4_K_M");
        assert_eq!(gguf_quant_name(7), "Q8_0");
        assert_eq!(gguf_quant_name(9999), "unknown");
    }
}
