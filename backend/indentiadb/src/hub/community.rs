//! Hub community API: collections, likes, gated access requests and discussions/PRs.
use super::store::{list, load, remove, save, update, valid_part, valid_slug};
use super::{
    can_read, gated_allowed, now, repo_ident, repo_meta, require_read_meta, require_write_meta,
};
use crate::db::{sha, ApiResult, Db};
use crate::{json, Code, Extension, Identity, Json, Router, State, Value};
use axum::extract::{OriginalUri, Path, Query};
use axum::routing::{get, patch, post};
use std::collections::BTreeMap;

pub(super) const ACCESS: &str = "hubAccessRequests";
const COLLECTIONS: &str = "hubCollections";
const LIKES: &str = "hubLikes";
const DISCUSSIONS: &str = "hubDiscussions";

pub(super) fn router() -> Router<Db> {
    Router::new()
        .route(
            "/api/collections",
            get(collections_list).post(collections_create),
        )
        .route(
            "/api/collections/{owner}/{slug}",
            get(collections_get)
                .patch(collections_patch)
                .delete(collections_delete),
        )
        .route(
            "/api/collections/{owner}/{slug}/items",
            post(collection_add_item),
        )
        .route(
            "/api/collections/{owner}/{slug}/items/{id}",
            patch(collection_patch_item).delete(collection_remove_item),
        )
        .route("/api/models/{ns}/{name}/like", post(like).delete(unlike))
        .route("/api/datasets/{ns}/{name}/like", post(like).delete(unlike))
        .route("/api/models/{ns}/{name}/likers", get(likers))
        .route("/api/datasets/{ns}/{name}/likers", get(likers))
        .route("/api/hub/access-requests", get(access_all))
        .route(
            "/api/hub/repos/{rtype}/{ns}/{name}/access-requests",
            get(access_list).post(access_request),
        )
        .route(
            "/api/hub/repos/{rtype}/{ns}/{name}/access-requests/{id}",
            patch(access_decide),
        )
        .route(
            "/api/models/{ns}/{name}/discussions",
            get(discussions_list).post(discussion_create),
        )
        .route(
            "/api/datasets/{ns}/{name}/discussions",
            get(discussions_list).post(discussion_create),
        )
        .route(
            "/api/models/{ns}/{name}/discussions/{num}",
            get(discussion_get).patch(discussion_patch),
        )
        .route(
            "/api/datasets/{ns}/{name}/discussions/{num}",
            get(discussion_get).patch(discussion_patch),
        )
        .route(
            "/api/models/{ns}/{name}/discussions/{num}/comment",
            post(discussion_comment),
        )
        .route(
            "/api/datasets/{ns}/{name}/discussions/{num}/comment",
            post(discussion_comment),
        )
        .route(
            "/api/models/{ns}/{name}/discussions/{num}/comment/{id}/edit",
            post(comment_edit),
        )
        .route(
            "/api/datasets/{ns}/{name}/discussions/{num}/comment/{id}/edit",
            post(comment_edit),
        )
        .route(
            "/api/models/{ns}/{name}/discussions/{num}/comment/{id}/hide",
            post(comment_hide),
        )
        .route(
            "/api/datasets/{ns}/{name}/discussions/{num}/comment/{id}/hide",
            post(comment_hide),
        )
        .route(
            "/api/models/{ns}/{name}/discussions/{num}/merge",
            post(discussion_merge),
        )
        .route(
            "/api/datasets/{ns}/{name}/discussions/{num}/merge",
            post(discussion_merge),
        )
        .route(
            "/api/models/{ns}/{name}/discussions/{num}/status",
            post(discussion_status),
        )
        .route(
            "/api/datasets/{ns}/{name}/discussions/{num}/status",
            post(discussion_status),
        )
        .route(
            "/api/models/{ns}/{name}/discussions/{num}/title",
            post(discussion_title),
        )
        .route(
            "/api/datasets/{ns}/{name}/discussions/{num}/title",
            post(discussion_title),
        )
}

fn kind_from_path(path: &str) -> &'static str {
    if path.starts_with("/api/datasets/") {
        "datasets"
    } else {
        "models"
    }
}

fn kind_to_rtype(kind: &str) -> &'static str {
    if kind == "datasets" || kind == "dataset" {
        "dataset"
    } else {
        "model"
    }
}

// ------------------------------------------------------------- collections

fn slugify(title: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in title.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "collection".into()
    } else {
        out.chars()
            .take(72)
            .collect::<String>()
            .trim_end_matches('-')
            .to_string()
    }
}

async fn collection_visible(_db: &Db, user: &Identity, c: &Value) -> ApiResult<bool> {
    if user.admin || c["owner"] == user.name {
        return Ok(true);
    }
    let private = c["private"].as_bool().unwrap_or(false);
    if !private {
        return Ok(true);
    }
    Ok(user.allows(
        &format!("collections/{}", c["owner"].as_str().unwrap_or_default()),
        "read",
    ))
}

fn collection_ok(owner: &str, slug: &str) -> bool {
    valid_part(owner, 96) && valid_slug(slug)
}

async fn collections_list(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let mut items = Vec::new();
    for (_, c) in list(&db, COLLECTIONS).await? {
        if q.get("owner").is_some_and(|o| c["owner"] != o.as_str()) {
            continue;
        }
        if collection_visible(&db, &user, &c).await? {
            items.push(c);
        }
    }
    Ok(Json(json!({"items": items, "next_cursor": null})))
}

#[derive(serde::Deserialize)]
struct CollectionCreate {
    title: String,
    #[serde(default)]
    namespace: Option<String>,
    #[serde(default, alias = "visibility")]
    private: Option<Value>,
    #[serde(default)]
    description: Option<String>,
}
fn private_flag(v: &Option<Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.as_str(), "private" | "true" | "1"),
        _ => false,
    }
}

async fn collections_create(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(input): Json<CollectionCreate>,
) -> ApiResult<Json<Value>> {
    let title = input.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 60 {
        return Err(Code::BAD_REQUEST);
    }
    let owner = input.namespace.clone().unwrap_or_else(|| user.name.clone());
    if !valid_part(&owner, 96) {
        return Err(Code::BAD_REQUEST);
    }
    if owner != user.name && !user.admin && !user.allows(&format!("collections/{owner}"), "write") {
        return Err(Code::FORBIDDEN);
    }
    let mut slug = slugify(&title);
    let mut suffix = 1;
    while load(&db, COLLECTIONS, &format!("{owner}/{slug}"))
        .await?
        .is_some()
    {
        suffix += 1;
        slug = format!("{}-{suffix}", slugify(&title));
    }
    let private = private_flag(&input.private);
    let c = json!({
        "repository": owner,
        "path": slug,
        "sha256": sha(format!("{owner}/{slug}")),
        "id": format!("{owner}/{slug}"),
        "slug": slug,
        "owner": owner,
        "title": title,
        "description": input.description.unwrap_or_default(),
        "private": private,
        "items": [],
        "created": now(),
        "updated": now(),
    });
    save(&db, COLLECTIONS, &format!("{owner}/{slug}"), &c).await?;
    Ok(Json(c))
}

async fn collections_get(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((owner, slug)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    if !collection_ok(&owner, &slug) {
        return Err(Code::NOT_FOUND);
    }
    let (_, c) = load(&db, COLLECTIONS, &format!("{owner}/{slug}"))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if !collection_visible(&db, &user, &c).await? {
        return Err(Code::NOT_FOUND);
    }
    let mut items = Vec::new();
    for item in c["items"].as_array().cloned().unwrap_or_default() {
        if item_visible(&db, &user, &item).await? {
            items.push(item);
        }
    }
    let mut out = c.clone();
    out["items"] = json!(items);
    Ok(Json(out))
}

async fn item_visible(db: &Db, user: &Identity, item: &Value) -> ApiResult<bool> {
    let typ = item["type"].as_str().unwrap_or("model");
    let rtype = if typ == "dataset" { "dataset" } else { "model" };
    let id = item["id"].as_str().unwrap_or_default();
    let Some((ns, name)) = id.split_once('/') else {
        return Ok(true);
    };
    if let Some(meta) = repo_meta(db, rtype, ns, name).await? {
        return can_read(db, Some(user), &meta).await;
    }
    Ok(true)
}

async fn collections_patch(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((owner, slug)): Path<(String, String)>,
    Json(p): Json<CollectionCreate>,
) -> ApiResult<Json<Value>> {
    let (_, mut c) = load(&db, COLLECTIONS, &format!("{owner}/{slug}"))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if !collection_visible(&db, &user, &c).await? || (c["owner"] != user.name && !user.admin) {
        return Err(Code::FORBIDDEN);
    }
    if !p.title.trim().is_empty() {
        c["title"] = json!(p.title.trim());
    }
    if let Some(d) = p.description {
        c["description"] = json!(d);
    }
    if let Some(v) = p.private {
        c["private"] = json!(private_flag(&Some(v)));
    }
    c["updated"] = json!(now());
    save(&db, COLLECTIONS, &format!("{owner}/{slug}"), &c).await?;
    Ok(Json(c))
}

async fn collections_delete(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((owner, slug)): Path<(String, String)>,
) -> ApiResult<Code> {
    let (_, c) = load(&db, COLLECTIONS, &format!("{owner}/{slug}"))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if !user.admin
        && c["owner"] != user.name
        && !user.allows(&format!("collections/{owner}"), "write")
    {
        return Err(Code::FORBIDDEN);
    }
    remove(&db, COLLECTIONS, &format!("{owner}/{slug}")).await?;
    Ok(Code::NO_CONTENT)
}

#[derive(serde::Deserialize)]
struct ItemInput {
    #[serde(alias = "item_id")]
    item_id: String,
    #[serde(alias = "item_type", default = "default_item_type")]
    item_type: String,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    position: Option<i64>,
    #[serde(default)]
    exists_ok: bool,
}
fn default_item_type() -> String {
    "model".into()
}

async fn collection_add_item(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((owner, slug)): Path<(String, String)>,
    Json(input): Json<ItemInput>,
) -> ApiResult<Json<Value>> {
    let (_, mut c) = load(&db, COLLECTIONS, &format!("{owner}/{slug}"))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if c["owner"] != user.name
        && !user.admin
        && !user.allows(&format!("collections/{owner}"), "write")
    {
        return Err(Code::FORBIDDEN);
    }
    let typ = match input.item_type.as_str() {
        "model" | "dataset" | "collection" | "space" => input.item_type.as_str(),
        _ => return Err(Code::BAD_REQUEST),
    };
    let item_id = input.item_id.trim();
    if item_id.is_empty() || item_id.len() > 255 {
        return Err(Code::BAD_REQUEST);
    }
    let mut items = c["items"].as_array().cloned().unwrap_or_default();
    if items.iter().any(|i| i["type"] == typ && i["id"] == item_id) {
        if input.exists_ok {
            return Ok(Json(c));
        }
        return Err(Code::CONFLICT);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let item = json!({
        "id": id,
        "uuid": id,
        "type": typ,
        "item_type": typ,
        "item_id": item_id,
        "note": input.note.unwrap_or_default(),
        "position": input.position.unwrap_or(items.len() as i64),
        "created": now(),
    });
    items.push(item);
    c["items"] = json!(items);
    c["updated"] = json!(now());
    save(&db, COLLECTIONS, &format!("{owner}/{slug}"), &c).await?;
    Ok(Json(c))
}

#[derive(serde::Deserialize)]
struct ItemPatch {
    note: Option<String>,
    position: Option<i64>,
}

async fn collection_patch_item(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((owner, slug, id)): Path<(String, String, String)>,
    Json(p): Json<ItemPatch>,
) -> ApiResult<Json<Value>> {
    let (_, mut c) = load(&db, COLLECTIONS, &format!("{owner}/{slug}"))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if c["owner"] != user.name
        && !user.admin
        && !user.allows(&format!("collections/{owner}"), "write")
    {
        return Err(Code::FORBIDDEN);
    }
    let mut items = c["items"].as_array().cloned().unwrap_or_default();
    let item = items
        .iter_mut()
        .find(|i| i["id"] == id || i["uuid"] == id)
        .ok_or(Code::NOT_FOUND)?;
    if let Some(note) = p.note {
        item["note"] = json!(note);
    }
    if let Some(pos) = p.position {
        item["position"] = json!(pos);
    }
    c["items"] = json!(items);
    c["updated"] = json!(now());
    save(&db, COLLECTIONS, &format!("{owner}/{slug}"), &c).await?;
    Ok(Json(c))
}

async fn collection_remove_item(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((owner, slug, id)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let (_, mut c) = load(&db, COLLECTIONS, &format!("{owner}/{slug}"))
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if c["owner"] != user.name
        && !user.admin
        && !user.allows(&format!("collections/{owner}"), "write")
    {
        return Err(Code::FORBIDDEN);
    }
    let mut items = c["items"].as_array().cloned().unwrap_or_default();
    let before = items.len();
    items.retain(|i| i["id"] != id && i["uuid"] != id);
    if items.len() == before {
        return Err(Code::NOT_FOUND);
    }
    c["items"] = json!(items);
    c["updated"] = json!(now());
    save(&db, COLLECTIONS, &format!("{owner}/{slug}"), &c).await?;
    Ok(Json(c))
}

// ----------------------------------------------------------------- likes

fn like_repo_path(rtype: &str, ns: &str, name: &str) -> (String, String) {
    (format!("{ns}/{name}"), format!("{rtype}/{ns}/{name}"))
}

async fn refresh_likes(db: &Db, rtype: &str, ns: &str, name: &str) -> ApiResult<()> {
    let count = list(db, LIKES)
        .await?
        .into_iter()
        .filter(|(_, l)| l["repo_type"] == rtype && l["ns"] == ns && l["name"] == name)
        .count() as u64;
    let _ = update(db, super::REPOS, &super::repo_key(rtype, ns, name), |old| {
        let Some(mut m) = old else {
            return Err(Code::NOT_FOUND);
        };
        m["likes"] = json!(count);
        Ok(m)
    })
    .await;
    Ok(())
}

async fn like(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let rtype = kind_to_rtype(kind);
    let _ = require_read_meta(&db, Some(&user), rtype, &ns, &name).await?;
    let (path, repo) = like_repo_path(rtype, &ns, &name);
    let key = format!("{rtype}/{ns}/{name}/{}", user.name);
    let data = json!({
        "repository": repo, "path": path, "sha256": sha(&key),
        "user": user.name, "repo_type": rtype, "ns": ns, "name": name, "created": now()
    });
    save(&db, LIKES, &key, &data).await?;
    refresh_likes(&db, rtype, &ns, &name).await?;
    Ok(Json(json!({"liked": true})))
}

async fn unlike(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let rtype = kind_to_rtype(kind);
    let key = format!("{rtype}/{ns}/{name}/{}", user.name);
    remove(&db, LIKES, &key).await?;
    refresh_likes(&db, rtype, &ns, &name).await?;
    Ok(Json(json!({"liked": false})))
}

async fn likers(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let rtype = kind_to_rtype(kind);
    let _ = require_read_meta(&db, Some(&user), rtype, &ns, &name).await?;
    let mut users = Vec::new();
    for (_, l) in list(&db, LIKES).await? {
        if l["repo_type"] == rtype && l["ns"] == ns && l["name"] == name {
            users.push(l["user"].clone());
        }
    }
    Ok(Json(json!({"likers": users, "count": users.len()})))
}

// ---------------------------------------------------- gated access requests

async fn access_all(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
) -> ApiResult<Json<Value>> {
    if !user.admin {
        return Err(Code::FORBIDDEN);
    }
    let mut items = Vec::new();
    for (_, a) in list(&db, ACCESS).await? {
        items.push(a);
    }
    items.sort_by(|a, b| {
        b["created"]
            .as_str()
            .unwrap_or("")
            .cmp(a["created"].as_str().unwrap_or(""))
    });
    Ok(Json(json!({"items": items})))
}

pub(super) async fn access_request(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((rtype, ns, name)): Path<(String, String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let meta = repo_meta(&db, &rtype, &ns, &name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if !meta["gated"].is_object() {
        return Err(Code::BAD_REQUEST);
    }
    // Already approved?
    if gated_allowed(&db, &meta, &user.name).await? {
        return Ok(Json(json!({"status": "approved"})));
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let repo = repo_ident(&meta);
    let auto = meta["gated"]["mode"] == "automatic";
    let record = json!({
        "repository": repo, "path": format!("{rtype}/{ns}/{name}"), "sha256": sha(format!("{repo}/{id}")),
        "id": id, "repo": repo, "repo_type": rtype, "ns": ns, "name": name,
        "user": user.name, "state": if auto { "approved" } else { "pending" },
        "fields": body, "created": now(),
        "decided_by": if auto { json!(user.name) } else { Value::Null },
        "decided_at": if auto { json!(now()) } else { Value::Null },
    });
    save(&db, ACCESS, &format!("{repo}/{id}"), &record).await?;
    Ok(Json(record))
}

pub(super) async fn access_list(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((rtype, ns, name)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let meta = require_write_meta(&db, &user, &rtype, &ns, &name).await?;
    let repo = repo_ident(&meta);
    let mut items = Vec::new();
    for (_, a) in list(&db, ACCESS).await? {
        if a["repo"] == repo {
            items.push(a);
        }
    }
    Ok(Json(json!({"items": items})))
}

#[derive(serde::Deserialize)]
pub(super) struct AccessDecision {
    state: String,
}
pub(super) async fn access_decide(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((rtype, ns, name, id)): Path<(String, String, String, String)>,
    Json(d): Json<AccessDecision>,
) -> ApiResult<Json<Value>> {
    let meta = require_write_meta(&db, &user, &rtype, &ns, &name).await?;
    if !matches!(d.state.as_str(), "approved" | "rejected") {
        return Err(Code::BAD_REQUEST);
    }
    let repo = repo_ident(&meta);
    let key = format!("{repo}/{id}");
    let (_, mut a) = load(&db, ACCESS, &key).await?.ok_or(Code::NOT_FOUND)?;
    a["state"] = json!(d.state);
    a["decided_by"] = json!(user.name);
    a["decided_at"] = json!(now());
    save(&db, ACCESS, &key, &a).await?;
    Ok(Json(a))
}

// ------------------------------------------------- discussions and PRs

fn discussion_repo(kind: &str, ns: &str, name: &str) -> (&'static str, String, String) {
    let rtype = kind_to_rtype(kind);
    (
        rtype,
        format!("{ns}/{name}"),
        format!("{rtype}/{ns}/{name}"),
    )
}

async fn discussions_list(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (rtype, path, repo) = discussion_repo(kind, &ns, &name);
    let _ = require_read_meta(&db, Some(&user), rtype, &ns, &name).await?;
    let mut items = Vec::new();
    for (_, d) in list(&db, DISCUSSIONS).await? {
        if d["repo"] == repo && d["path"] == path {
            items.push(d);
        }
    }
    items.sort_by_key(|d| d["num"].as_i64().unwrap_or(0));
    Ok(Json(json!({"discussions": items})))
}

#[derive(serde::Deserialize)]
struct DiscussionCreate {
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    is_pull_request: Option<bool>,
    #[serde(default)]
    body: Option<String>,
}

async fn next_discussion_num(db: &Db, repo: &str, path: &str) -> ApiResult<i64> {
    let mut max = 0;
    for (_, d) in list(db, DISCUSSIONS).await? {
        if d["repo"] == repo && d["path"] == path {
            max = max.max(d["num"].as_i64().unwrap_or(0));
        }
    }
    Ok(max + 1)
}

async fn discussion_create(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name)): Path<(String, String)>,
    Json(input): Json<DiscussionCreate>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (rtype, path, repo) = discussion_repo(kind, &ns, &name);
    let _ = require_write_meta(&db, &user, rtype, &ns, &name).await?;
    let title = input.title.trim();
    if title.is_empty() || title.len() > 200 {
        return Err(Code::BAD_REQUEST);
    }
    let num = next_discussion_num(&db, &repo, &path).await?;
    let body = input.description.or(input.body).unwrap_or_default();
    let key = format!("{repo}/discussion/{path}/{num}");
    let record = json!({
        "repository": repo, "path": format!("{path}#{num}"), "sha256": sha(&key),
        "num": num, "repo": repo, "repo_type": rtype, "ns": ns, "name": name,
        "title": title, "status": "open",
        "is_pull_request": input.is_pull_request.unwrap_or(false),
        "author": user.name, "created": now(), "updated": now(),
        "comments": [],
        "events": [{"id": uuid::Uuid::new_v4().simple().to_string(), "author": user.name, "body": body, "created": now()}],
        "merged": false,
    });
    save(&db, DISCUSSIONS, &format!("{repo}/{num}"), &record).await?;
    Ok(Json(record))
}

async fn load_discussion(
    db: &Db,
    user: &Identity,
    kind: &str,
    ns: &str,
    name: &str,
    num: i64,
) -> ApiResult<(String, Value)> {
    let (rtype, path, repo) = discussion_repo(kind, ns, name);
    let _ = require_read_meta(db, Some(user), rtype, ns, name).await?;
    let key = format!("{repo}/{num}");
    let (_, d) = load(db, DISCUSSIONS, &key).await?.ok_or(Code::NOT_FOUND)?;
    if d["repo"] != repo || d["path"] != path {
        return Err(Code::NOT_FOUND);
    }
    Ok((key, d))
}

async fn discussion_get(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name, num)): Path<(String, String, i64)>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    Ok(Json(
        load_discussion(&db, &user, kind, &ns, &name, num).await?.1,
    ))
}

async fn discussion_patch(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name, num)): Path<(String, String, i64)>,
    Json(input): Json<DiscussionCreate>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (key, mut d) = load_discussion(&db, &user, kind, &ns, &name, num).await?;
    let (rtype, _, _) = discussion_repo(kind, &ns, &name);
    let _ = require_write_meta(&db, &user, rtype, &ns, &name).await?;
    if !input.title.trim().is_empty() {
        d["title"] = json!(input.title.trim());
    }
    d["updated"] = json!(now());
    save(&db, DISCUSSIONS, &key, &d).await?;
    Ok(Json(d))
}

async fn discussion_comment(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name, num)): Path<(String, String, i64)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (key, mut d) = load_discussion(&db, &user, kind, &ns, &name, num).await?;
    let (rtype, _, _) = discussion_repo(kind, &ns, &name);
    let _ = require_read_meta(&db, Some(&user), rtype, &ns, &name).await?;
    let text = body["comment"]
        .as_str()
        .or_else(|| body["body"].as_str())
        .unwrap_or("");
    if text.trim().is_empty() || text.len() > 20000 {
        return Err(Code::BAD_REQUEST);
    }
    let comment = json!({"id": uuid::Uuid::new_v4().simple().to_string(), "author": user.name, "body": text, "created": now(), "hidden": false});
    if let Some(arr) = d["comments"].as_array_mut() {
        arr.push(comment.clone());
    } else {
        d["comments"] = json!([comment]);
    }
    d["updated"] = json!(now());
    save(&db, DISCUSSIONS, &key, &d).await?;
    Ok(Json(d))
}

fn comment_id(body: &Value, path_id: &str) -> String {
    body["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(path_id)
        .to_string()
}

async fn comment_edit(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name, num, id)): Path<(String, String, i64, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (key, mut d) = load_discussion(&db, &user, kind, &ns, &name, num).await?;
    let target = comment_id(&body, &id);
    let new_content = body["new_content"]
        .as_str()
        .or_else(|| body["comment"].as_str())
        .unwrap_or("");
    if new_content.trim().is_empty() {
        return Err(Code::BAD_REQUEST);
    }
    if let Some(arr) = d["comments"].as_array_mut() {
        if let Some(c) = arr.iter_mut().find(|c| c["id"] == target.as_str()) {
            if c["author"] != user.name && !user.admin {
                return Err(Code::FORBIDDEN);
            }
            c["body"] = json!(new_content);
            c["edited"] = json!({"by": user.name, "at": now()});
        } else {
            return Err(Code::NOT_FOUND);
        }
    } else {
        return Err(Code::NOT_FOUND);
    }
    d["updated"] = json!(now());
    save(&db, DISCUSSIONS, &key, &d).await?;
    Ok(Json(d))
}

async fn comment_hide(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name, num, id)): Path<(String, String, i64, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (key, mut d) = load_discussion(&db, &user, kind, &ns, &name, num).await?;
    let target = comment_id(&body, &id);
    let hidden = body["hidden"].as_bool().unwrap_or(true);
    if let Some(arr) = d["comments"].as_array_mut() {
        if let Some(c) = arr.iter_mut().find(|c| c["id"] == target.as_str()) {
            if c["author"] != user.name && !user.admin {
                return Err(Code::FORBIDDEN);
            }
            c["hidden"] = json!(hidden);
        } else {
            return Err(Code::NOT_FOUND);
        }
    } else {
        return Err(Code::NOT_FOUND);
    }
    d["updated"] = json!(now());
    save(&db, DISCUSSIONS, &key, &d).await?;
    Ok(Json(d))
}

async fn discussion_merge(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name, num)): Path<(String, String, i64)>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (key, mut d) = load_discussion(&db, &user, kind, &ns, &name, num).await?;
    let (rtype, _, _) = discussion_repo(kind, &ns, &name);
    let _ = require_write_meta(&db, &user, rtype, &ns, &name).await?;
    d["status"] = json!("closed");
    d["merged"] = json!(true);
    d["merged_by"] = json!(user.name);
    d["merged_at"] = json!(now());
    d["updated"] = json!(now());
    save(&db, DISCUSSIONS, &key, &d).await?;
    Ok(Json(d))
}

async fn discussion_status(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name, num)): Path<(String, String, i64)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (key, mut d) = load_discussion(&db, &user, kind, &ns, &name, num).await?;
    let status = body["status"].as_str().unwrap_or("");
    if !matches!(status, "open" | "closed") {
        return Err(Code::BAD_REQUEST);
    }
    d["status"] = json!(status);
    d["updated"] = json!(now());
    save(&db, DISCUSSIONS, &key, &d).await?;
    Ok(Json(d))
}

async fn discussion_title(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    OriginalUri(uri): OriginalUri,
    Path((ns, name, num)): Path<(String, String, i64)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let kind = kind_from_path(uri.path());
    let (key, mut d) = load_discussion(&db, &user, kind, &ns, &name, num).await?;
    let title = body["title"].as_str().unwrap_or("").trim();
    if title.is_empty() {
        return Err(Code::BAD_REQUEST);
    }
    d["title"] = json!(title);
    d["updated"] = json!(now());
    save(&db, DISCUSSIONS, &key, &d).await?;
    Ok(Json(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_safe_and_stable() {
        assert_eq!(slugify("Nederlandse LLMs!"), "nederlandse-llms");
        assert_eq!(slugify("  --  "), "collection");
        assert_eq!(slugify("a".repeat(100).as_str()).len(), 72);
    }

    #[test]
    fn private_flag_accepts_bool_and_visibility_strings() {
        assert!(private_flag(&Some(json!(true))));
        assert!(private_flag(&Some(json!("private"))));
        assert!(private_flag(&Some(json!("true"))));
        assert!(!private_flag(&Some(json!("public"))));
        assert!(!private_flag(&None));
    }

    #[test]
    fn kind_and_repo_helpers() {
        assert_eq!(kind_to_rtype("datasets"), "dataset");
        assert_eq!(kind_to_rtype("models"), "model");
        assert_eq!(kind_from_path("/api/models/a/b/like"), "models");
        assert_eq!(kind_from_path("/api/datasets/a/b/like"), "datasets");
        let (rtype, path, repo) = discussion_repo("datasets", "acme", "qa");
        assert_eq!(rtype, "dataset");
        assert_eq!(path, "acme/qa");
        assert_eq!(repo, "dataset/acme/qa");
    }
}
