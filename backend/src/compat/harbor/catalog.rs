use super::*;
use crate::api::handlers::oci_v2;
use axum::{body::Body, http::Method};
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;
use tower::ServiceExt;

mod labels;
pub(super) mod scans;
pub(super) use labels::{
    attach_label, create_label, delete_label, detach_label, label, labels, update_label,
};

fn image_name(raw: &str) -> Result<String> {
    // Axum decoded the first layer; Harbor asks clients to double-encode
    // slashes in a nested image name. Never decode arbitrary route text again.
    let name = raw.replace("%2F", "/").replace("%2f", "/");
    if !oci_v2::is_valid_replication_image_name(&name) {
        return Err(INVALID);
    }
    Ok(name)
}
fn repository_id(repo: &Repository, image: &str) -> i64 {
    id(format!("{}/{image}", repo.id).as_bytes())
}
fn artifact_id(repo: &Repository, image: &str, digest: &str) -> i64 {
    id(format!("{}/{image}@{digest}", repo.id).as_bytes())
}

#[derive(arsenal_store::FromRow)]
struct Image {
    name: String,
    artifact_count: i64,
    created: DateTime<Utc>,
    pushed: DateTime<Utc>,
}

impl Image {
    fn view(&self, r: &Repository) -> Value {
        json!({"id":repository_id(r,&self.name),"project_id":short_id(r.id),
            "name":format!("{}/{}",r.key,self.name),"artifact_count":self.artifact_count,
            "creation_time":self.created,"update_time":self.pushed})
    }
}
async fn images(state: &SharedState, r: &Repository, name: Option<&str>) -> Result<Vec<Image>> {
    Ok(arsenal_store::query_as(
        "SELECT name,COUNT(DISTINCT manifest_digest) AS artifact_count, \
          MIN(created_at) AS created, MAX(updated_at) AS pushed FROM oci_tags \
          WHERE repository_id=$1 AND ($2 IS NULL OR name=$2) GROUP BY name ORDER BY name",
    )
    .bind(r.id)
    .bind(name)
    .fetch_all(&state.db)
    .await?)
}

pub(super) async fn repositories(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(key): Path<String>,
    uri: Uri,
    Query(query): Query<List>,
) -> Result<Response> {
    let repo = projects::named(&state, &user, &key).await?;
    let filters = query.filter(&["name"])?;
    let rows = images(&state, &repo, None)
        .await?
        .iter()
        .filter(|img| {
            filters.iter().all(|(_, v, f)| {
                matches(&img.name, v, *f) || matches(&format!("{key}/{}", img.name), v, *f)
            })
        })
        .map(|r| r.view(&repo))
        .collect();
    query.send(
        uri,
        rows,
        &["name", "artifact_count", "creation_time", "update_time"],
    )
}
pub(super) async fn repository(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((key, image)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let image = image_name(&image)?;
    let repo = projects::named(&state, &user, &key).await?;
    let row = images(&state, &repo, Some(&image))
        .await?
        .pop()
        .ok_or(MISSING)?;
    Ok(Json(row.view(&repo)))
}

#[derive(arsenal_store::FromRow)]
struct Tag {
    id: Uuid,
    tag: String,
    digest: String,
    media_type: String,
    updated: DateTime<Utc>,
    size: i64,
    row_id: Option<Uuid>,
}
struct Artifact {
    digest: String,
    media_type: String,
    pushed: DateTime<Utc>,
    size: i64,
    tags: Vec<Tag>,
}

impl Artifact {
    fn has_reference(&self, reference: &str) -> bool {
        self.digest == reference || self.tags.iter().any(|t| t.tag == reference)
    }
    fn named_tags(&self) -> impl Iterator<Item = &Tag> {
        self.tags
            .iter()
            .filter(|t| oci_v2::oci_reference_is_tag(&t.tag))
    }
    fn tag_view(&self, repo: &Repository, name: &str, t: &Tag, policy: &[String]) -> Value {
        json!({"id":id(t.id.as_bytes()),"name":t.tag,"push_time":t.updated,
            "artifact_id":artifact_id(repo,name,&self.digest),
            "repository_id":repository_id(repo,name),"immutable":policy.contains(&t.tag)})
    }
    fn view(&self, repo: &Repository, name: &str, query: &List, policy: &[String]) -> Value {
        let mut view = json!({"id":artifact_id(repo,name,&self.digest),"project_id":short_id(repo.id),
            "repository_id":repository_id(repo,name),"repository_name":format!("{}/{name}",repo.key),"digest":self.digest,"size":self.size,
            "manifest_media_type":self.media_type,"push_time":self.pushed});
        if query.with_tag.unwrap_or(true) {
            view["tags"] = Value::Array(
                self.named_tags()
                    .map(|t| self.tag_view(repo, name, t, policy))
                    .collect(),
            );
        }
        view
    }
}

async fn manifests(
    state: &SharedState,
    repo: &Repository,
    name: &str,
    reference: Option<&str>,
) -> Result<Vec<Artifact>> {
    let tags: Vec<Tag> = arsenal_store::query_as(
        "SELECT t.id, t.tag, t.manifest_digest AS digest, \
          t.manifest_content_type AS media_type,t.updated_at AS updated, \
          COALESCE(a.size_bytes,m.size_bytes,0) AS size, a.id AS row_id \
        FROM oci_tags t \
        LEFT JOIN oci_manifests m ON m.repository_id=t.repository_id AND m.digest=t.manifest_digest \
        LEFT JOIN artifacts a ON a.repository_id=t.repository_id AND a.is_deleted=false \
          AND a.path='v2/' || t.name || '/manifests/' || t.tag \
          AND 'sha256:' || a.checksum_sha256=t.manifest_digest \
        WHERE t.repository_id=$1 AND t.name=$2 \
          AND ($3 IS NULL OR t.manifest_digest=$3 OR t.manifest_digest = \
            (SELECT manifest_digest FROM oci_tags WHERE repository_id=$1 AND name=$2 AND tag=$3)) \
        ORDER BY t.updated_at DESC, t.tag"
    )
    .bind(repo.id)
    .bind(name)
    .bind(reference)
    .fetch_all(&state.db)
    .await?;
    if tags.is_empty() {
        return Err(MISSING);
    }
    let mut groups = BTreeMap::new();
    for tag in tags {
        let item = groups
            .entry(tag.digest.clone())
            .or_insert_with(|| Artifact {
                digest: tag.digest.clone(),
                media_type: tag.media_type.clone(),
                pushed: tag.updated,
                size: tag.size,
                tags: vec![],
            });
        item.tags.push(tag);
    }
    let mut rows: Vec<_> = groups.into_values().collect();
    rows.sort_by_key(|a| std::cmp::Reverse(a.pushed));
    Ok(rows)
}

async fn immutable_tags(
    state: &SharedState,
    repo: &Repository,
    image: &str,
) -> Result<Vec<String>> {
    Ok(arsenal_store::query_scalar(
        "SELECT t.tag FROM oci_tags t JOIN system_settings s ON s.key=$3 \
         WHERE t.repository_id=$1 AND t.name=$2 AND registry_locks_tag(s.value,t.tag)",
    )
    .bind(repo.id)
    .bind(image)
    .bind(format!("registry.policy.{}", repo.id))
    .fetch_all(&state.db)
    .await?)
}

type Named = (String, String, String);
async fn resolve(
    state: &SharedState,
    user: &AuthExtension,
    (key, image, reference): Named,
) -> Result<(Repository, String, Artifact)> {
    let name = image_name(&image)?;
    let repo = projects::named(state, user, &key).await?;
    let artifact = manifests(state, &repo, &name, Some(&reference))
        .await?
        .into_iter()
        .find(|r| r.has_reference(&reference))
        .ok_or(MISSING)?;
    Ok((repo, name, artifact))
}

async fn render(
    state: &SharedState,
    repo: &Repository,
    image: &str,
    rows: &[Artifact],
    query: &List,
) -> Result<Vec<Value>> {
    if query.with_signature || query.with_sbom_overview || query.with_accessory {
        return Err(UNSUPPORTED);
    }
    let locked = if query.with_tag.unwrap_or(true) || query.with_immutable_status {
        immutable_tags(state, repo, image).await?
    } else {
        vec![]
    };
    let attached = if query.with_label.unwrap_or(false) {
        Some(labels::attachments(state, repo, rows).await?)
    } else {
        None
    };
    let scans = if query.with_scan_overview {
        Some(scans::overviews(state, repo, rows).await?)
    } else {
        None
    };
    let mut out = vec![];
    for artifact in rows {
        let mut view = artifact.view(repo, image, query, &locked);
        if let Some(labels) = &attached {
            view["labels"] =
                Value::Array(labels.get(&artifact.digest).cloned().unwrap_or_default());
        }
        if let Some(results) = &scans {
            view["scan_overview"] = results
                .get(&artifact.digest)
                .cloned()
                .unwrap_or_else(|| json!({}));
        }
        out.push(view);
    }
    Ok(out)
}

pub(super) async fn artifacts(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((key, image)): Path<(String, String)>,
    uri: Uri,
    Query(query): Query<List>,
) -> Result<Response> {
    let image = image_name(&image)?;
    let repo = projects::named(&state, &user, &key).await?;
    let filters = query.filter(&["digest", "tags"])?;
    let rows = manifests(&state, &repo, &image, None)
        .await?
        .into_iter()
        .filter(|a| {
            filters.iter().all(|(k, v, f)| match (*k, *v) {
                ("tags", "*") => a.named_tags().next().is_some(),
                ("tags", "nil") => a.named_tags().next().is_none(),
                ("tags", _) => a.named_tags().any(|t| matches(&t.tag, v, *f)),
                _ => matches(&a.digest, v, *f),
            })
        })
        .collect::<Vec<_>>();
    let data = render(&state, &repo, &image, &rows, &query).await?;
    query.send(uri, data, &["digest", "push_time", "size"])
}

pub(super) async fn artifact(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(path): Path<Named>,
    Query(query): Query<List>,
) -> Result<Json<Value>> {
    let (repo, image, artifact) = resolve(&state, &user, path).await?;
    Ok(Json(
        render(&state, &repo, &image, &[artifact], &query)
            .await?
            .pop()
            .ok_or(MISSING)?,
    ))
}

pub(super) async fn tags(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(path): Path<Named>,
    uri: Uri,
    Query(query): Query<List>,
) -> Result<Response> {
    let (repo, image, artifact) = resolve(&state, &user, path).await?;
    let filters = query.filter(&["name"])?;
    let locked = immutable_tags(&state, &repo, &image).await?;
    let data = artifact
        .named_tags()
        .filter(|t| filters.iter().all(|(_, v, f)| matches(&t.tag, v, *f)))
        .map(|t| artifact.tag_view(&repo, &image, t, &locked))
        .collect();
    query.send(uri, data, &["name", "push_time"])
}

enum ManifestOp<'a> {
    Get,
    CreateTag(&'a str, Body),
    Delete(&'a str),
}

/// Forward only the caller's credential and the operation's own headers. OCI
/// revalidates the credential, release gates and repository capabilities.
/// The manifest body is streamed from GET to PUT without buffering the image.
async fn manifest_request(
    state: &SharedState,
    headers: &HeaderMap,
    repo: &Repository,
    image: &str,
    artifact: &Artifact,
    operation: ManifestOp<'_>,
) -> Result<Response> {
    let auth = headers
        .get(header::AUTHORIZATION)
        .ok_or(Error(Status::UNAUTHORIZED, "OCI credentials required"))?;
    let (method, reference, body) = match operation {
        ManifestOp::Get => (Method::GET, artifact.digest.as_str(), Body::empty()),
        ManifestOp::CreateTag(tag, body) => (Method::PUT, tag, body),
        ManifestOp::Delete(reference) => (Method::DELETE, reference, Body::empty()),
    };
    let mut req = Request::builder()
        .uri(format!("/v2/{}/{image}/manifests/{reference}", repo.key))
        .method(method.clone())
        .header(header::AUTHORIZATION, auth);
    if method == Method::PUT {
        req = req
            .header(header::IF_NONE_MATCH, "*")
            .header(header::CONTENT_TYPE, &artifact.media_type);
    } else if method == Method::DELETE {
        req = req.header(header::IF_MATCH, format!("\"{}\"", artifact.digest));
    } else {
        req = req.header(header::ACCEPT, &artifact.media_type);
    }
    let req = req.body(body).map_err(|_| INVALID)?;
    let response = Router::new()
        .nest(
            "/v2",
            oci_v2::router(None).layer(middleware::from_fn_with_state(
                state.clone(),
                crate::services::quota::http::upload_admission,
            )),
        )
        .with_state(state.clone())
        .oneshot(req)
        .await
        .expect("infallible OCI router");
    if response.status().is_success() {
        return Ok(response);
    }
    if method == Method::PUT && response.status() == Status::PRECONDITION_FAILED {
        return Err(Error(Status::CONFLICT, "Tag exists"));
    }
    Err(Error(response.status(), "OCI operation rejected"))
}

#[derive(Deserialize)]
pub(super) struct NewTag {
    name: String,
}
pub(super) async fn create_tag(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(path): Path<Named>,
    headers: HeaderMap,
    uri: Uri,
    Json(tag): Json<NewTag>,
) -> Result<Response> {
    if !oci_v2::is_valid_oci_tag(&tag.name) {
        return Err(INVALID);
    }
    let (repo, image, a) = resolve(&state, &user, path).await?;
    let manifest = manifest_request(&state, &headers, &repo, &image, &a, ManifestOp::Get).await?;
    if manifest
        .headers()
        .get("docker-content-digest")
        .is_none_or(|d| d != a.digest.as_str())
    {
        return Err(Error(Status::PRECONDITION_FAILED, "Source digest changed"));
    }
    let _ = manifest_request(
        &state,
        &headers,
        &repo,
        &image,
        &a,
        ManifestOp::CreateTag(&tag.name, manifest.into_body()),
    )
    .await?;
    created(
        format!("{}/{}", uri.path(), tag.name),
        json!({"name":tag.name}),
    )
}

pub(super) async fn delete_tag(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((key, image, reference, tag)): Path<(String, String, String, String)>,
    headers: HeaderMap,
) -> Result<Status> {
    let (repo, image, a) = resolve(&state, &user, (key, image, reference)).await?;
    if !a.named_tags().any(|t| t.tag == tag) {
        return Err(MISSING);
    }
    let _ = manifest_request(
        &state,
        &headers,
        &repo,
        &image,
        &a,
        ManifestOp::Delete(&tag),
    )
    .await?;
    Ok(Status::OK)
}

pub(super) async fn delete_artifact(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(path): Path<Named>,
    headers: HeaderMap,
) -> Result<Status> {
    let (repo, image, a) = resolve(&state, &user, path).await?;
    let _ = manifest_request(
        &state,
        &headers,
        &repo,
        &image,
        &a,
        ManifestOp::Delete(&a.digest),
    )
    .await?;
    Ok(Status::OK)
}
