//! Repository browse tree (N2.3): `GET|DELETE
//! /v1/repositories/{name}/browse[?path=<folder>]` (REQ-NEXUS-REPOS-015,
//! 016).
//!
//! Nexus keeps a separate browse-node table that a background job fills
//! after every upload, so the tree lags the content by a moment: clients
//! poll it, and a folder deleted through the tree right after an upload
//! keeps the content the tree has not seen yet. The fork has no such
//! table; the tree here is derived from the native artifact paths (folders
//! are the path prefixes) and only counts artifacts older than
//! [`SETTLE_SECS`], which gives the same observable lag on both the listing
//! and the delete.
//!
//! Group repositories list their own native rows only (the fork stores no
//! group content), which is an empty tree.

use arsenal_store::StorePool;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::escape_like_literal;
use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::ids;
use crate::services::artifact_service::ArtifactService;

use super::handlers;

/// Age an artifact needs before it shows up in (and can be deleted
/// through) the browse tree.
pub const SETTLE_SECS: f64 = 2.0;

#[derive(Debug, Deserialize)]
pub struct BrowseQuery {
    path: Option<String>,
}

/// The folder a `path` parameter names, without leading or trailing `/`;
/// `""` is the root.
pub fn folder(path: Option<&str>) -> String {
    path.unwrap_or("").trim_matches('/').to_string()
}

/// `folder` as the prefix every path below it starts with.
fn prefix(folder: &str) -> String {
    if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    }
}

/// One child segment of a folder: a subfolder, a file, or (if the native
/// paths have both `x` and `x/...`) both.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct Child {
    pub segment: String,
    pub folder: bool,
    pub asset: Option<Uuid>,
}

/// The Nexus browse nodes for the children of `folder` in `repo`.
pub fn nodes(repo: &str, folder: &str, children: &[Child]) -> Vec<Value> {
    let base = prefix(folder);
    let mut out = Vec::new();
    for c in children {
        let id = format!("{base}{}", c.segment);
        if c.folder {
            out.push(json!({
                "id": id,
                "text": c.segment,
                "type": "folder",
                "leaf": false,
                "componentId": null,
                "assetId": null,
                "packageUrl": null,
            }));
        }
        if let Some(asset) = c.asset {
            // raw: one component per file, so both ids name the artifact
            let token = ids::encode(repo, asset);
            out.push(json!({
                "id": id,
                "text": c.segment,
                "type": "asset",
                "leaf": true,
                "componentId": token,
                "assetId": token,
                "packageUrl": null,
            }));
        }
    }
    out
}

async fn children(
    db: &StorePool,
    repository_id: Uuid,
    folder: &str,
) -> arsenal_store::Result<Vec<Child>> {
    let base = prefix(folder);
    arsenal_store::query_as::<_, Child>(
        r#"
        WITH t AS (
            SELECT id, substr(ltrim(path, '/'), $2) AS rest
            FROM artifacts
            WHERE repository_id = $1
              AND is_deleted = false
              AND created_at <= now() - make_interval(secs => $4)
              AND ltrim(path, '/') LIKE $3 ESCAPE '\'
        )
        SELECT split_part(rest, '/', 1) AS segment,
               bool_or(strpos(rest, '/') > 0) AS folder,
               min(id) FILTER (WHERE strpos(rest, '/') = 0) AS asset
        FROM t
        WHERE split_part(rest, '/', 1) <> ''
        GROUP BY 1
        ORDER BY 1
        "#,
    )
    .bind(repository_id)
    .bind(base.chars().count() as i32 + 1)
    .bind(format!("{}%", escape_like_literal(&base)))
    .bind(SETTLE_SECS)
    .fetch_all(db)
    .await
}

/// The settled artifacts at `folder` or below it.
async fn below(
    db: &StorePool,
    repository_id: Uuid,
    folder: &str,
) -> arsenal_store::Result<Vec<(Uuid, String)>> {
    arsenal_store::query_as::<_, (Uuid, String)>(
        r#"
        SELECT id, path FROM artifacts
        WHERE repository_id = $1
          AND is_deleted = false
          AND created_at <= now() - make_interval(secs => $4)
          AND (ltrim(path, '/') = $2 OR ltrim(path, '/') LIKE $3 ESCAPE '\')
        ORDER BY path
        "#,
    )
    .bind(repository_id)
    .bind(folder)
    .bind(format!("{}/%", escape_like_literal(folder)))
    .bind(SETTLE_SECS)
    .fetch_all(db)
    .await
}

/// The repository behind `name` if the caller may `action` its content
/// (or browse it, for reads); unknown or unreadable is a Siesta 404, a
/// readable repository without `action` a Siesta 403.
pub(crate) async fn resolve(
    state: &SharedState,
    user: &NexusUser,
    authz: &Authz,
    name: &str,
    action: &str,
) -> Result<handlers::Resolved, Response> {
    resolve_hiding(state, user, authz, name, action, StatusCode::NOT_FOUND).await
}

/// Like [`resolve`], but a known repository the caller may neither browse
/// nor read answers `unreadable` (the component and asset listings answer
/// `403` there, Nexus's `getReadableRepository`; REQ-NEXUS-SECURITY-023).
pub(crate) async fn resolve_hiding(
    state: &SharedState,
    user: &NexusUser,
    authz: &Authz,
    name: &str,
    action: &str,
    unreadable: StatusCode,
) -> Result<handlers::Resolved, Response> {
    let not_found = || NexusError::siesta(StatusCode::NOT_FOUND).into_response();
    let r = match handlers::find(state, name).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(not_found()),
        Err(e) => return Err(e.into_response()),
    };
    let perms = authz.permissions_of(&handlers::principal_of(user)).await;
    let view =
        |a: &str| perms.permits_str(&format!("nexus:repository-view:{}:{name}:{a}", r.format));
    if !(view("browse") || view("read")) {
        return Err(NexusError::siesta(unreadable).into_response());
    }
    if action != "browse" && !view(action) {
        return Err(NexusError::siesta(StatusCode::FORBIDDEN).into_response());
    }
    Ok(r)
}

fn db_err(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// `GET /v1/repositories/{name}/browse[?path=]` (REQ-NEXUS-REPOS-015).
pub async fn list(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(name): Path<String>,
    Query(q): Query<BrowseQuery>,
) -> Response {
    let r = match resolve(&state, &user, &authz, &name, "browse").await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let dir = folder(q.path.as_deref());
    match children(&state.db, r.repo.id, &dir).await {
        Ok(c) => Json(nodes(&r.repo.key, &dir, &c)).into_response(),
        Err(e) => db_err(e),
    }
}

/// `DELETE /v1/repositories/{name}/browse?path=<folder>` (REQ-NEXUS-REPOS-016):
/// 204 at once, the settled content at or below the folder is deleted in
/// the background through the native delete.
pub async fn delete(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(name): Path<String>,
    Query(q): Query<BrowseQuery>,
) -> Response {
    let dir = folder(q.path.as_deref());
    let r = match resolve(&state, &user, &authz, &name, "delete").await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    if dir.is_empty() {
        return NexusError::siesta(StatusCode::BAD_REQUEST).into_response();
    }
    let targets = match below(&state.db, r.repo.id, &dir).await {
        Ok(t) => t,
        Err(e) => return db_err(e),
    };
    if targets.is_empty() {
        return StatusCode::NO_CONTENT.into_response();
    }
    let storage = match state.storage_for_repo(&r.repo.storage_location()) {
        Ok(s) => s,
        Err(e) => return NexusError::from(e).into_response(),
    };
    let service = ArtifactService::new(state.db.clone(), storage);
    let actor = user.0;
    let key = r.repo.key;
    let db = state.db.clone();
    tokio::spawn(async move {
        for (id, path) in targets {
            if crate::compat::lifecycle::guard::delete_refused(&db, &key, &path).await {
                // Promoted into a live release bundle: the folder delete keeps it.
                continue;
            }
            if let Err(e) = service.delete_by(id, Some(&actor)).await {
                tracing::warn!(repo = %key, artifact = %id, error = %e, "nexus browse delete: artifact skipped");
            }
        }
    });
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn child(segment: &str, folder: bool, asset: Option<Uuid>) -> Child {
        Child {
            segment: segment.into(),
            folder,
            asset,
        }
    }

    #[test]
    fn folder_trims_slashes_and_defaults_to_the_root() {
        assert_eq!(folder(None), "");
        assert_eq!(folder(Some("")), "");
        assert_eq!(folder(Some("/")), "");
        assert_eq!(folder(Some("/a/b/")), "a/b");
        assert_eq!(prefix(""), "");
        assert_eq!(prefix("a/b"), "a/b/");
    }

    #[test]
    fn like_literal_escapes_the_wildcards() {
        assert_eq!(escape_like_literal(r"a_b%c\d"), r"a\_b\%c\\d");
        assert_eq!(escape_like_literal("plain/x"), "plain/x");
    }

    #[test]
    fn root_nodes_have_the_nexus_shape() {
        let id = Uuid::new_v4();
        let n = nodes(
            "r",
            "",
            &[child("a", true, None), child("top.txt", false, Some(id))],
        );
        assert_eq!(n.len(), 2);
        assert_eq!(
            n[0],
            json!({"id":"a","text":"a","type":"folder","leaf":false,
                   "componentId":null,"assetId":null,"packageUrl":null})
        );
        assert_eq!(n[1]["id"], "top.txt");
        assert_eq!(n[1]["type"], "asset");
        assert_eq!(n[1]["leaf"], true);
        let token = n[1]["assetId"].as_str().unwrap();
        assert_eq!(ids::decode(token), Some(("r".into(), id)));
        assert_eq!(n[1]["componentId"], n[1]["assetId"]);
        assert!(n[1].as_object().unwrap().contains_key("packageUrl"));
    }

    #[test]
    fn nested_ids_are_full_paths_and_text_the_last_segment() {
        let n = nodes(
            "r",
            "a",
            &[
                child("b", true, None),
                child("two.txt", false, Some(Uuid::nil())),
            ],
        );
        let got: Vec<(&str, &str, &str)> = n
            .iter()
            .map(|v| {
                (
                    v["id"].as_str().unwrap(),
                    v["text"].as_str().unwrap(),
                    v["type"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![("a/b", "b", "folder"), ("a/two.txt", "two.txt", "asset")]
        );
    }

    #[test]
    fn a_segment_that_is_file_and_folder_gives_two_nodes() {
        let n = nodes("r", "", &[child("x", true, Some(Uuid::nil()))]);
        assert_eq!(n.len(), 2);
        assert_eq!(n[0]["type"], "folder");
        assert_eq!(n[1]["type"], "asset");
    }

    #[test]
    fn an_empty_folder_is_an_empty_array() {
        assert!(nodes("r", "nothing", &[]).is_empty());
    }
}
