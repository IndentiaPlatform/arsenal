use super::*;
use crate::api::handlers::repositories;
use std::collections::{BTreeMap, HashSet};

/// Visibility filtering precedes projection, counts, search and pagination.
pub(super) async fn visible(state: &SharedState, user: &AuthExtension) -> Result<Vec<Repository>> {
    user.require_scope("read:artifacts")?;
    let service = state.create_repository_service();
    let mut offset = 0;
    let mut out = vec![];
    loop {
        let (page, total) = service
            .list(
                offset,
                512,
                None,
                None,
                auth::listing_superset(Some(user)),
                None,
                None,
            )
            .await?;
        if page.is_empty() {
            break;
        }
        offset += page.len() as i64;
        let candidates = page
            .iter()
            .filter(|r| r.format.handler_key() == "oci")
            .map(|r| (r.id, r.visibility))
            .collect::<Vec<_>>();
        let readable = auth::readable_repo_ids(state, Some(user), &candidates)
            .await?
            .into_iter()
            .collect::<HashSet<_>>();
        out.extend(page.into_iter().filter(|r| readable.contains(&r.id)));
        if offset >= total {
            break;
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

pub(super) async fn named(
    state: &SharedState,
    user: &AuthExtension,
    key: &str,
) -> Result<Repository> {
    user.require_scope("read:artifacts")?;
    let repo = state.create_repository_service().get_by_key(key).await?;
    if repo.format.handler_key() != "oci"
        || auth::readable_repo_ids(state, Some(user), &[(repo.id, repo.visibility)])
            .await?
            .is_empty()
    {
        return Err(MISSING);
    }
    Ok(repo)
}

async fn resolve(
    state: &SharedState,
    user: &AuthExtension,
    key: &str,
    headers: &HeaderMap,
) -> Result<Repository> {
    if !headers
        .get("x-is-resource-name")
        .is_some_and(|v| v == "true")
    {
        if let Ok(number) = key.parse::<i64>() {
            let mut rows = visible(state, user)
                .await?
                .into_iter()
                .filter(|r| short_id(r.id) == number);
            let one = rows.next().ok_or(MISSING)?;
            if rows.next().is_some() {
                return Err(Error(Status::CONFLICT, "Use a project name"));
            }
            return Ok(one);
        }
    }
    named(state, user, key).await
}

fn public(repo: &Repository) -> bool {
    repo.visibility == RepositoryVisibility::Public
}
fn attributes(repo: &Repository) -> Value {
    json!({"public":public(repo).to_string()})
}
fn view(repo: &Repository, count: i64) -> Value {
    json!({"project_id":short_id(repo.id),"name":repo.key,
       "creation_time":repo.created_at,"update_time":repo.updated_at,
       "metadata":attributes(repo),"repo_count":count,"deleted":false})
}

async fn counts(state: &SharedState, repos: &[Repository]) -> Result<BTreeMap<Uuid, i64>> {
    let mut result = BTreeMap::new();
    for page in repos.chunks(500) {
        let ids = page.iter().map(|r| r.id).collect::<Vec<_>>();
        let rows: Vec<(Uuid, i64)> = arsenal_store::query_as(
            "SELECT repository_id, COUNT(DISTINCT name) FROM oci_tags \
             WHERE repository_id = ANY($1) GROUP BY repository_id",
        )
        .bind(ids)
        .fetch_all(&state.db)
        .await?;
        result.extend(rows);
    }
    Ok(result)
}

#[derive(Deserialize)]
pub(super) struct Exists {
    project_name: String,
}

pub(super) async fn head(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Query(query): Query<Exists>,
) -> Result<Status> {
    named(&state, &user, &query.project_name).await?;
    Ok(Status::OK)
}

pub(super) async fn list(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    uri: Uri,
    Query(query): Query<List>,
) -> Result<Response> {
    let filters = query.filter(&["name", "public"])?;
    let repos = visible(&state, &user).await?;
    let counts = counts(&state, &repos).await?;
    let rows = repos
        .iter()
        .filter(|r| query.name.as_ref().is_none_or(|v| r.key.contains(v)))
        .filter(|r| query.public.is_none_or(|v| public(r) == v))
        .filter(|r| {
            filters.iter().all(|(k, v, f)| match *k {
                "public" => public(r).to_string() == *v,
                _ => matches(&r.key, v, *f),
            })
        })
        .map(|r| view(r, *counts.get(&r.id).unwrap_or(&0)))
        .collect();
    query.send(
        uri,
        rows,
        &["name", "creation_time", "update_time", "repo_count"],
    )
}

pub(super) async fn get(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let r = resolve(&state, &user, &key, &headers).await?;
    let counts = counts(&state, std::slice::from_ref(&r)).await?;
    Ok(Json(view(&r, *counts.get(&r.id).unwrap_or(&0))))
}

pub(super) async fn statistics(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
) -> Result<Json<Value>> {
    let repos = visible(&state, &user).await?;
    let counts = counts(&state, &repos).await?;
    let readable = repos.iter().filter(|r| public(r)).collect::<Vec<_>>();
    let total: i64 = counts.values().sum();
    let open: i64 = readable.iter().filter_map(|r| counts.get(&r.id)).sum();
    Ok(Json(
        json!({"total_project_count":repos.len(),"public_project_count":readable.len(),
        "private_project_count":repos.len()-readable.len(),"total_repo_count":total,
        "public_repo_count":open,"private_repo_count":total-open}),
    ))
}

pub(super) async fn summary(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let r = resolve(&state, &user, &key, &headers).await?;
    let (repos, artifacts): (i64, i64) = arsenal_store::query_as(
        "SELECT COUNT(DISTINCT name), COUNT(*) FROM \
          (SELECT DISTINCT name, manifest_digest FROM oci_tags WHERE repository_id=$1) AS images",
    )
    .bind(r.id)
    .fetch_one(&state.db)
    .await?;
    Ok(Json(
        json!({"repo_count":repos,"artifact_count":artifacts,"quota":{"hard":{"storage":r.quota_bytes.unwrap_or(-1)}}}),
    ))
}

pub(super) async fn metadata(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    Ok(Json(attributes(
        &resolve(&state, &user, &key, &headers).await?,
    )))
}
pub(super) async fn metadata_key(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    Path((key, field)): Path<(String, String)>,
) -> Result<Json<Value>> {
    if field != "public" {
        return Err(MISSING);
    }
    metadata(State(state), CompatUser(user), headers, Path(key)).await
}

#[derive(Deserialize)]
pub(super) struct Search {
    q: String,
}
pub(super) async fn search(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Query(query): Query<Search>,
) -> Result<Json<Value>> {
    if query.q.trim().is_empty() {
        return Err(INVALID);
    }
    let repos = visible(&state, &user).await?;
    let counts = counts(&state, &repos).await?;
    let projects = repos
        .iter()
        .filter(|r| r.key.contains(&query.q))
        .map(|r| view(r, *counts.get(&r.id).unwrap_or(&0)))
        .collect::<Vec<_>>();
    let mut images = vec![];
    for page in repos.chunks(500) {
        let projects = page.iter().map(|r| (r.id, r)).collect::<BTreeMap<_, _>>();
        let rows: Vec<(Uuid, String, i64)> = arsenal_store::query_as(
            "SELECT t.repository_id, t.name, COUNT(DISTINCT t.manifest_digest) \
             FROM oci_tags t JOIN repositories r ON r.id=t.repository_id \
             WHERE t.repository_id=ANY($1) AND (r.key || '/' || t.name) LIKE $2 ESCAPE '!' \
             GROUP BY r.key,t.repository_id,t.name ORDER BY r.key,t.name",
        )
        .bind(projects.keys().copied().collect::<Vec<_>>())
        .bind(format!(
            "%{}%",
            query
                .q
                .replace('!', "!!")
                .replace('%', "!%")
                .replace('_', "!_")
        ))
        .fetch_all(&state.db)
        .await?;
        for (project, image, count) in rows {
            let Some(repo) = projects.get(&project) else {
                continue;
            };
            let name = format!("{}/{image}", repo.key);
            if name.contains(&query.q) {
                images.push(
                    json!({"project_id":short_id(repo.id),"project_name":repo.key,
                    "project_public":public(repo),"repository_name":name,"artifact_count":count}),
                );
            }
        }
    }
    Ok(Json(json!({"project":projects,"repository":images})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Project {
    project_name: Option<String>,
    public: Option<bool>,
    metadata: Option<BTreeMap<String, String>>,
    storage_limit: Option<i64>,
    registry_id: Option<i64>,
}
impl Project {
    fn native(&self) -> Result<Value> {
        if self.registry_id.unwrap_or(0) != 0 {
            return Err(UNSUPPORTED);
        }
        let mut payload = json!({});
        let mut open = self.public;
        if let Some(fields) = &self.metadata {
            for (key, value) in fields {
                if key != "public" {
                    return Err(UNSUPPORTED);
                }
                let value = value.parse::<bool>().map_err(|_| INVALID)?;
                if open.is_some_and(|v| v != value) {
                    return Err(INVALID);
                }
                open = Some(value);
            }
        }
        if let Some(value) = open {
            payload["visibility"] = json!(if value { "public" } else { "private" });
        }
        if let Some(limit) = self.storage_limit {
            if limit == 0 || limit < -1 {
                return Err(INVALID);
            }
            payload["quota_bytes"] = if limit == -1 {
                Value::Null
            } else {
                json!(limit)
            };
        }
        Ok(payload)
    }
}
pub(super) async fn create(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Json(project): Json<Project>,
) -> Result<Response> {
    user.require_unscoped_admin("Harbor project creation")?;
    let mut body = project.native()?;
    let key = project.project_name.ok_or(INVALID)?;
    body["key"] = json!(key);
    body["name"] = json!(key);
    body["format"] = json!("docker");
    body["repo_type"] = json!("local");
    if body["visibility"].is_null() {
        body["visibility"] = json!("private");
    }
    let repo = repositories::create_repository(
        State(state),
        Extension(Some(user)),
        Bytes::from(body.to_string()),
    )
    .await?
    .0;
    created(
        format!("/api/v2.0/projects/{}", short_id(repo.id)),
        json!({"project_id":short_id(repo.id),"name":repo.key}),
    )
}

pub(super) async fn update(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(project): Json<Project>,
) -> Result<Status> {
    let repo = resolve(&state, &user, &key, &headers).await?;
    if project
        .project_name
        .as_ref()
        .is_some_and(|n| *n != repo.key)
    {
        return Err(UNSUPPORTED);
    }
    let payload = serde_json::from_value(project.native()?).map_err(|_| INVALID)?;
    let _ = repositories::update_repository(
        State(state),
        Extension(Some(user)),
        Path(repo.key),
        crate::api::extractors::Json(payload),
    )
    .await?;
    Ok(Status::OK)
}

pub(super) async fn update_metadata(
    state: State<SharedState>,
    user: CompatUser,
    headers: HeaderMap,
    Path((key, field)): Path<(String, String)>,
    Json(metadata): Json<BTreeMap<String, String>>,
) -> Result<Status> {
    if field != "public" || metadata.len() != 1 || !metadata.contains_key(&field) {
        return Err(UNSUPPORTED);
    }
    let project = Project {
        project_name: None,
        public: None,
        metadata: Some(metadata),
        storage_limit: None,
        registry_id: None,
    };
    update(state, user, headers, Path(key), Json(project)).await
}
