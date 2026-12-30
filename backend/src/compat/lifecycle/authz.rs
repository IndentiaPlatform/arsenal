//! Who may change release bundles and the repositories they place files in
//! (findings 2, 4 and 5 of the wave `lifecycle` review).
//!
//! Every bundle write (create, draft edit, tag, delete, restore, copy,
//! promote, rollback) needs `write` (or `delete`) on the bundle repository;
//! a copy or promotion also needs `write` on every repository it places
//! files in, and a move, rollback or delete `delete` on every repository it
//! removes files from. The decision is the content layer's
//! ([`may_on_every`]): the token's repository restriction and action scope
//! bind first, admins pass, everyone else needs the native permission.
//! Every check runs before anything is written, so a refusal leaves no
//! trace.

use std::collections::BTreeSet;

use axum::{
    extract::{Request, State},
    http::Method,
    middleware::Next,
    response::{IntoResponse, Response},
};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatPrincipal;
use crate::compat::content::access::may_on_every;
use crate::compat::error::ArtifactoryError;
use crate::compat::security::path_grants::PathGrant;
use crate::models::repository::RepositoryVisibility;

use super::repo::bundle_repo_key;

/// The refusal of `action` on repository `key` (Artifactory wording).
pub fn refusal(username: &str, action: &str, key: &str) -> ArtifactoryError {
    ArtifactoryError::forbidden(format!(
        "User '{username}' needs {} permission on repository '{key}'",
        action.to_ascii_uppercase()
    ))
}

/// Whether `user` may `action` repository `id`.
pub async fn may(
    state: &SharedState,
    user: &AuthExtension,
    id: Uuid,
    visibility: RepositoryVisibility,
    action: &str,
) -> bool {
    may_on_every(
        state,
        Some(user),
        &PathGrant::default(),
        id,
        visibility,
        action,
        &[],
    )
    .await
}

async fn rows(
    state: &SharedState,
    keys: &[String],
    ids: &[Uuid],
) -> Result<Vec<(Uuid, String, RepositoryVisibility)>, ArtifactoryError> {
    arsenal_store::query_as(
        "SELECT id, key, visibility FROM repositories \
         WHERE (key = ANY($1) OR id = ANY($2)) AND key NOT LIKE '~deleting~%' ORDER BY key",
    )
    .bind(keys)
    .bind(ids)
    .fetch_all(&state.db)
    .await
    .map_err(|e| crate::error::AppError::Database(e.to_string()).into())
}

/// `Ok` when `user` may `action` every repository named by `keys` or `ids`;
/// else the refusal naming the first one (by key) it may not. Unknown keys
/// are left to the caller's own "not found" answer.
pub async fn require(
    state: &SharedState,
    user: &AuthExtension,
    keys: &[String],
    ids: &[Uuid],
    action: &str,
) -> Result<(), ArtifactoryError> {
    if keys.is_empty() && ids.is_empty() {
        return Ok(());
    }
    for (id, key, visibility) in rows(state, keys, ids).await? {
        if !may(state, user, id, visibility, action).await {
            return Err(refusal(&user.username, action, &key));
        }
    }
    Ok(())
}

/// `Ok` when `user` may `action` the bundle repository of `project`. A
/// bundle repository that does not exist yet is created by the first
/// bundle, which only an admin may cause.
pub async fn require_bundles(
    state: &SharedState,
    user: &AuthExtension,
    project: Option<&str>,
    action: &str,
) -> Result<(), ArtifactoryError> {
    let key = bundle_repo_key(project);
    let found = rows(state, std::slice::from_ref(&key), &[]).await?;
    match found.first() {
        Some((id, _, visibility)) => {
            if may(state, user, *id, *visibility, action).await {
                Ok(())
            } else {
                Err(refusal(&user.username, action, &key))
            }
        }
        // Nothing to read in a repository that does not exist yet.
        None if action == "read" => Ok(()),
        None if crate::compat::auth::token_allows(user, write_scope(action), None)
            && user.is_admin =>
        {
            Ok(())
        }
        None => Err(refusal(&user.username, action, &key)),
    }
}

fn write_scope(action: &str) -> &'static str {
    match action {
        "delete" => "delete:artifacts",
        "read" => "read:artifacts",
        _ => "write:artifacts",
    }
}

/// The `project` query parameter of `query`, if any.
pub fn project_param(query: Option<&str>) -> Option<String> {
    url::form_urlencoded::parse(query?.as_bytes())
        .find(|(k, _)| k == "project")
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty())
}

/// Whether a bundle-API read of `path` is gated by [`bundle_read_gate`]:
/// every `GET`/`HEAD` but `search-by-artifact`, which spans every bundle
/// repository and filters its answer per repository instead.
pub fn gated_read(method: &Method, path: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD) && !path.ends_with("/search-by-artifact")
}

/// Route layer of the bundle API (finding 5 of the wave review): a read of
/// a bundle repository's versions (`?project=` selects it) needs `read` on
/// that repository. Anonymous callers pass through to the handlers' own
/// `401`.
pub async fn bundle_read_gate(
    State(state): State<SharedState>,
    request: Request,
    next: Next,
) -> Response {
    if !gated_read(request.method(), request.uri().path()) {
        return next.run(request).await;
    }
    let user = request
        .extensions()
        .get::<CompatPrincipal>()
        .and_then(|p| p.user())
        .cloned();
    let Some(user) = user else {
        return next.run(request).await;
    };
    let project = project_param(request.uri().query());
    match require_bundles(&state, &user, project.as_deref(), "read").await {
        Ok(()) => next.run(request).await,
        Err(e) => e.into_response(),
    }
}

/// The ids of the repositories the live promotions of bundle `bundle_id`
/// placed files in (what a delete, rollback or move removes files from).
pub async fn promoted_repo_ids(
    state: &SharedState,
    bundle_id: Uuid,
    promotion: Option<Uuid>,
) -> Result<Vec<Uuid>, ArtifactoryError> {
    let ids: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT DISTINCT f.repository_id FROM compat_lc_promoted_files f \
         JOIN compat_lc_promotions p ON p.id = f.promotion_id \
         WHERE p.bundle_id = $1 AND ($2::uuid IS NULL OR p.id = $2)",
    )
    .bind(bundle_id)
    .bind(promotion)
    .fetch_all(&state.db)
    .await
    .map_err(|e| ArtifactoryError::from(crate::error::AppError::Database(e.to_string())))?;
    Ok(ids)
}

/// Of `keys`, the repositories `user` may read (finding 5): admins keep all.
pub async fn readable_keys(
    state: &SharedState,
    user: &AuthExtension,
    keys: &[String],
) -> Result<BTreeSet<String>, ArtifactoryError> {
    let mut out = BTreeSet::new();
    for (id, key, visibility) in rows(state, keys, &[]).await? {
        if may(state, user, id, visibility, "read").await {
            out.insert(key);
        }
    }
    Ok(out)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusal_names_user_action_and_repository() {
        let e = refusal("bob", "write", "prod");
        assert_eq!(e.status, axum::http::StatusCode::FORBIDDEN);
        let m = e.messages.join(" ");
        assert!(m.contains("bob") && m.contains("WRITE") && m.contains("'prod'"));
    }

    #[test]
    fn project_param_and_gated_reads() {
        assert_eq!(project_param(Some("a=1&project=p1")).as_deref(), Some("p1"));
        assert_eq!(project_param(Some("project=")), None);
        assert_eq!(project_param(None), None);
        let p = "/lifecycle/api/v2/release_bundle/records/n";
        assert!(gated_read(&Method::GET, p));
        assert!(gated_read(&Method::HEAD, p));
        assert!(!gated_read(&Method::POST, p));
        assert!(!gated_read(
            &Method::GET,
            "/lifecycle/api/v2/release_bundle/search-by-artifact"
        ));
    }

    #[test]
    fn scopes_follow_the_action() {
        assert_eq!(write_scope("delete"), "delete:artifacts");
        assert_eq!(write_scope("write"), "write:artifacts");
        assert_eq!(write_scope("read"), "read:artifacts");
    }
}
