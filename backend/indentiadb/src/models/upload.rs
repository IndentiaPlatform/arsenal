//! Hugging Face model commits. Large bodies arrive via short-lived LFS actions.
//! Neither possession of a digest nor a finished upload is a release.
use super::*;
use axum::{
    body::{Body, Bytes},
    extract::DefaultBodyLimit,
    http::HeaderMap,
    routing::put,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures::StreamExt;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::{BTreeMap, BTreeSet};
use tempfile::NamedTempFile;
use tokio::{fs::File, io::AsyncWriteExt};

const TICKETS: &str = "modelActions";
const STAGED: &str = "modelUploads";
const INLINE: u64 = 1024 * 1024;
type ModelPath = (String, String, String, String);

pub(super) fn router() -> Router<Db> {
    Router::new()
        .route("/huggingface/{repo}/api/repos/create", post(create))
        .route("/huggingface/{repo}/api/validate-yaml", post(card))
        .route(
            "/huggingface/{repo}/api/models/{org}/{name}/preupload/{rev}",
            post(preupload),
        )
        .route(
            "/huggingface/{repo}/{org}/{name}/info/lfs/objects/batch",
            post(batch),
        )
        .route(
            "/huggingface/{repo}/api/models/{org}/{name}/commit/{rev}",
            post(submit).layer(DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
}
// HF sends the PUT without the caller's Authorization header.
pub(crate) fn ticket_router() -> Router<Db> {
    Router::new().route("/huggingface/{repo}/arsenal-lfs/{token}", put(receive))
}
fn base(repo: &str) -> ApiResult<String> {
    let s = std::env::var("ARSENAL_MODEL_PUBLIC_URL").map_err(unavailable)?;
    let url = reqwest::Url::parse(&s).map_err(unavailable)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || (url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))))
    {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    Ok(format!(
        "{}/huggingface/{repo}",
        url.as_str().trim_end_matches('/')
    ))
}
fn writer(user: &Identity, repo: &str) -> ApiResult<()> {
    if !files::valid_repo(repo) || !user.allows(repo, "write") || !user.allows(repo, "read") {
        return Err(Code::FORBIDDEN);
    }
    Ok(())
}
fn target(user: &Identity, repo: &str, org: &str, name: &str, rev: &str) -> ApiResult<String> {
    writer(user, repo)?;
    if rev != "main" || !files::valid_repo(org) || !files::valid_repo(name) {
        return Err(Code::BAD_REQUEST);
    }
    Ok(format!("{org}/{name}"))
}
fn string<'a>(v: &'a Value, k: &str) -> ApiResult<&'a str> {
    v[k].as_str().ok_or(Code::BAD_REQUEST)
}
fn path(v: &Value) -> ApiResult<&str> {
    let p = string(v, "path")?;
    if !files::valid_path(p) || p.contains('%') {
        return Err(Code::BAD_REQUEST);
    }
    scan::check_path(p).map_err(|_| Code::UNPROCESSABLE_ENTITY)?;
    Ok(p)
}
fn size(v: &Value) -> ApiResult<u64> {
    v["size"]
        .as_u64()
        .filter(|x| *x <= pull::MAX_BYTES)
        .ok_or(Code::BAD_REQUEST)
}
fn oid(v: &Value) -> ApiResult<&str> {
    v["oid"]
        .as_str()
        .filter(|x| digest(x))
        .ok_or(Code::BAD_REQUEST)
}
async fn create(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(repo): Path<String>,
    Json(v): Json<Value>,
) -> ApiResult<Json<Value>> {
    if v["type"].as_str().is_some_and(|t| t != "model") || v["private"] == false {
        return Err(Code::BAD_REQUEST);
    }
    let m = target(
        &user,
        &repo,
        v["organization"].as_str().unwrap_or(&user.name),
        string(&v, "name")?,
        "main",
    )?;
    let url = format!("{}/{m}", base(&repo)?);
    let key = sha(format!("{repo}/{m}"));
    db.write(
        "modelProjects",
        &key,
        None,
        &json!({"repository":repo,"path":m,"sha256":key,"actor":user.name}),
    )
    .await?;
    Ok(Json(json!({"url":url})))
}
async fn card(
    Extension(user): Extension<Identity>,
    Path(repo): Path<String>,
) -> ApiResult<Json<Value>> {
    writer(&user, &repo)?;
    Ok(Json(
        json!({"warnings":[{"message":"Arsenal stores model cards as data. YAML metadata is not validated."}]}),
    ))
}
async fn preupload(
    Extension(user): Extension<Identity>,
    Path((repo, org, name, rev)): Path<ModelPath>,
    Json(v): Json<Value>,
) -> ApiResult<Json<Value>> {
    target(&user, &repo, &org, &name, &rev)?;
    base(&repo)?;
    let mut files = vec![];
    for f in v["files"].as_array().ok_or(Code::BAD_REQUEST)? {
        let p = path(f)?;
        let mode = if size(f)? > INLINE || p.ends_with(".safetensors") || p.ends_with(".gguf") {
            "lfs"
        } else {
            "regular"
        };
        files.push(json!({"path":p,"uploadMode":mode,"shouldIgnore":false}))
    }
    Ok(Json(json!({"files":files})))
}

#[derive(Serialize, Deserialize)]
struct Action {
    repository: String,
    path: String,
    sha256: String,
    size: u64,
    actor: String,
    version: String,
    expires: i64,
}
fn stage_key(repo: &str, m: &str, hash: &str, user: &Identity) -> String {
    sha(json!([repo, m, hash, user.name, user.version]).to_string())
}
async fn batch(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, org, git)): Path<(String, String, String)>,
    Json(v): Json<Value>,
) -> ApiResult<Json<Value>> {
    let m = target(
        &user,
        &repo,
        &org,
        git.strip_suffix(".git").ok_or(Code::BAD_REQUEST)?,
        v["ref"]["name"].as_str().unwrap_or("main"),
    )?;
    let public = base(&repo)?;
    let items = v["objects"]
        .as_array()
        .filter(|a| a.len() <= 1024)
        .ok_or(Code::BAD_REQUEST)?;
    if v["operation"] != "upload" || v["hash_algo"].as_str().is_some_and(|a| a != "sha256") {
        return Err(Code::BAD_REQUEST);
    }
    let mut objects = vec![];
    for f in items {
        let hash = oid(f)?;
        let len = size(f)?;
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let action = Action {
            repository: repo.clone(),
            path: m.clone(),
            sha256: hash.into(),
            size: len,
            actor: user.name.clone(),
            version: user.version.clone(),
            expires: Utc::now().timestamp() + TIMEOUT.as_secs() as i64,
        };
        db.write(TICKETS, &sha(&token), None, &json!(action))
            .await?;
        objects.push(json!({"oid":hash,"size":len,"actions":{"upload":{"href":format!("{public}/arsenal-lfs/{token}"),"header":{}}}}))
    }
    Ok(Json(json!({"transfer":"basic","objects":objects})))
}
async fn authorized(db: &Db, a: &Action) -> ApiResult<Identity> {
    let rec = db
        .read("accounts", &a.actor)
        .await?
        .ok_or(Code::FORBIDDEN)?;
    let user = super::super::identity(&a.actor, &rec)?;
    if user.version != a.version || a.expires <= Utc::now().timestamp() {
        return Err(Code::FORBIDDEN);
    }
    writer(&user, &a.repository)?;
    Ok(user)
}
async fn receive(
    State(db): State<Db>,
    Path((repo, token)): Path<(String, String)>,
    body: Body,
) -> ApiResult<Code> {
    if !digest(&token) {
        return Err(Code::NOT_FOUND);
    }
    let key = sha(&token);
    let (raw, a) = load::<Action>(&db, TICKETS, &key).await?;
    if repo != a.repository {
        return Err(Code::NOT_FOUND);
    }
    authorized(&db, &a).await?;
    tokio::time::timeout(TIMEOUT, async {
        let _permit = TRANSFERS.acquire().await.map_err(unavailable)?;
        let temp = NamedTempFile::new_in(&db.root).map_err(unavailable)?;
        let mut file = tokio::io::BufWriter::with_capacity(
            1024 * 1024,
            File::from_std(temp.reopen().map_err(unavailable)?),
        );
        let mut hash = Sha256::new();
        let mut n = 0;
        let mut chunks = body.into_data_stream();
        while let Some(part) = chunks.next().await {
            let part = part.map_err(|_| Code::BAD_REQUEST)?;
            n += part.len() as u64;
            if n > a.size {
                return Err(Code::PAYLOAD_TOO_LARGE);
            }
            hash.update(&part);
            file.write_all(&part).await.map_err(unavailable)?;
        }
        if n != a.size || hex::encode(hash.finalize()) != a.sha256 {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        file.flush().await.map_err(unavailable)?;
        file.get_ref().sync_all().await.map_err(unavailable)?;
        drop(file);
        storage::persist(&db, temp, &a.sha256).await?;
        let user = authorized(&db, &a).await?;
        let staged = stage_key(&repo, &a.path, &a.sha256, &user);
        let mut used = json!(a);
        used["expires"] = json!(0);
        db.write(TICKETS, &key, Some(&raw), &used).await?;
        // Multiple paths in one SDK commit can have identical LFS content.
        // Concurrent uploads must not shorten each other's authorization.
        for _ in 0..4 {
            let previous = match load::<Action>(&db, STAGED, &staged).await {
                Ok((_, old)) if old.expires >= a.expires => return Ok(Code::OK),
                Ok((raw, _)) => Some(raw),
                Err(Code::NOT_FOUND) => None,
                Err(e) => return Err(e),
            };
            match db
                .write(STAGED, &staged, previous.as_deref(), &json!(a))
                .await
            {
                Err(Code::CONFLICT) => continue,
                result => return result.map(|_| Code::OK),
            }
        }
        Err(Code::CONFLICT)
    })
    .await
    .map_err(|_| Code::REQUEST_TIMEOUT)?
}

fn git_oid(bytes: &[u8]) -> String {
    let mut git = Sha1::new();
    git.update(format!("blob {}\0", bytes.len()));
    git.update(bytes);
    hex::encode(git.finalize())
}
async fn addition(
    db: &Db,
    repo: &str,
    m: &str,
    user: &Identity,
    op: &str,
    v: &Value,
) -> ApiResult<Entry> {
    let p = path(v)?.to_owned();
    if op == "file" {
        let content = string(v, "content")?;
        let bytes = match string(v, "encoding")? {
            "base64" => STANDARD.decode(content).map_err(|_| Code::BAD_REQUEST)?,
            "utf-8" => content.as_bytes().to_vec(),
            _ => return Err(Code::BAD_REQUEST),
        };
        if bytes.len() as u64 > INLINE {
            return Err(Code::PAYLOAD_TOO_LARGE);
        }
        let hash = sha(&bytes);
        let temp = NamedTempFile::new_in(&db.root).map_err(unavailable)?;
        tokio::fs::write(temp.path(), &bytes)
            .await
            .map_err(unavailable)?;
        storage::persist(db, temp, &hash).await?;
        return Ok(Entry {
            path: p,
            size: bytes.len() as u64,
            sha256: hash,
            oid: git_oid(&bytes),
            lfs: None,
        });
    }
    if op != "lfsFile" || v["algo"] != "sha256" {
        return Err(Code::BAD_REQUEST);
    }
    let hash = oid(v)?;
    let len = size(v)?;
    let (_, a) = load::<Action>(db, STAGED, &stage_key(repo, m, hash, user)).await?;
    if a.size != len
        || a.sha256 != hash
        || a.actor != user.name
        || a.path != m
        || a.repository != repo
        || a.version != user.version
        || a.expires <= Utc::now().timestamp()
    {
        return Err(Code::FORBIDDEN);
    }
    let pointer =
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {len}\n");
    Ok(Entry {
        path: p,
        size: len,
        sha256: hash.into(),
        oid: git_oid(pointer.as_bytes()),
        lfs: Some(json!({"oid":hash,"size":len,"pointerSize":pointer.len()})),
    })
}

async fn submit(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, org, name, rev)): Path<ModelPath>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let m = target(&user, &repo, &org, &name, &rev)?;
    let public = base(&repo)?;
    let _permit = TRANSFERS
        .try_acquire()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let mut lines = body
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice::<Value>(l).map_err(|_| Code::BAD_REQUEST));
    let header = lines.next().ok_or(Code::BAD_REQUEST)??;
    if header["key"] != "header" || !header["value"]["summary"].is_string() {
        return Err(Code::BAD_REQUEST);
    }
    let h = &header["value"];
    let mut files = BTreeMap::new();
    let mut parent = None;
    // The operator can import a complete pinned Git tree. Never mix that tree with main.
    let git = if let Some(source) = h.get("arsenalGit") {
        user.require_admin()?;
        let id = string(source, "commit")?;
        let alias = string(source, "name")?;
        if !commit(id) || !files::valid_repo(alias) {
            return Err(Code::BAD_REQUEST);
        }
        Some((format!("git:{alias}"), id.to_owned()))
    } else {
        match hf::find(&db, &user, &repo, &m, "main").await {
            Ok(s) => {
                parent = Some(s.manifest.commit);
                for f in s.manifest.files {
                    files.insert(f.path.clone(), f);
                }
            }
            Err(Code::NOT_FOUND) => (),
            Err(e) => return Err(e),
        }
        None
    };
    if let Some(expected) = h.get("parentCommit") {
        if parent.as_deref().is_none_or(|p| expected != p) {
            return Err(Code::CONFLICT);
        }
    }
    let mut seen = BTreeSet::new();
    for line in lines {
        let line = line?;
        let op = string(&line, "key")?;
        let v = &line["value"];
        let p = path(v)?.to_owned();
        if !seen.insert(p.clone()) || seen.len() > pull::MAX_FILES {
            return Err(Code::BAD_REQUEST);
        }
        if op == "deletedFile" {
            files.remove(&p).ok_or(Code::NOT_FOUND)?;
        } else {
            files.insert(p, addition(&db, &repo, &m, &user, op, v).await?);
        }
    }
    let entries: Vec<_> = files.into_values().collect();
    if seen.is_empty()
        || entries.is_empty()
        || entries.len() > pull::MAX_FILES
        || entries.iter().map(|f| f.size).sum::<u64>() > pull::MAX_BYTES
    {
        return Err(Code::BAD_REQUEST);
    }
    let mut metadata = scan::inspect(&db, &entries)
        .await
        .map_err(|_| Code::UNPROCESSABLE_ENTITY)?;
    let (endpoint, rev) = git.unwrap_or_else(|| {
        let data = json!([&repo, &m, &parent, &entries, &user.name, h["summary"]]);
        (
            format!("{public}/{m}"),
            hex::encode(Sha1::digest(data.to_string().as_bytes())),
        )
    });
    if let Some(p) = parent {
        metadata["parent"] = json!(p)
    }
    let fresh = super::super::authenticate(&db, &headers).await?;
    writer(&fresh, &repo)?;
    if user.name != fresh.name || user.version != fresh.version {
        return Err(Code::FORBIDDEN);
    }
    let manifest = Manifest {
        schema: "arsenal.model/1".into(),
        endpoint,
        model: m.clone(),
        commit: rev.clone(),
        files: entries,
    };
    let id = record(&db, &repo, &user.name, manifest, metadata).await?;
    Ok(Json(
        json!({"commitUrl":format!("{public}/{m}/commit/{rev}"),"commitOid":rev,"snapshot":id}),
    ))
}
