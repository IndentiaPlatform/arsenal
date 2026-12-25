//! First-class datasets with a Hugging Face compatible API and a lightweight
//! Dataset Viewer. Metadata lives in IndentiaDB; bytes live in the model blob
//! store (filesystem or SeaweedFS).
use super::store::{list, load, save};
use super::{
    ensure_repo, now, optional_auth, persist_bytes, repo_meta, require_read_meta,
    require_write_meta, valid_repo,
};
use crate::db::{digest, sha, unavailable, ApiResult, Db};
use crate::models::storage;
use crate::{json, Code, Extension, Identity, Json, Router, State, Value};
use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::HeaderMap;
use axum::http::Method;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha1::{Digest as Sha1Digest, Sha1};
use std::collections::BTreeMap;
use tokio::io::AsyncReadExt;

const DATASETS: &str = "hubDatasets";
const REFS: &str = "hubDatasetRefs";

pub(super) fn router() -> Router<Db> {
    Router::new().route("/api/repos/create", post(repo_create))
}

pub(super) fn public_router() -> Router<Db> {
    Router::new()
        .route("/api/datasets", get(datasets_list))
        .route("/api/datasets/{ns}/{name}", get(dataset_info))
        .route(
            "/api/datasets/{ns}/{name}/revision/{rev}",
            get(dataset_info_rev),
        )
        .route("/api/datasets/{ns}/{name}/refs", get(dataset_refs))
        .route("/api/datasets/{ns}/{name}/tree/{rev}", get(dataset_tree))
        .route(
            "/api/datasets/{ns}/{name}/tree/{rev}/{*path}",
            get(dataset_tree_sub),
        )
        .route(
            "/api/datasets/{ns}/{name}/preupload/{rev}",
            post(dataset_preupload),
        )
        .route(
            "/api/datasets/{ns}/{name}/commit/{rev}",
            post(dataset_commit),
        )
        .route("/api/datasets/{ns}/{name}/parquet", get(dataset_parquet))
        .route(
            "/api/datasets/{ns}/{name}/parquet/{config}/{split}",
            get(dataset_parquet_split),
        )
        .route(
            "/api/datasets/{ns}/{name}/croissant",
            get(dataset_croissant),
        )
        .route(
            "/datasets/{ns}/{name}/resolve/{rev}/{*path}",
            get(dataset_resolve),
        )
        .route("/datasets-server/info", get(viewer_info))
        .route("/datasets-server/is-valid", get(viewer_is_valid))
        .route("/datasets-server/splits", get(viewer_splits))
        .route("/datasets-server/first-rows", get(viewer_first_rows))
        .route("/datasets-server/rows", get(viewer_rows))
        .route("/datasets-server/search", get(viewer_search))
        .route("/datasets-server/filter", get(viewer_filter))
        .route("/datasets-server/statistics", get(viewer_statistics))
        .route("/datasets-server/size", get(viewer_size))
        .route("/datasets-server/parquet", get(viewer_parquet))
        .route("/datasets-server/opt-in-out-urls", get(opt_in_out_urls))
        .route("/datasets-server/presidio-entities", get(presidio_entities))
}

fn git_blob_oid(bytes: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(format!("blob {}\0", bytes.len()));
    h.update(bytes);
    hex::encode(h.finalize())
}

fn commit_id(files: &[Value]) -> String {
    let mut arr: Vec<_> = files.iter().filter_map(|f| f["path"].as_str()).collect();
    arr.sort_unstable();
    let mut h = Sha1::new();
    h.update(arr.join("\0").as_bytes());
    for f in files {
        h.update(f["sha256"].as_str().unwrap_or("").as_bytes());
    }
    hex::encode(h.finalize())
}

fn ref_key(ns: &str, name: &str, r: &str) -> String {
    format!("datasets/{ns}/{name}/refs/{r}")
}

fn snapshot_key(ns: &str, name: &str, commit: &str) -> String {
    format!("datasets/{ns}/{name}/{commit}")
}

async fn ref_commit(db: &Db, ns: &str, name: &str, rev: &str) -> ApiResult<Option<String>> {
    if rev.len() == 40
        && rev
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && load(db, DATASETS, &snapshot_key(ns, name, rev))
            .await?
            .is_some()
    {
        return Ok(Some(rev.to_string()));
    }
    let key = ref_key(ns, name, rev);
    if let Some((_, r)) = load(db, REFS, &key).await? {
        return Ok(r["commit"].as_str().map(String::from));
    }
    let key = ref_key(ns, name, "main");
    Ok(load(db, REFS, &key)
        .await?
        .and_then(|(_, r)| r["commit"].as_str().map(String::from)))
}

async fn find_snapshot(
    db: &Db,
    user: Option<&Identity>,
    ns: &str,
    name: &str,
    rev: &str,
) -> ApiResult<Value> {
    let _ = require_read_meta(db, user, "dataset", ns, name).await?;
    let commit = ref_commit(db, ns, name, rev)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    let (_, s) = load(db, DATASETS, &snapshot_key(ns, name, &commit))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    Ok(s)
}

#[derive(serde::Deserialize)]
struct RepoCreate {
    #[serde(rename = "type", default)]
    rtype: String,
    name: String,
    #[serde(default, alias = "organization")]
    namespace: Option<String>,
    #[serde(default)]
    private: Option<bool>,
    #[serde(default)]
    visibility: Option<String>,
}

async fn repo_create(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(input): Json<RepoCreate>,
) -> ApiResult<Response> {
    let rtype = match input.rtype.as_str() {
        "" | "model" => "model",
        "dataset" => "dataset",
        _ => return Err(Code::BAD_REQUEST),
    };
    let ns = input.namespace.clone().unwrap_or_else(|| user.name.clone());
    let name = input.name.clone();
    if !valid_repo(rtype, &ns, &name) {
        return Err(Code::BAD_REQUEST);
    }
    let existed = repo_meta(&db, rtype, &ns, &name).await?.is_some();
    if !existed {
        let mut meta = ensure_repo(&db, &user, rtype, &ns, &name).await?;
        if let Some(private) = input.private {
            meta["visibility"] = json!(if private { "private" } else { "public" });
        }
        if let Some(v) = input.visibility {
            if matches!(v.as_str(), "public" | "internal" | "private") {
                meta["visibility"] = json!(v);
            }
        }
        save(
            &db,
            super::REPOS,
            &super::repo_key(rtype, &ns, &name),
            &meta,
        )
        .await?;
        if rtype == "dataset" {
            let commit = commit_id(&[]);
            let snap = json!({
                "repository": format!("datasets/{ns}/{name}"), "path": format!("{ns}/{name}"),
                "sha256": sha(commit.clone()), "ns": ns, "name": name, "commit": commit,
                "parent": null, "files": [], "created": now(), "metadata": {"configs":{"default":{"splits":{}}}},
            });
            save(&db, DATASETS, &snapshot_key(&ns, &name, &commit), &snap).await?;
            let r = json!({"repository": format!("datasets/{ns}/{name}"), "path": "main", "sha256": sha(format!("{ns}/{name}/main")), "ref": "main", "commit": commit});
            save(&db, REFS, &ref_key(&ns, &name, "main"), &r).await?;
        }
    }
    let status = if existed { Code::CONFLICT } else { Code::OK };
    Ok((
        status,
        Json(json!({"url": format!("https://huggingface.co/{rtype}s/{ns}/{name}")})),
    )
        .into_response())
}

async fn datasets_list(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let mut out = Vec::new();
    let needle = q.get("search").map(|s| s.to_ascii_lowercase());
    for meta in super::repo_records(&db).await? {
        if meta["type"] != "dataset" {
            continue;
        }
        if !super::can_read(&db, user.as_ref(), &meta).await? {
            continue;
        }
        let id = meta["path"].as_str().unwrap_or_default().to_string();
        if needle
            .as_deref()
            .is_some_and(|n| !id.to_ascii_lowercase().contains(n))
        {
            continue;
        }
        let commit = ref_commit(
            &db,
            meta["namespace"].as_str().unwrap_or_default(),
            meta["name"].as_str().unwrap_or_default(),
            "main",
        )
        .await?
        .unwrap_or_default();
        out.push(json!({
            "id": id,
            "author": meta["namespace"],
            "sha": commit,
            "lastModified": meta["updated"],
            "private": meta["visibility"] == "private",
            "disabled": false,
            "gated": meta["gated"].is_object(),
            "downloads": 0,
            "likes": 0,
            "tags": meta["tags"],
            "cardData": {"license": meta["license"], "task_categories": meta["task"]},
        }));
    }
    Ok(Json(Value::Array(out)))
}

async fn dataset_info(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    let user = optional_auth(&db, &headers).await?;
    dataset_info_impl(&db, user.as_ref(), &ns, &name, None).await
}

async fn dataset_info_rev(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let user = optional_auth(&db, &headers).await?;
    dataset_info_impl(&db, user.as_ref(), &ns, &name, Some(&rev)).await
}

async fn dataset_info_impl(
    db: &Db,
    user: Option<&Identity>,
    ns: &str,
    name: &str,
    rev: Option<&str>,
) -> ApiResult<Response> {
    let meta = repo_meta(db, "dataset", ns, name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if !super::can_read(db, user, &meta).await? {
        return Ok(
            super::hf_error(Code::UNAUTHORIZED, "GatedRepo", "Authentication required")
                .into_response(),
        );
    }
    if meta["gated"].is_object() {
        let allowed = match user {
            Some(u) => super::gated_allowed(db, &meta, &u.name).await?,
            None => false,
        };
        if !allowed {
            return Ok(super::hf_error(
                Code::FORBIDDEN,
                "GatedRepo",
                "Gated dataset; request access",
            )
            .into_response());
        }
    }
    let s = match rev {
        Some(r) => find_snapshot(db, user, ns, name, r).await?,
        None => {
            let commit = ref_commit(db, ns, name, "main")
                .await?
                .ok_or(Code::NOT_FOUND)?;
            let (_, s) = load(db, DATASETS, &snapshot_key(ns, name, &commit))
                .await?
                .ok_or(Code::NOT_FOUND)?;
            s
        }
    };
    let siblings: Vec<_> = s["files"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|f| json!({"rfilename": f["path"], "size": f["size"], "blobId": f["oid"], "oid": f["oid"]}))
        .collect();
    let commit = s["commit"].as_str().unwrap_or_default();
    let body = json!({
        "id": format!("datasets/{ns}/{name}"),
        "modelId": null,
        "datasetId": format!("{ns}/{name}"),
        "author": ns,
        "sha": commit,
        "lastModified": s["created"],
        "private": meta["visibility"] == "private",
        "disabled": false,
        "gated": meta["gated"].is_object(),
        "downloads": 0,
        "likes": 0,
        "tags": meta["tags"],
        "cardData": {"license": meta["license"], "task_categories": meta["task"]},
        "siblings": siblings,
        "configs": s["metadata"]["configs"],
    });
    let mut res = Json(body).into_response();
    res.headers_mut().insert(
        "x-repo-commit",
        commit.parse().unwrap_or_else(|_| "".parse().unwrap()),
    );
    Ok(res)
}

async fn dataset_refs(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let _ = require_read_meta(&db, user.as_ref(), "dataset", &ns, &name).await?;
    let mut branches = Vec::new();
    for (_, r) in list(&db, REFS).await? {
        if r["repository"] == format!("datasets/{ns}/{name}") && r["path"] == "main" {
            branches.push(json!({"name": r["ref"], "ref": format!("refs/heads/{}", r["ref"].as_str().unwrap_or("main")), "targetCommit": r["commit"]}));
        }
    }
    Ok(Json(
        json!({"branches": branches, "tags": [], "converts": []}),
    ))
}

async fn dataset_tree(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev)): Path<(String, String, String)>,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    dataset_tree_impl(&db, user.as_ref(), &ns, &name, &rev, "", &q).await
}

async fn dataset_tree_sub(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev, path)): Path<(String, String, String, String)>,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    dataset_tree_impl(&db, user.as_ref(), &ns, &name, &rev, &path, &q).await
}

async fn dataset_tree_impl(
    db: &Db,
    user: Option<&Identity>,
    ns: &str,
    name: &str,
    rev: &str,
    sub: &str,
    q: &BTreeMap<String, String>,
) -> ApiResult<Json<Value>> {
    let s = find_snapshot(db, user, ns, name, rev).await?;
    let recursive = q.get("recursive").is_some_and(|v| v == "true" || v == "1");
    let prefix = if sub.is_empty() {
        String::new()
    } else {
        format!("{}/", sub.trim_matches('/'))
    };
    let mut entries = Vec::new();
    let mut dirs = std::collections::BTreeSet::new();
    for f in s["files"].as_array().cloned().unwrap_or_default() {
        let path = f["path"].as_str().unwrap_or_default();
        if !path.starts_with(&prefix) {
            continue;
        }
        let rest = &path[prefix.len()..];
        if recursive || !rest.contains('/') {
            entries.push(json!({"type": "file", "path": path, "size": f["size"], "oid": f["oid"]}));
        } else {
            let dir = rest.split('/').next().unwrap_or_default();
            dirs.insert(format!("{prefix}{dir}"));
        }
    }
    for d in dirs {
        entries.push(json!({"type": "directory", "path": d}));
    }
    Ok(Json(json!(entries)))
}

#[derive(serde::Deserialize)]
struct Preupload {
    files: Vec<PreFile>,
}
#[derive(serde::Deserialize)]
struct PreFile {
    path: String,
    #[serde(default)]
    size: Option<u64>,
}
async fn dataset_preupload(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev)): Path<(String, String, String)>,
    Json(input): Json<Preupload>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers)
        .await?
        .ok_or(Code::UNAUTHORIZED)?;
    let _ = require_write_meta(&db, &user, "dataset", &ns, &name).await?;
    let mut files = Vec::new();
    for f in input.files {
        if !crate::files::valid_path(&f.path) {
            return Err(Code::BAD_REQUEST);
        }
        let mode = if f.path.ends_with(".safetensors")
            || f.path.ends_with(".gguf")
            || f.size.unwrap_or(0) > 1024 * 1024
        {
            "lfs"
        } else {
            "regular"
        };
        files.push(json!({"path": f.path, "uploadMode": mode, "shouldIgnore": false}));
    }
    let _ = rev;
    Ok(Json(json!({"files": files})))
}

async fn dataset_commit(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, rev)): Path<(String, String, String)>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers)
        .await?
        .ok_or(Code::UNAUTHORIZED)?;
    let _ = require_write_meta(&db, &user, "dataset", &ns, &name).await?;
    if rev != "main" && !rev.starts_with("refs/") {
        return Err(Code::BAD_REQUEST);
    }
    let branch = rev.strip_prefix("refs/heads/").unwrap_or(&rev);
    let parent = ref_commit(&db, &ns, &name, branch).await?;
    let mut files: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(p) = parent.as_deref() {
        if let Some((_, s)) = load(&db, DATASETS, &snapshot_key(&ns, &name, p)).await? {
            for f in s["files"].as_array().cloned().unwrap_or_default() {
                if let Some(path) = f["path"].as_str() {
                    files.insert(path.to_string(), f);
                }
            }
        }
    }
    let mut lines = body
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice::<Value>(l).map_err(|_| Code::BAD_REQUEST));
    let header = lines.next().ok_or(Code::BAD_REQUEST)??;
    let mut parent_expected: Option<String> = None;
    if let Some(pc) = header["value"]["parentCommit"].as_str() {
        parent_expected = Some(pc.to_string());
    }
    if let Some(expected) = parent_expected {
        if parent.as_deref() != Some(expected.as_str()) {
            return Err(Code::CONFLICT);
        }
    }
    let mut seen = 0;
    for line in lines {
        let line = line?;
        let op = line["key"].as_str().ok_or(Code::BAD_REQUEST)?;
        let v = &line["value"];
        let path = v["path"].as_str().ok_or(Code::BAD_REQUEST)?.to_string();
        if !crate::files::valid_path(&path) {
            return Err(Code::BAD_REQUEST);
        }
        seen += 1;
        if op == "deletedFile" {
            files.remove(&path).ok_or(Code::NOT_FOUND)?;
        } else if op == "file" {
            let content = v["content"].as_str().ok_or(Code::BAD_REQUEST)?;
            let bytes = match v["encoding"].as_str().unwrap_or("utf-8") {
                "base64" => STANDARD.decode(content).map_err(|_| Code::BAD_REQUEST)?,
                "utf-8" => content.as_bytes().to_vec(),
                _ => return Err(Code::BAD_REQUEST),
            };
            if bytes.len() > 1024 * 1024 {
                return Err(Code::PAYLOAD_TOO_LARGE);
            }
            let hash = persist_bytes(&db, &bytes).await?;
            files.insert(
                path.clone(),
                json!({"path": path, "size": bytes.len(), "sha256": hash, "oid": git_blob_oid(&bytes)}),
            );
        } else if op == "lfsFile" {
            if v["algo"].as_str() != Some("sha256") {
                return Err(Code::BAD_REQUEST);
            }
            let oid = v["oid"]
                .as_str()
                .filter(|s| digest(s))
                .ok_or(Code::BAD_REQUEST)?;
            let size = v["size"].as_u64().ok_or(Code::BAD_REQUEST)?;
            let meta = repo_meta(&db, "dataset", &ns, &name)
                .await?
                .ok_or(Code::NOT_FOUND)?;
            if !super::can_reference_lfs(&db, Some(&user), &meta, oid).await? {
                return Err(Code::UNPROCESSABLE_ENTITY);
            }
            let file = storage::checked(&db, oid, size).await?;
            drop(file);
            let pointer = format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n"
            );
            files.insert(
                path.clone(),
                json!({"path": path, "size": size, "sha256": oid, "oid": git_blob_oid(pointer.as_bytes()), "lfs": {"oid": oid, "size": size}}),
            );
        } else {
            return Err(Code::BAD_REQUEST);
        }
    }
    if seen == 0 {
        return Err(Code::BAD_REQUEST);
    }
    let entries: Vec<Value> = files.into_values().collect();
    let commit = commit_id(&entries);
    let meta = analyze_dataset(&db, &entries).await?;
    let snap = json!({
        "repository": format!("datasets/{ns}/{name}"), "path": format!("{ns}/{name}"),
        "sha256": sha(commit.clone()), "ns": ns, "name": name, "commit": commit,
        "parent": parent, "files": entries, "created": now(), "metadata": meta,
    });
    save(&db, DATASETS, &snapshot_key(&ns, &name, &commit), &snap).await?;
    let r = json!({"repository": format!("datasets/{ns}/{name}"), "path": "main", "sha256": sha(format!("{ns}/{name}/{branch}")), "ref": branch, "commit": commit});
    save(&db, REFS, &ref_key(&ns, &name, branch), &r).await?;
    let summary = header["value"]["summary"].as_str().unwrap_or("commit");
    let _ = super::git::sync_snapshot_to_git(
        &db,
        "dataset",
        &ns,
        &name,
        branch,
        snap["files"].as_array().map(Vec::as_slice).unwrap_or(&[]),
        summary,
    )
    .await;
    let base = super::public_url(&headers);
    Ok(Json(
        json!({"commitOid": commit, "commitUrl": format!("{base}/datasets/{ns}/{name}/commit/{commit}")}),
    ))
}

fn split_name(path: &str) -> String {
    let stem = path.rsplit('/').next().unwrap_or(path);
    let stem = stem.split('.').next().unwrap_or(stem).to_ascii_lowercase();
    let tokens: Vec<&str> = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let has = |needle: &str| tokens.contains(&needle);
    if has("train") || has("training") {
        return "train".into();
    }
    if has("valid") || has("val") || has("validation") || has("dev") {
        return "validation".into();
    }
    if has("test") || has("testing") {
        return "test".into();
    }
    if path.starts_with("data/") || path.contains("/data/") {
        "train".into()
    } else {
        stem
    }
}

fn data_kind(path: &str) -> Option<&'static str> {
    let p = path.to_ascii_lowercase();
    if p.ends_with(".csv") {
        Some("csv")
    } else if p.ends_with(".tsv") {
        Some("tsv")
    } else if p.ends_with(".jsonl") || p.ends_with(".ndjson") {
        Some("jsonl")
    } else if p.ends_with(".json") {
        Some("json")
    } else if p.ends_with(".txt") {
        Some("text")
    } else {
        None
    }
}

async fn analyze_dataset(db: &Db, files: &[Value]) -> ApiResult<Value> {
    let mut splits: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut info = BTreeMap::new();
    for f in files {
        let Some(path) = f["path"].as_str() else {
            continue;
        };
        let Some(kind) = data_kind(path) else {
            continue;
        };
        let split = split_name(path);
        splits
            .entry(split.clone())
            .or_default()
            .push(path.to_string());
        if !info.contains_key(&split) {
            let rows: u64 = count_rows(db, f, kind).await.unwrap_or_default();
            info.insert(
                split.clone(),
                json!({"num_rows": rows, "num_bytes": f["size"], "format": kind}),
            );
        }
    }
    let mut config = BTreeMap::new();
    for (split, files) in splits {
        config.insert(
            split.clone(),
            json!({"files": files, "num_rows": info.get(&split).and_then(|v| v["num_rows"].as_u64()).unwrap_or(0), "num_bytes": info.get(&split).and_then(|v| v["num_bytes"].as_u64()).unwrap_or(0)}),
        );
    }
    Ok(json!({"configs": {"default": {"splits": config}}}))
}

async fn read_file_bytes(db: &Db, f: &Value, max: usize) -> ApiResult<Vec<u8>> {
    let hash = f["sha256"]
        .as_str()
        .filter(|s| digest(s))
        .ok_or(Code::SERVICE_UNAVAILABLE)?;
    let size = f["size"].as_u64().ok_or(Code::SERVICE_UNAVAILABLE)?;
    let mut file = storage::checked(db, hash, size).await?;
    let mut buf = Vec::new();
    if size as usize > max {
        use tokio::io::AsyncReadExt;
        let mut limited = (&mut file).take(max as u64);
        limited.read_to_end(&mut buf).await.map_err(unavailable)?;
    } else {
        file.read_to_end(&mut buf).await.map_err(unavailable)?;
    }
    Ok(buf)
}

async fn count_rows(db: &Db, f: &Value, kind: &str) -> ApiResult<u64> {
    let bytes = read_file_bytes(db, f, 32 * 1024 * 1024).await?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(match kind {
        "csv" | "tsv" => text.lines().count().saturating_sub(1) as u64,
        "text" => text.lines().count() as u64,
        "jsonl" => text.lines().filter(|l| !l.trim().is_empty()).count() as u64,
        "json" => serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.as_array().map(|a| a.len() as u64))
            .unwrap_or(0),
        _ => 0,
    })
}

async fn dataset_resolve(
    State(db): State<Db>,
    Path((ns, name, rev, path)): Path<(String, String, String, String)>,
    method: Method,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let user = optional_auth(&db, &headers).await?;
    let s = find_snapshot(&db, user.as_ref(), &ns, &name, &rev).await?;
    let commit = s["commit"].as_str().unwrap_or_default().to_string();
    let f = s["files"]
        .as_array()
        .and_then(|a| a.iter().find(|f| f["path"] == path.as_str()))
        .cloned()
        .ok_or(Code::NOT_FOUND)?;
    let mut res = serve_file(&db, &f, &method, &headers).await?;
    if let Ok(v) = commit.parse() {
        res.headers_mut().insert("x-repo-commit", v);
    }
    Ok(res)
}

async fn serve_file(
    db: &Db,
    f: &Value,
    method: &Method,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let hash = f["sha256"]
        .as_str()
        .filter(|h| digest(h))
        .ok_or(Code::SERVICE_UNAVAILABLE)?;
    let size = f["size"].as_u64().ok_or(Code::SERVICE_UNAVAILABLE)?;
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
    let mut file = storage::checked(db, hash, size).await?;
    let (start, end) = range.unwrap_or((0, size.saturating_sub(1)));
    let len = if size == 0 { 0 } else { end - start + 1 };
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let _ = file.seek(std::io::SeekFrom::Start(start)).await;
    let mut buf = vec![0u8; len as usize];
    if *method != Method::HEAD && len > 0 {
        file.read_exact(&mut buf).await.map_err(unavailable)?;
    }
    let body = if *method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(buf)
    };
    let status = if range.is_some() {
        Code::PARTIAL_CONTENT
    } else {
        Code::OK
    };
    let mut res = Response::builder()
        .status(status)
        .header("content-length", len.to_string())
        .header("accept-ranges", "bytes")
        .header("etag", format!("\"{hash}\""))
        .header("x-linked-etag", format!("\"{hash}\""))
        .header("x-linked-size", size.to_string())
        .header("content-type", "application/octet-stream")
        .body(body)
        .map_err(unavailable)?;
    if let Some((a, b)) = range {
        res.headers_mut().insert(
            "content-range",
            format!("bytes {a}-{b}/{size}")
                .parse()
                .map_err(|_| unavailable(()))?,
        );
    }
    Ok(res)
}

async fn dataset_parquet(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let s = find_snapshot(&db, user.as_ref(), &ns, &name, "main").await?;
    Ok(Json(
        json!({"parquet_files": [], "partial": false, "pending": [], "failed": [], "dataset": format!("{ns}/{name}"), "commit": s["commit"]}),
    ))
}
async fn dataset_parquet_split(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name, config, split)): Path<(String, String, String, String)>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let s = find_snapshot(&db, user.as_ref(), &ns, &name, "main").await?;
    Ok(Json(
        json!({"parquet_files": [], "partial": false, "pending": [], "failed": [], "config": config, "split": split, "commit": s["commit"]}),
    ))
}

async fn dataset_croissant(
    State(db): State<Db>,
    headers: HeaderMap,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let meta = require_read_meta(&db, user.as_ref(), "dataset", &ns, &name).await?;
    let s = find_snapshot(&db, user.as_ref(), &ns, &name, "main").await?;
    let files: Vec<_> = s["files"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|f| f["path"].as_str())
        .filter(|p| p.ends_with(".csv") || p.ends_with(".jsonl") || p.ends_with(".json"))
        .map(|p| json!({"@type": "cr:FileObject", "name": p, "contentUrl": format!("/datasets/{ns}/{name}/resolve/main/{p}")}))
        .collect();
    Ok(Json(json!({
        "@context": {"@vocab": "https://schema.org/", "cr": "http://mlcommons.org/croissant/"},
        "@type": "cr:Dataset", "name": meta["path"], "description": meta["description"],
        "license": meta["license"], "distribution": files
    })))
}

// ------------------------------------------------------------ dataset viewer

#[derive(serde::Deserialize)]
pub(super) struct ViewerQuery {
    dataset: String,
    #[serde(default)]
    config: Option<String>,
    #[serde(default)]
    split: Option<String>,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    length: Option<usize>,
    #[serde(default)]
    where_: Option<String>,
    #[serde(rename = "where", default)]
    where_clause: Option<String>,
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    orderby: Option<String>,
    #[serde(default)]
    query: Option<String>,
}

struct DatasetData {
    config: String,
    split: String,
    columns: Vec<String>,
    rows: Vec<BTreeMap<String, Value>>,
}

fn parse_dataset_id(id: &str) -> ApiResult<(String, String)> {
    let id = id.trim_start_matches("datasets/");
    let (ns, name) = id.split_once('/').ok_or(Code::BAD_REQUEST)?;
    Ok((ns.to_string(), name.to_string()))
}

async fn load_rows(db: &Db, user: Option<&Identity>, q: &ViewerQuery) -> ApiResult<DatasetData> {
    let (ns, name) = parse_dataset_id(&q.dataset)?;
    let s = find_snapshot(db, user, &ns, &name, "main").await?;
    let config = q.config.clone().unwrap_or_else(|| "default".into());
    let split = q.split.clone().unwrap_or_else(|| "train".into());
    let files = s["files"].as_array().cloned().unwrap_or_default();
    let mut selected: Vec<Value> = files
        .iter()
        .filter(|f| {
            f["path"].as_str().is_some_and(|p| {
                data_kind(p).is_some() && (split_name(p) == split || files.len() == 1)
            })
        })
        .cloned()
        .collect();
    if selected.is_empty() {
        selected = files
            .into_iter()
            .filter(|f| f["path"].as_str().is_some_and(|p| data_kind(p).is_some()))
            .collect();
    }
    if selected.is_empty() {
        return Ok(DatasetData {
            config,
            split,
            columns: vec![],
            rows: vec![],
        });
    }
    let mut columns: Vec<String> = Vec::new();
    let mut rows = Vec::new();
    for f in selected {
        let kind = data_kind(f["path"].as_str().unwrap_or_default()).ok_or(Code::BAD_REQUEST)?;
        let bytes = read_file_bytes(db, &f, 16 * 1024 * 1024).await?;
        let text = String::from_utf8_lossy(&bytes);
        match kind {
            "csv" | "tsv" => {
                let delim = if kind == "tsv" { b'\t' } else { b',' };
                let mut rdr = csv::ReaderBuilder::new()
                    .delimiter(delim)
                    .has_headers(true)
                    .flexible(true)
                    .from_reader(text.as_bytes());
                let headers: Vec<String> = rdr
                    .headers()
                    .map_err(|_| Code::BAD_REQUEST)?
                    .iter()
                    .map(String::from)
                    .collect();
                if columns.is_empty() {
                    columns = headers.clone();
                }
                for rec in rdr.records() {
                    let rec = rec.map_err(|_| Code::BAD_REQUEST)?;
                    let mut row = BTreeMap::new();
                    for (i, h) in headers.iter().enumerate() {
                        row.insert(h.clone(), json!(rec.get(i).unwrap_or("")));
                    }
                    rows.push(row);
                }
            }
            "jsonl" => {
                for line in text.lines().filter(|l| !l.trim().is_empty()) {
                    let v: Value = serde_json::from_str(line).map_err(|_| Code::BAD_REQUEST)?;
                    if let Some(obj) = v.as_object() {
                        if columns.is_empty() {
                            columns = obj.keys().cloned().collect();
                        }
                        let mut row = BTreeMap::new();
                        for c in &columns {
                            row.insert(c.clone(), obj.get(c).cloned().unwrap_or(Value::Null));
                        }
                        rows.push(row);
                    }
                }
            }
            "json" => {
                let v: Value = serde_json::from_str(&text).map_err(|_| Code::BAD_REQUEST)?;
                if let Some(arr) = v.as_array() {
                    for item in arr {
                        if let Some(obj) = item.as_object() {
                            if columns.is_empty() {
                                columns = obj.keys().cloned().collect();
                            }
                            let mut row = BTreeMap::new();
                            for c in &columns {
                                row.insert(c.clone(), obj.get(c).cloned().unwrap_or(Value::Null));
                            }
                            rows.push(row);
                        }
                    }
                }
            }
            "text" => {
                columns = vec!["text".into()];
                for line in text.lines() {
                    let mut row = BTreeMap::new();
                    row.insert("text".into(), json!(line));
                    rows.push(row);
                }
            }
            _ => {}
        }
    }
    Ok(DatasetData {
        config,
        split,
        columns,
        rows,
    })
}

fn features_json(d: &DatasetData) -> Value {
    let mut feats = Vec::new();
    for (i, c) in d.columns.iter().enumerate() {
        let typ = d
            .rows
            .iter()
            .find_map(|r| r.get(c))
            .map(|v| match v {
                Value::Number(n) if n.is_i64() || n.is_u64() => "int64",
                Value::Number(_) => "float64",
                Value::Bool(_) => "bool",
                _ => "string",
            })
            .unwrap_or("string");
        feats.push(json!({"feature_idx": i, "name": c, "type": {"dtype": typ, "_type": "Value"}}));
    }
    Value::Array(feats)
}

fn truncate_cell(v: &Value) -> Value {
    match v {
        Value::String(s) if s.len() > 4096 => json!(format!("{}…", &s[..4096])),
        other => other.clone(),
    }
}

fn matches_search(row: &BTreeMap<String, Value>, terms: &[String]) -> bool {
    terms.iter().all(|t| {
        row.values().any(|v| match v {
            Value::String(s) => s.to_ascii_lowercase().contains(&t.to_ascii_lowercase()),
            other => other
                .to_string()
                .to_ascii_lowercase()
                .contains(&t.to_ascii_lowercase()),
        })
    })
}

fn snap_splits(s: &Value, dataset: &str, config_filter: Option<&str>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(configs) = s["metadata"]["configs"].as_object() {
        for (cname, cval) in configs {
            if config_filter.is_some_and(|f| f != cname.as_str()) {
                continue;
            }
            if let Some(splits) = cval["splits"].as_object() {
                for (split, info) in splits {
                    out.push(json!({
                        "dataset": dataset,
                        "config": cname,
                        "split": split,
                        "num_rows": info["num_rows"].as_u64().unwrap_or(0),
                        "num_bytes": info["num_bytes"].as_u64().unwrap_or(0),
                    }));
                }
            }
        }
    }
    if out.is_empty() {
        let config = config_filter.unwrap_or("default");
        out.push(json!({"dataset": dataset, "config": config, "split": "train", "num_rows": 0, "num_bytes": 0}));
    }
    out
}

async fn snapshot_splits(
    db: &Db,
    user: Option<&Identity>,
    dataset: &str,
    config: Option<&str>,
) -> ApiResult<Vec<Value>> {
    let (ns, name) = parse_dataset_id(dataset)?;
    let s = match db_snapshot(db, user, &ns, &name).await {
        Ok(s) => s,
        Err(_) => {
            return Ok(snap_splits(&json!({}), dataset, config));
        }
    };
    Ok(snap_splits(&s, dataset, config))
}

async fn db_snapshot(db: &Db, user: Option<&Identity>, ns: &str, name: &str) -> ApiResult<Value> {
    let _ = require_read_meta(db, user, "dataset", ns, name).await?;
    let commit = ref_commit(db, ns, name, "main")
        .await?
        .ok_or(Code::NOT_FOUND)?;
    let (_, s) = load(db, DATASETS, &snapshot_key(ns, name, &commit))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    Ok(s)
}

async fn viewer_info(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    let splits = snapshot_splits(&db, user.as_ref(), &q.dataset, Some(&d.config))
        .await
        .unwrap_or_else(|_| snap_splits(&json!({}), &q.dataset, Some(&d.config)));
    Ok(Json(
        json!({"dataset_info": {"dataset": q.dataset, "config": d.config, "splits": splits, "features": features_json(&d), "pending": [], "failed": [], "partial": false}}),
    ))
}

async fn viewer_is_valid(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    Ok(Json(
        json!({"preview": true, "viewer": true, "progress": 1.0, "partial": false, "dataset": q.dataset, "config": d.config, "split": d.split, "num_rows": d.rows.len()}),
    ))
}

async fn viewer_splits(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let splits = snapshot_splits(&db, user.as_ref(), &q.dataset, q.config.as_deref()).await?;
    Ok(Json(json!({"splits": splits})))
}

fn rows_payload(
    d: &DatasetData,
    dataset: &str,
    offset: usize,
    length: usize,
    rows: Vec<BTreeMap<String, Value>>,
) -> Value {
    let out: Vec<_> = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            let row: serde_json::Map<String, Value> = row
                .into_iter()
                .map(|(k, v)| (k, truncate_cell(&v)))
                .collect();
            json!({"row_idx": offset + i, "row": row, "truncated_cells": []})
        })
        .collect();
    json!({
        "features": features_json(d),
        "rows": out,
        "num_rows_total": d.rows.len(),
        "num_rows_per_page": length,
        "partial": false,
        "dataset": dataset,
        "config": d.config,
        "split": d.split,
    })
}

async fn viewer_first_rows(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    let len = q.length.unwrap_or(100).min(100);
    let rows = d.rows.iter().take(len).cloned().collect();
    Ok(Json(rows_payload(&d, &q.dataset, 0, len, rows)))
}

async fn viewer_rows(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    let offset = q.offset.unwrap_or(0);
    let length = q.length.unwrap_or(100).min(100);
    let rows = d.rows.iter().skip(offset).take(length).cloned().collect();
    Ok(Json(rows_payload(&d, &q.dataset, offset, length, rows)))
}

async fn viewer_search(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    let query = q.query.clone().or(q.search.clone()).unwrap_or_default();
    let terms: Vec<_> = query.split_whitespace().map(String::from).collect();
    let matched: Vec<_> = d
        .rows
        .iter()
        .filter(|r| terms.is_empty() || matches_search(r, &terms))
        .cloned()
        .collect();
    let offset = q.offset.unwrap_or(0);
    let length = q.length.unwrap_or(100).min(100);
    let page: Vec<_> = matched.iter().skip(offset).take(length).cloned().collect();
    let mut out = rows_payload(&d, &q.dataset, offset, length, page);
    out["num_rows_total"] = json!(matched.len());
    Ok(Json(out))
}

async fn viewer_filter(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    let clause = q
        .where_clause
        .clone()
        .or(q.where_.clone())
        .unwrap_or_default();
    let mut rows = d.rows.clone();
    if !clause.trim().is_empty() {
        // Simple equality/contains filter: "column = 'value'" / column LIKE '%x%'
        let c = clause.trim();
        let (col, op, val) = if let Some((a, b)) = c.split_once("!=") {
            (
                a.trim().trim_matches('"'),
                "!=",
                b.trim().trim_matches('\'').trim_matches('"'),
            )
        } else if let Some((a, b)) = c.split_once("<>") {
            (
                a.trim().trim_matches('"'),
                "!=",
                b.trim().trim_matches('\'').trim_matches('"'),
            )
        } else if let Some((a, b)) = c.split_once(" LIKE ").or_else(|| c.split_once(" like ")) {
            (
                a.trim().trim_matches('"'),
                "like",
                b.trim().trim_matches('\'').trim_matches('"'),
            )
        } else if let Some((a, b)) = c.split_once('=') {
            (
                a.trim().trim_matches('"'),
                "=",
                b.trim().trim_matches('\'').trim_matches('"'),
            )
        } else {
            ("", "=", "")
        };
        if !col.is_empty() {
            rows.retain(|r| {
                let got = r
                    .get(col)
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default();
                match op {
                    "=" => got == val,
                    "!=" => got != val,
                    "like" => {
                        let p = val.trim_matches('%').to_ascii_lowercase();
                        got.to_ascii_lowercase().contains(&p)
                    }
                    _ => true,
                }
            });
        }
    }
    if let Some(order) = q.orderby.as_deref() {
        let (col, desc) = order
            .split_once(' ')
            .map(|(c, d)| (c.trim().trim_matches('"'), d.eq_ignore_ascii_case("desc")))
            .unwrap_or((order.trim().trim_matches('"'), false));
        rows.sort_by(|a, b| {
            let av = a.get(col).map(Value::to_string).unwrap_or_default();
            let bv = b.get(col).map(Value::to_string).unwrap_or_default();
            if desc {
                bv.cmp(&av)
            } else {
                av.cmp(&bv)
            }
        });
    }
    let offset = q.offset.unwrap_or(0);
    let length = q.length.unwrap_or(100).min(100);
    let page: Vec<_> = rows.iter().skip(offset).take(length).cloned().collect();
    let mut out = rows_payload(&d, &q.dataset, offset, length, page);
    out["num_rows_total"] = json!(rows.len());
    Ok(Json(out))
}

async fn viewer_statistics(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    let mut stats = Vec::new();
    for c in &d.columns {
        let mut nulls = 0u64;
        let mut uniq = std::collections::BTreeSet::new();
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut sum = 0.0f64;
        let mut n = 0u64;
        for r in &d.rows {
            match r.get(c) {
                None | Some(Value::Null) => nulls += 1,
                Some(Value::Number(num)) => {
                    if let Some(f) = num.as_f64() {
                        n += 1;
                        min = min.min(f);
                        max = max.max(f);
                        sum += f;
                        uniq.insert(num.to_string());
                    }
                }
                Some(Value::String(s)) => {
                    n += 1;
                    uniq.insert(s.clone());
                }
                Some(v) => {
                    n += 1;
                    uniq.insert(v.to_string());
                }
            }
        }
        let mean = if n > 0 { sum / n as f64 } else { 0.0 };
        stats.push(json!({
            "column_name": c, "column_type": "Value('string')",
            "column_statistics": {
                "nan_count": 0, "null_count": nulls,
                "min": if n > 0 && min.is_finite() { json!(min) } else { Value::Null },
                "max": if n > 0 && max.is_finite() { json!(max) } else { Value::Null },
                "mean": if n > 0 && mean.is_finite() { json!(mean) } else { Value::Null },
                "std": Value::Null,
                "num_unique": uniq.len(),
            },
            "column_histogram": null,
        }));
    }
    Ok(Json(json!({"statistics": stats})))
}

async fn viewer_size(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    let bytes: u64 = d
        .rows
        .iter()
        .map(|r| r.values().map(|v| v.to_string().len() as u64).sum::<u64>())
        .sum();
    Ok(Json(
        json!({"size": {"dataset": {"num_bytes_original_files": bytes, "num_bytes_parquet_files": 0, "num_bytes_memory": bytes}, "config": d.config, "split": d.split}}),
    ))
}

async fn viewer_parquet(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(q): Query<ViewerQuery>,
) -> ApiResult<Json<Value>> {
    let user = optional_auth(&db, &headers).await?;
    let d = load_rows(&db, user.as_ref(), &q).await?;
    Ok(Json(
        json!({"parquet_files": [], "partial": false, "pending": [], "failed": [], "config": d.config, "split": d.split}),
    ))
}

async fn opt_in_out_urls() -> Json<Value> {
    Json(json!({"urls": []}))
}

async fn presidio_entities() -> Json<Value> {
    Json(json!({"entities": []}))
}

/// Persist a snapshot built from files imported by a Git push and move the
/// branch ref to it. Used by the Git smart HTTP server after receive-pack.
pub(super) async fn sync_snapshot_files(
    db: &Db,
    ns: &str,
    name: &str,
    branch: &str,
    files: Vec<Value>,
) -> ApiResult<String> {
    let parent = ref_commit(db, ns, name, branch).await?;
    let commit = commit_id(&files);
    let meta = analyze_dataset(db, &files).await?;
    let snap = json!({
        "repository": format!("datasets/{ns}/{name}"),
        "path": format!("{ns}/{name}"),
        "sha256": sha(commit.clone()),
        "ns": ns, "name": name, "commit": commit,
        "parent": parent, "files": files, "created": now(), "metadata": meta,
    });
    save(db, DATASETS, &snapshot_key(ns, name, &commit), &snap).await?;
    let r = json!({
        "repository": format!("datasets/{ns}/{name}"), "path": "main",
        "sha256": sha(format!("{ns}/{name}/{branch}")), "ref": branch, "commit": commit
    });
    save(db, REFS, &ref_key(ns, name, branch), &r).await?;
    let _ =
        super::store::update(
            db,
            super::REPOS,
            &super::repo_key("dataset", ns, name),
            |old| {
                let mut m = old.unwrap_or_else(|| json!({
            "repository": format!("dataset/{ns}/{name}"), "path": format!("{ns}/{name}"),
            "sha256": sha(super::repo_key("dataset", ns, name)), "type": "dataset",
            "namespace": ns, "name": name, "visibility": "public", "owner": ns,
            "created": now(), "tags": [], "gated": null
        }));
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
    fn dataset_file_kinds_and_split_names() {
        assert_eq!(data_kind("data/train.csv"), Some("csv"));
        assert_eq!(data_kind("x.TSV"), Some("tsv"));
        assert_eq!(data_kind("test.jsonl"), Some("jsonl"));
        assert_eq!(data_kind("notes.txt"), Some("text"));
        assert_eq!(data_kind("weights.parquet"), None);
        assert_eq!(split_name("data/train.csv"), "train");
        assert_eq!(split_name("validation.jsonl"), "validation");
        assert_eq!(split_name("eval.jsonl"), "eval");
    }

    #[test]
    fn git_blob_oid_matches_git_for_empty_blob() {
        assert_eq!(
            git_blob_oid(b""),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );
    }

    #[test]
    fn parse_dataset_id_strips_prefix() {
        assert_eq!(
            parse_dataset_id("datasets/acme/qa").unwrap(),
            ("acme".into(), "qa".into())
        );
        assert_eq!(
            parse_dataset_id("acme/qa").unwrap(),
            ("acme".into(), "qa".into())
        );
        assert!(parse_dataset_id("broken").is_err());
    }

    #[test]
    fn snapshot_splits_reads_configs_and_falls_back() {
        let snap = json!({"metadata":{"configs":{"default":{"splits":{"train":{"num_rows":5,"num_bytes":50}}}}}});
        let splits = snap_splits(&snap, "acme/qa", None);
        assert_eq!(splits.len(), 1);
        assert_eq!(splits[0]["split"], "train");
        assert_eq!(splits[0]["num_rows"], 5);
        let fallback = snap_splits(&json!({}), "acme/qa", Some("custom"));
        assert_eq!(fallback[0]["config"], "custom");
        assert_eq!(fallback[0]["num_rows"], 0);
    }
}
