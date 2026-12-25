use super::*;
use reqwest::{Client, Response, Url};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tokio::{fs::File, io::AsyncWriteExt};

type Result<T> = std::result::Result<T, &'static str>;
pub(super) const MAX_BYTES: u64 = 512 * 1024 * 1024 * 1024;
pub(super) const MAX_FILES: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    name: String,
    endpoint: String,
    #[serde(default)]
    authenticated: bool,
    #[serde(default)]
    cdn: Vec<String>,
}
impl Source {
    pub fn public(&self) -> Value {
        json!({"name":self.name,"endpoint":self.endpoint,"authenticated":self.authenticated})
    }
    fn url(&self) -> ApiResult<Url> {
        let url = Url::parse(&self.endpoint).map_err(unavailable)?;
        if !self
            .name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            || self.name.is_empty()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))))
        {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        Ok(url)
    }
}
pub(super) fn sources() -> ApiResult<Vec<Source>> {
    let list: Vec<Source> = serde_json::from_str(
        &std::env::var("ARSENAL_MODEL_SOURCES").unwrap_or_else(|_| "[]".into()),
    )
    .map_err(unavailable)?;
    let mut names = BTreeSet::new();
    for s in &list {
        s.url()?;
        if !names.insert(&s.name) {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
    }
    Ok(list)
}
pub(super) fn validate(req: &Request) -> ApiResult<Source> {
    if !files::valid_repo(&req.repository)
        || !files::valid_repo(&req.revision)
        || req.model.split('/').count() != 2
        || !req.model.split('/').all(files::valid_repo)
    {
        return Err(Code::BAD_REQUEST);
    }
    sources()?
        .into_iter()
        .find(|s| s.name == req.source)
        .ok_or(Code::BAD_REQUEST)
}

struct Remote {
    source: Source,
    base: Url,
    token: Option<String>,
    client: Client,
}
impl Remote {
    fn new(source: Source) -> Result<Self> {
        let token = if source.authenticated {
            Some(
                std::env::var(format!("ARSENAL_MODEL_TOKEN_{}", source.name))
                    .ok()
                    .filter(|v| !v.is_empty())
                    .ok_or("Missing source credential")?,
            )
        } else {
            None
        };
        let base = source.url().map_err(|_| "Invalid source")?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| "HTTP client unavailable")?;
        Ok(Self {
            source,
            base,
            token,
            client,
        })
    }
    async fn get(&self, path: &str, tree: bool, rev: Option<&str>) -> Result<Response> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| "Invalid endpoint")?
            .pop_if_empty()
            .extend(path.split('/'));
        if tree {
            url.set_query(Some("recursive=true"))
        }
        let mut verified = false;
        for _ in 0..5 {
            let origin = url.origin() == self.base.origin();
            if !origin
                && !(url.scheme() == "https"
                    && self
                        .source
                        .cdn
                        .iter()
                        .any(|d| d == &url.origin().ascii_serialization()))
            {
                return Err("Redirect target not permitted");
            }
            if url.username() != "" || url.password().is_some() {
                return Err("Invalid redirect");
            }
            let mut req = self
                .client
                .get(url.clone())
                .header("accept-encoding", "identity");
            if let (true, Some(t)) = (origin, &self.token) {
                req = req.bearer_auth(t)
            }
            let r = req.send().await.map_err(|_| "Source connection failed")?;
            if let (Some(expected), Some(header)) = (rev, r.headers().get("x-repo-commit")) {
                if header != expected {
                    return Err("Source changed commit");
                }
                verified |= origin;
            }
            if r.status().is_redirection() {
                url = r
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| url.join(s).ok())
                    .ok_or("Invalid redirect")?;
                continue;
            }
            if r.status() != Code::OK {
                return Err(match r.status().as_u16() {
                    401 | 403 => "Source denied access",
                    404 => "Model or revision not found",
                    _ => "Unexpected source response",
                });
            }
            if rev.is_some() && !verified {
                return Err("Missing X-Repo-Commit");
            }
            return Ok(r);
        }
        Err("Too many redirects")
    }
    async fn json(&self, path: &str, tree: bool) -> Result<Value> {
        let mut r = self.get(path, tree, None).await?;
        if r.headers()
            .get_all("link")
            .iter()
            .any(|v| v.to_str().unwrap_or("").contains("next"))
        {
            return Err("Paginated tree not supported; refusing partial snapshot");
        }
        let mut buf = Vec::new();
        while let Some(c) = r.chunk().await.map_err(|_| "Metadata download failed")? {
            if buf.len() + c.len() > 4 * 1024 * 1024 {
                return Err("Metadata too large");
            }
            buf.extend_from_slice(&c)
        }
        serde_json::from_slice(&buf).map_err(|_| "Invalid Hub metadata")
    }
}
fn tree_entries(info: &Value, tree: &Value) -> Result<Vec<Entry>> {
    let siblings = info["siblings"].as_array().ok_or("Missing siblings")?;
    let mut files = BTreeMap::new();
    let mut bytes = 0u64;
    for row in tree.as_array().ok_or("Invalid tree")? {
        // MatrixHub 05cc718 serializes an empty entry for some subdirectories.
        if row["type"] == "directory"
            || (row["type"] == "" && row["path"] == "" && row["oid"] == "" && row["size"] == 0)
        {
            continue;
        }
        let path = row["path"].as_str().ok_or("Missing file path")?;
        if row["type"] != "file"
            || !files::valid_path(path)
            || path.contains('%')
            || files.len() >= MAX_FILES
        {
            return Err("Invalid or oversized tree");
        }
        let oid = row["oid"]
            .as_str()
            .filter(|v| commit(v))
            .ok_or("Invalid Git object")?;
        let size = row["size"].as_u64().ok_or("Invalid size")?;
        bytes = bytes
            .checked_add(size)
            .filter(|n| *n <= MAX_BYTES)
            .ok_or("Snapshot exceeds size limit")?;
        let lfs = if row["lfs"].is_null() {
            None
        } else {
            let l = &row["lfs"];
            if !l["oid"].as_str().is_some_and(digest) || l["size"] != size {
                return Err("Invalid LFS pointer");
            }
            Some(
                json!({"oid":l["oid"],"size":size,"pointerSize":l["pointerSize"].as_u64().unwrap_or(0)}),
            )
        };
        if files
            .insert(
                path,
                Entry {
                    path: path.into(),
                    size,
                    oid: oid.into(),
                    lfs,
                    sha256: String::new(),
                },
            )
            .is_some()
        {
            return Err("Duplicate file");
        }
    }
    let names: BTreeSet<_> = siblings
        .iter()
        .filter_map(|s| s["rfilename"].as_str())
        .collect();
    if files.is_empty() || siblings.len() != names.len() || !files.keys().copied().eq(names) {
        return Err("Incomplete model tree");
    }
    Ok(files.into_values().collect())
}
async fn download(
    db: &Db,
    remote: &Remote,
    m: &str,
    rev: &str,
    entry: &mut Entry,
    job: &mut Job,
) -> Result<()> {
    let mut res = remote
        .get(
            &format!("{m}/resolve/{rev}/{}", entry.path),
            false,
            Some(rev),
        )
        .await?;
    if res.content_length().is_some_and(|len| len != entry.size) {
        return Err("Content length mismatch");
    }
    let temp = tempfile::NamedTempFile::new_in(&db.root).map_err(|_| "Cannot stage file")?;
    let mut out = File::from_std(temp.reopen().map_err(|_| "Cannot open staging file")?);
    let mut hash = Sha256::new();
    let mut git = sha1::Sha1::new();
    git.update(format!("blob {}\0", entry.size));
    let mut n = 0;
    let mut last = std::time::Instant::now();
    while let Some(chunk) = res.chunk().await.map_err(|_| "Truncated file")? {
        n += chunk.len() as u64;
        if n > entry.size {
            return Err("File larger than declared");
        }
        hash.update(&chunk);
        if entry.lfs.is_none() {
            git.update(&chunk)
        }
        out.write_all(&chunk)
            .await
            .map_err(|_| "Blob write failed")?;
        job.bytes += chunk.len() as u64;
        if last.elapsed() >= Duration::from_secs(2) {
            job.save(db).await.map_err(|_| "Sync interrupted")?;
            last = std::time::Instant::now();
        }
    }
    if n != entry.size {
        return Err("Truncated file");
    }
    entry.sha256 = hex::encode(hash.finalize());
    let ok = match &entry.lfs {
        Some(l) => l["oid"] == entry.sha256,
        None => hex::encode(git.finalize()) == entry.oid,
    };
    if !ok {
        return Err("Source content digest mismatch");
    }
    out.sync_all().await.map_err(|_| "Blob flush failed")?;
    drop(out);
    storage::persist(db, temp, &entry.sha256)
        .await
        .map_err(|_| "Cannot publish model blob")
}
// Reuse only files already associated with this repository, origin and commit.
// Looking up an arbitrary tenant blob by a remote-supplied digest could expose
// unrelated repository contents. Verify the bytes again before trusting the hit.
async fn reuse(db: &Db, entry: &mut Entry, old: &Entry) -> Result<bool> {
    if old.path != entry.path
        || old.size != entry.size
        || old.oid != entry.oid
        || old.lfs != entry.lfs
    {
        return Err("Source changed the tree of an existing commit");
    }
    if storage::checked(db, &old.sha256, old.size).await.is_err() {
        return Ok(false);
    }
    entry.sha256 = old.sha256.clone();
    Ok(true)
}
pub(super) async fn sync(db: &Db, job: &mut Job, source: Source) -> Result<String> {
    let remote = Remote::new(source)?;
    let m = job.path.clone();
    let revision = &job.request.revision;
    let info = remote
        .json(&format!("api/models/{m}/revision/{revision}"), false)
        .await?;
    let rev = info["sha"]
        .as_str()
        .filter(|s| commit(s))
        .ok_or("Missing Git commit")?;
    if info["id"] != m || (commit(revision) && revision != rev) {
        return Err("Source model or revision mismatch");
    }
    let tree = remote
        .json(&format!("api/models/{m}/tree/{rev}"), true)
        .await?;
    let mut entries = tree_entries(&info, &tree)?;
    for entry in &entries {
        scan::check_path(&entry.path)?
    }
    let id = snapshot_id(&job.repository, &m, rev);
    let cached = match load::<Snapshot>(db, SNAPSHOTS, &id).await {
        Ok((_, s))
            if s.manifest.endpoint == remote.source.endpoint
                && s.manifest.files.len() == entries.len()
                && s.id == id
                && s.repository == job.repository
                && s.manifest.model == m
                && s.manifest.commit == rev
                && sha(serde_json::to_vec(&s.manifest).map_err(|_| "Invalid cached manifest")?)
                    == s.sha256 =>
        {
            Some(s)
        }
        Ok(_) => return Err("Commit already recorded with different manifest"),
        Err(Code::NOT_FOUND) => None,
        Err(_) => return Err("Snapshot lookup failed"),
    };
    job.total = entries.len();
    job.save(db).await.map_err(|_| "Cannot record progress")?;
    for entry in &mut entries {
        let hit = match &cached {
            Some(s) => reuse(db, entry, &s.manifest.files[job.completed]).await?,
            None => false,
        };
        if hit {
            job.reused += 1;
            job.bytes += entry.size;
        } else {
            download(db, &remote, &m, rev, entry, job).await?;
        }
        job.completed += 1;
        job.save(db).await.map_err(|_| "Sync interrupted")?;
    }
    let mut metadata = scan::inspect(db, &entries).await?;
    if let Some(license) = info["cardData"]["license"]
        .as_str()
        .filter(|v| v.len() <= 128)
    {
        metadata["license"] = json!(license);
    }
    let manifest = Manifest {
        schema: "arsenal.model/1".into(),
        endpoint: remote.source.endpoint,
        model: m.clone(),
        commit: rev.into(),
        files: entries,
    };
    let account = db
        .read("accounts", &job.actor)
        .await
        .map_err(|_| "Account unavailable")?
        .ok_or("Account removed")?;
    if account["data"]["active"] != true || account["data"]["admin"] != true {
        return Err("Import authorization revoked");
    }
    job.state = "publishing".into();
    job.save(db).await.map_err(|_| "Sync interrupted")?;
    record(db, &job.repository, &job.actor, manifest, metadata)
        .await
        .map_err(|c| {
            if c == Code::CONFLICT {
                "Commit already recorded with different manifest"
            } else {
                "Cannot record snapshot"
            }
        })
}
