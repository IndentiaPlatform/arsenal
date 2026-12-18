//! Read-only HF Hub surface. Only released snapshots are visible, even to administrators.
use super::*;
use axum::{
    body::Body,
    extract::Query,
    http::{HeaderMap, Method},
    response::Response,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
pub(super) fn router() -> Router<Db> {
    Router::new()
        .route("/huggingface/{repo}/api/models", get(list))
        .route(
            "/huggingface/{repo}/api/models/{org}/{name}/refs",
            get(refs),
        )
        .route(
            "/huggingface/{repo}/api/models/{org}/{name}",
            get(main_info),
        )
        .route(
            "/huggingface/{repo}/api/models/{org}/{name}/revision/{rev}",
            get(info),
        )
        .route(
            "/huggingface/{repo}/api/models/{org}/{name}/tree/{rev}",
            get(tree),
        )
        .route(
            "/huggingface/{repo}/api/models/{org}/{name}/tree/{rev}/{*dir}",
            get(subtree),
        )
        .route(
            "/huggingface/{repo}/{org}/{name}/resolve/{rev}/{*path}",
            get(resolve),
        )
}
pub(super) async fn find(
    db: &Db,
    user: &Identity,
    repo: &str,
    model: &str,
    rev: &str,
) -> ApiResult<Snapshot> {
    require_read(user, repo)?;
    let id = if rev == "main" {
        snapshots(db, repo, Some(model))
            .await?
            .into_iter()
            .filter(|s| s.published.is_some())
            .max_by(|a, b| a.published.cmp(&b.published))
            .ok_or(Code::NOT_FOUND)?
            .id
    } else if commit(rev) {
        snapshot_id(repo, model, rev)
    } else {
        return Err(Code::NOT_FOUND);
    };
    let (_, s) = snapshot(db, user, &id).await?;
    if s.state != "released" {
        return Err(Code::NOT_FOUND);
    }
    Ok(s)
}
#[derive(Deserialize)]
struct Filter {
    search: Option<String>,
    limit: Option<usize>,
}
async fn list(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(repo): Path<String>,
    Query(q): Query<Filter>,
) -> ApiResult<Json<Vec<Value>>> {
    require_read(&user, &repo)?;
    let search = q.search.unwrap_or_default().to_lowercase();
    let mut latest = std::collections::BTreeMap::<String, Snapshot>::new();
    for s in snapshots(&db, &repo, None).await? {
        if s.published.is_none() || !s.path.to_lowercase().contains(&search) {
            continue;
        }
        if latest
            .get(&s.path)
            .is_none_or(|old| old.published < s.published)
        {
            latest.insert(s.path.clone(), s);
        }
    }
    Ok(Json(latest.into_values().filter(|s|s.state=="released").take(q.limit.unwrap_or(1000))
        .map(|s|json!({"id":s.path,"modelId":s.path,"sha":s.manifest.commit,"private":true,"tags":[],"lastModified":s.created})).collect()))
}
async fn refs(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, org, name)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let s = find(&db, &user, &repo, &format!("{org}/{name}"), "main").await?;
    Ok(Json(
        json!({"branches":[{"name":"main","ref":"refs/heads/main","targetCommit":s.manifest.commit}],"tags":[],"converts":[]}),
    ))
}
type Coordinates = (String, String, String, String);
async fn main_info(
    db: State<Db>,
    user: Extension<Identity>,
    Path((repo, org, name)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    info(db, user, Path((repo, org, name, "main".into()))).await
}
async fn info(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, org, name, rev)): Path<Coordinates>,
) -> ApiResult<Json<Value>> {
    let s = find(&db, &user, &repo, &format!("{org}/{name}"), &rev).await?;
    let siblings: Vec<_> = s
        .manifest
        .files
        .iter()
        .map(|e| json!({"rfilename":e.path,"size":e.size,"blobId":e.oid}))
        .collect();
    Ok(Json(
        json!({"id":s.path,"modelId":s.path,"sha":s.manifest.commit,"private":true,"gated":false,
       "disabled":false,"cardData":{"license":s.metadata["license"]},"siblings":siblings,"tags":[],"lastModified":s.created,"arsenalManifest":s.sha256}),
    ))
}
#[derive(Deserialize, Default)]
struct Options {
    #[serde(default)]
    recursive: bool,
}
async fn tree(
    db: State<Db>,
    user: Extension<Identity>,
    Path((repo, org, name, rev)): Path<Coordinates>,
    query: Query<Options>,
) -> ApiResult<Json<Vec<Value>>> {
    subtree(db, user, Path((repo, org, name, rev, String::new())), query).await
}
type FilePath = (String, String, String, String, String);
async fn subtree(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, org, name, rev, dir)): Path<FilePath>,
    Query(opts): Query<Options>,
) -> ApiResult<Json<Vec<Value>>> {
    let s = find(&db, &user, &repo, &format!("{org}/{name}"), &rev).await?;
    let prefix = if dir.is_empty() {
        dir
    } else {
        format!("{}/", dir.trim_end_matches('/'))
    };
    let mut list = std::collections::BTreeMap::new();
    for file in s.manifest.files {
        let Some(rel) = file.path.strip_prefix(&prefix) else {
            continue;
        };
        if !opts.recursive {
            if let Some((folder, _)) = rel.split_once('/') {
                let path = format!("{prefix}{folder}");
                list.insert(
                    path.clone(),
                    json!({"type":"directory","path":path,"size":0,"oid":s.manifest.commit}),
                );
                continue;
            }
        }
        let mut row = json!(file);
        row["type"] = json!("file");
        list.insert(file.path, row);
    }
    if list.is_empty() {
        return Err(Code::NOT_FOUND);
    }
    Ok(Json(list.into_values().collect()))
}
fn range(header: &str, size: u64) -> Option<(u64, u64)> {
    let (a, b) = header.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    if a.is_empty() {
        let count = b.parse::<u64>().ok()?;
        return (count > 0).then_some((size.saturating_sub(count), last));
    }
    let start = a.parse::<u64>().ok()?;
    let end = if b.is_empty() {
        last
    } else {
        last.min(b.parse().ok()?)
    };
    (start <= end).then_some((start, end))
}
async fn resolve(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, org, name, rev, path)): Path<FilePath>,
    method: Method,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let s = find(&db, &user, &repo, &format!("{org}/{name}"), &rev).await?;
    let f = s
        .manifest
        .files
        .iter()
        .find(|f| f.path == path)
        .ok_or(Code::NOT_FOUND)?;
    let mut response = Response::builder()
        .header("Content-Type", "application/octet-stream")
        .header("Content-Disposition", "attachment")
        .header("Accept-Ranges", "bytes")
        .header("X-Repo-Commit", &s.manifest.commit)
        .header("ETag", format!("\"{}\"", f.sha256))
        .header("X-Checksum-Sha256", &f.sha256)
        .header("X-Arsenal-Manifest", &s.sha256);
    let (offset, len) = if let Some(h) = headers.get("range") {
        let Some((from, to)) = h.to_str().ok().and_then(|v| range(v, f.size)) else {
            return response
                .status(Code::RANGE_NOT_SATISFIABLE)
                .header("Content-Range", format!("bytes */{}", f.size))
                .body(Body::empty())
                .map_err(unavailable);
        };
        response = response
            .status(Code::PARTIAL_CONTENT)
            .header("Content-Range", format!("bytes {from}-{to}/{}", f.size));
        (from, to - from + 1)
    } else {
        (0, f.size)
    };
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let mut input = storage::checked(&db, &f.sha256, f.size).await?;
        let current = super::super::authenticate(&db, &headers).await?;
        let (_, fresh) = snapshot(&db, &current, &s.id).await?;
        if fresh.state != "released" || fresh.sha256 != s.sha256 {
            return Err(Code::NOT_FOUND);
        }
        input
            .seek(std::io::SeekFrom::Start(offset))
            .await
            .map_err(unavailable)?;
        Body::from_stream(ReaderStream::with_capacity(input.take(len), 256 * 1024))
    };
    response
        .header("Content-Length", len)
        .body(body)
        .map_err(unavailable)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        assert_eq!(range("bytes=1-2", 5), Some((1, 2)));
        assert_eq!(range("bytes=1-", 5), Some((1, 4)));
        assert_eq!(range("bytes=-2", 5), Some((3, 4)));
        for spec in ["bytes=5-", "bytes=1-0", "bytes=-0", "bytes=1-2,3-4", "bad"] {
            assert_eq!(range(spec, 5), None)
        }
    }
}
