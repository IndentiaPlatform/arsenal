//! Per-request permission decisions the native gate cannot make for the
//! Artifactory content space:
//!
//! - path-scoped permission targets (REQ-SECURITY-028): the caller's
//!   [`PathGrant`] for the request path, which the dispatcher runs the native
//!   route under;
//! - overwrite needs `delete` (REQ-SECURITY-029, DEEP-REPO-037): a deploy to
//!   a path that already holds an artifact is refused with `403` unless the
//!   caller may delete it. An allowed overwrite of a generic file is sent as
//!   a conditional replace (`If-Match: *`), which the native generic upload
//!   accepts instead of answering `409`; an allowed Maven overwrite is
//!   marked [`Overwrite`] for the native Maven upload (REQ-MAVEN-008).
//!
//! [`prepare`] resolves the caller only when a path-scoped target can apply
//! (one exists, and for a read one covers a repository the read touches),
//! from a cached snapshot of the targets
//! ([`crate::compat::security::permissions::path_scoped`]); otherwise the
//! credential is verified once, in the native visibility middleware. When
//! [`prepare`] does resolve it, the grant carries the principal and that
//! middleware reuses it ([`crate::compat::security::path_grants::recall`]),
//! so a request still verifies its credential once (finding 6 of the
//! 2026-11-23 review). The overwrite decision ([`overwrite`]) is not
//! taken there: the deploy route makes it behind the native visibility
//! middleware, from the principal that middleware resolved and with its
//! repository restriction (`can_access_repo`) applied, so it rests on the
//! same principal check as the native write (finding 7 of the 2026-11-23
//! review).
//!
//! Path grants are task-local ([`PathGrant::scope`]): the native permission
//! hook sees them only in the task that runs the forwarded request. A native
//! handler that moved its permission check into a spawned task would see no
//! grant and fall back to the native decision alone, i.e. fail closed
//! (finding 14; pinned by `path_grants` tests).

use std::sync::Arc;

use axum::{
    extract::Request,
    http::{header, request::Parts, HeaderValue, Method},
    response::{IntoResponse, Response},
};
use uuid::Uuid;

use super::deploy::CloneParts;
use crate::api::middleware::auth::{
    extract_token, try_resolve_auth_outcome, try_resolve_auth_outcome_deferring_audit,
    AuthExtension, AuthOutcome,
};
use crate::api::SharedState;
use crate::compat::access_tokens::{narrowed_groups, presented_secret};
use crate::compat::auth::CompatAuthState;
use crate::compat::error::ArtifactoryError;
use crate::compat::maven::Overwrite;
use crate::compat::security::path_grants::{PathGrant, PathSource, ResolvedCaller};
use crate::compat::security::permissions::{path_scoped, PathScoped};
use crate::models::repository::RepositoryVisibility;

/// The repository holding a live artifact at `path`, if any.
async fn occupied(state: &SharedState, key: &str, path: &str) -> Option<Uuid> {
    arsenal_store::query_scalar(
        "SELECT r.id FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         WHERE r.key = $1 AND a.path = $2 AND a.is_deleted = false",
    )
    .bind(key)
    .bind(path.trim_start_matches('/'))
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

pub(crate) async fn group_names(state: &SharedState, user_id: Uuid) -> Vec<String> {
    arsenal_store::query_scalar(
        "SELECT g.name FROM user_group_members m JOIN groups g ON g.id = m.group_id \
         WHERE m.user_id = $1",
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
}

/// The message of a refused overwrite (observed Artifactory wording).
pub fn overwrite_refusal(username: &str, key: &str, path: &str) -> String {
    format!(
        "Not enough permissions to delete/overwrite artifact '{key}:{}' (user: '{username}' \
         needs DELETE permission).",
        path.trim_start_matches('/')
    )
}

/// Decide the request's path-scoped permissions. `Ok(None)` when nothing
/// applies (the native gate decides alone); `Err` is the refusal to send.
/// The overwrite rule is decided later, by [`overwrite`].
///
/// `reads`: the repositories a GET/HEAD can touch (the request's, a cache
/// alias's remote, a virtual's members), or `None` when the native route
/// may reach others (a virtual it resolves itself). A read none of whose
/// repositories a path-scoped target covers needs no grant, so the caller
/// is not resolved here at all (finding 6 of the 2026-11-23 review).
///
/// When the caller is resolved, the grant carries the principal
/// ([`PathGrant::caller`]) and the native visibility middleware reuses it
/// instead of verifying the same credential again.
pub async fn prepare(
    state: &SharedState,
    auth: &CompatAuthState,
    request: &mut Request,
    path: &str,
    reads: Option<&[String]>,
) -> Result<Option<PathGrant>, Response> {
    let scoped = path_scoped(&state.db).await;
    if scoped.targets.is_empty() || skips(request.method(), reads, &scoped) {
        return Ok(None);
    }
    // `request` is `&mut`: a shared `&Request` held across the await would
    // make the handler future non-`Send` (the body is not `Sync`).
    // A refused credential is not audited here: the native middleware
    // resolves it again and answers (and audits) the request.
    let mut refused = None;
    let outcome = try_resolve_auth_outcome_deferring_audit(
        &auth.auth_service,
        extract_token(&*request),
        true,
        &mut refused,
    )
    .await;
    let AuthOutcome::Resolved(user) = outcome else {
        return Ok(None);
    };
    let user: AuthExtension = user;
    let caller = ResolvedCaller::new(extract_token(&*request), user.clone()).map(Arc::new);
    if user.is_admin {
        return Ok(Some(PathGrant {
            user_id: user.user_id,
            caller,
            ..PathGrant::default()
        }));
    }
    let mut groups = group_names(state, user.user_id).await;
    // A group-narrowed token (PLAN 1.7) holds only its groups' grants.
    let narrowed = match presented_secret(request.headers()) {
        Some(secret) => narrowed_groups(&state.db, &auth.auth_service, &secret).await,
        None => None,
    };
    let users = match narrowed {
        Some(only) => {
            groups.retain(|g| only.contains(g));
            Vec::new()
        }
        None => vec![user.username.clone()],
    };
    let source = PathSource {
        targets: scoped.targets.clone(),
        repos: scoped.repos.clone(),
        users,
        groups,
    };
    Ok(Some(PathGrant {
        caller,
        ..PathGrant::resolve(user.user_id, source, path)
    }))
}

/// Whether a request needs no path-scoped decision: a GET/HEAD whose
/// repositories (`reads`) no path-scoped target covers. Writes, deletes
/// and reads that may reach other repositories are always decided.
fn skips(method: &Method, reads: Option<&[String]>, scoped: &PathScoped) -> bool {
    matches!(*method, Method::GET | Method::HEAD) && reads.is_some_and(|keys| !scoped.covers(keys))
}

/// What the overwrite rule says before any permission lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverwriteRule {
    /// Nothing to add: no principal, or one whose credential is restricted
    /// away from the repository (the native write refuses it).
    Native,
    /// The caller may replace the stored file.
    Replace,
    /// The caller may replace it only with `delete` on the repository.
    NeedsDelete,
    /// The credential's token scope lacks `delete:artifacts`: refused
    /// whatever the caller's permissions (R12; the native write path
    /// requires the same scope to replace a stored artifact).
    NoDeleteScope,
}

/// The token scope an overwrite needs on top of the deploy's own.
const OVERWRITE_SCOPE: &str = "delete:artifacts";

fn overwrite_rule(user: Option<&AuthExtension>, repo_id: Uuid) -> OverwriteRule {
    match user {
        None => OverwriteRule::Native,
        Some(u) if !u.can_access_repo(repo_id) => OverwriteRule::Native,
        Some(u) if !u.has_scope(OVERWRITE_SCOPE) => OverwriteRule::NoDeleteScope,
        Some(u) if u.is_admin => OverwriteRule::Replace,
        Some(_) => OverwriteRule::NeedsDelete,
    }
}

/// The overwrite rule of a deploy to `key`/`path` (REQ-SECURITY-029,
/// DEEP-REPO-037, REQ-MAVEN-008). Runs in the deploy route, behind the
/// native visibility middleware: the principal is the one that middleware
/// put in `parts` (`Option<AuthExtension>`), never a second resolution.
/// `Err` is the refusal to send; an allowed overwrite marks `parts` for the
/// native upload ([`allow_replace`]).
pub async fn overwrite(
    state: &SharedState,
    parts: &mut Parts,
    key: &str,
    path: &str,
    maven: bool,
) -> Result<(), Response> {
    let Some(repo_id) = occupied(state, key, path).await else {
        return Ok(());
    };
    let user = parts
        .extensions
        .get::<Option<AuthExtension>>()
        .cloned()
        .flatten();
    match overwrite_rule(user.as_ref(), repo_id) {
        OverwriteRule::Native => return Ok(()),
        OverwriteRule::Replace => {}
        OverwriteRule::NoDeleteScope => {
            let user = user.expect("NoDeleteScope implies a principal");
            return Err(
                ArtifactoryError::forbidden(overwrite_refusal(&user.username, key, path))
                    .into_response(),
            );
        }
        OverwriteRule::NeedsDelete => {
            let user = user.expect("NeedsDelete implies a principal");
            // Inside the request's grant scope the native check consults
            // the path-scoped grant of this path too.
            let may_delete = state
                .permission_service
                .check_repository_action(user.user_id, repo_id, "delete", false)
                .await
                .unwrap_or(false);
            if !may_delete {
                return Err(ArtifactoryError::forbidden(overwrite_refusal(
                    &user.username,
                    key,
                    path,
                ))
                .into_response());
            }
        }
    }
    allow_replace(&mut parts.headers, &mut parts.extensions, maven);
    Ok(())
}

/// The refusal of a multi-file `action` (a folder `DELETE`) when one of
/// `paths` is outside the caller's path-scoped grant and no native
/// repository-wide permission covers it (finding 1 of the 2026-11-23
/// review). The whole request is refused with `403` before anything is
/// done: a partial delete would leave the folder half gone with no way for
/// the client to tell which files survived.
///
/// Must run outside the grant's scope: the native check below consults
/// the path-grant hook, which inside the folder's scope would answer for
/// the folder path instead of the file.
pub async fn refuse_ungranted(
    state: &SharedState,
    grant: &PathGrant,
    repo_id: Uuid,
    action: &str,
    key: &str,
    paths: &[String],
) -> Option<Response> {
    let path = grant.first_ungranted(repo_id, action, paths)?;
    let native = state
        .permission_service
        .check_repository_action(grant.user_id, repo_id, action, false)
        .await
        .unwrap_or(false);
    if native {
        return None;
    }
    Some(ArtifactoryError::forbidden(ungranted_refusal(action, key, path)).into_response())
}

/// How a multi-file delete (a folder `DELETE`, a docker tag folder) may go
/// on, decided before any file is touched (R20, items 6 and 24 of the
/// 2026-11-24b review).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiDelete {
    /// The caller may read and delete every file: delete them one by one.
    Allowed,
    /// The caller may not read the repository: the answer is the same `404`
    /// as for a folder that does not exist, and nothing is touched.
    Hidden,
    /// The caller may read but not delete: `403`, nothing is touched.
    Refused,
}

/// The pure half of [`multi_delete`]: `read` is decided first, so a caller
/// who cannot see the repository never learns more than a missing folder.
pub fn multi_delete_gate(readable: bool, deletable: bool) -> MultiDelete {
    match (readable, deletable) {
        (false, _) => MultiDelete::Hidden,
        (true, false) => MultiDelete::Refused,
        (true, true) => MultiDelete::Allowed,
    }
}

/// The caller of a compat content request, resolved outside the native
/// middleware: the principal [`prepare`] already resolved for this
/// request's credential when there is one, else a resolution of its own.
/// `Ok(None)` is an anonymous caller; a presented credential that does
/// not resolve is the refusal to send.
pub async fn caller(
    auth: &CompatAuthState,
    grant: &PathGrant,
    parts: &Parts,
) -> Result<Option<AuthExtension>, Response> {
    if let Some(user) = grant.caller.as_ref().map(|c| c.principal().clone()) {
        return Ok(Some(user));
    }
    let request = Request::from_parts(parts.clone_without_body(), axum::body::Body::empty());
    match try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await {
        AuthOutcome::Resolved(user) => Ok(Some(user)),
        AuthOutcome::NoCredential => Ok(None),
        outcome => Err(crate::compat::npm_api::refusal(
            request.uri().path(),
            outcome,
        )),
    }
}

/// Whether `user` may `action` (`read` or `delete`) every one of `paths` of
/// repository `repo_id`: the token's repository restriction (and for a
/// delete its `delete:artifacts` scope) first, then admin, the request's
/// path-scoped grant covering every path, and the native repository-wide
/// entitlement (for a read, the [`read_check`] visibility rule).
///
/// A read of an [`Internal`] repository is admitted for any logged-in
/// caller before the path grant is looked at (R40, B11 of the 2026-11-25
/// review): that is the native visibility rule, which the forwarded
/// single-file `GET` applies too, so a path-scoped target's include and
/// exclude patterns never limit reads there. They still bound `write` and
/// `delete`, which take the path-grant branch below. Pinned by
/// `internal_repo_reads_ignore_path_excludes_but_changes_do_not`.
///
/// Must run outside the grant's scope (see [`refuse_ungranted`]).
///
/// [`read_check`]: crate::compat::auth::read_check
/// [`Internal`]: RepositoryVisibility::Internal
#[allow(clippy::too_many_arguments)]
pub(crate) async fn may_on_every(
    state: &SharedState,
    user: Option<&AuthExtension>,
    grant: &PathGrant,
    repo_id: Uuid,
    visibility: RepositoryVisibility,
    action: &str,
    paths: &[String],
) -> bool {
    use crate::compat::auth::{read_check, token_allows, ReadCheck};
    let Some(u) = user else {
        return action == "read" && visibility == RepositoryVisibility::Public;
    };
    if let Some(scope) = write_scope(action) {
        if !token_allows(u, scope, Some(repo_id)) {
            return false;
        }
    }
    if action == "read" {
        match read_check(user, repo_id, visibility) {
            ReadCheck::Refuse => return false,
            ReadCheck::Admit => return true,
            ReadCheck::NeedsRead => {}
        }
    } else if !u.can_access_repo(repo_id) {
        return false;
    } else if u.is_admin {
        return true;
    }
    let path_granted = grant.source.is_some()
        && grant.user_id == u.user_id
        && grant.first_ungranted(repo_id, action, paths).is_none();
    path_granted
        || state
            .permission_service
            .check_repository_action(u.user_id, repo_id, action, false)
            .await
            .unwrap_or(false)
}

/// The token scope a changing `action` needs on top of the permission
/// (`None` for a read).
fn write_scope(action: &str) -> Option<&'static str> {
    match action {
        "write" => Some("write:artifacts"),
        "delete" => Some("delete:artifacts"),
        _ => None,
    }
}

/// Whether `user` may `action` (`read`, `write`) `paths` of repository
/// `key`, decided before anything else about the repository is looked at
/// or answered (R21, item 7 of the 2026-11-24b review): read first, so a
/// repository that does not exist and one the caller cannot see give the
/// same [`MultiDelete::Hidden`]; then `action`, [`MultiDelete::Refused`] for
/// a repository the caller can read but not `action`.
/// `Ok` carries the repository's id and type.
///
/// Must run outside the grant's scope (see [`refuse_ungranted`]).
pub async fn reach(
    state: &SharedState,
    user: Option<&AuthExtension>,
    grant: &PathGrant,
    key: &str,
    action: &str,
    paths: &[String],
) -> Result<(Uuid, String), MultiDelete> {
    let row: Option<(Uuid, String, RepositoryVisibility)> = arsenal_store::query_as(
        "SELECT id, repo_type::text, visibility FROM repositories \
         WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((id, repo_type, visibility)) = row else {
        return Err(MultiDelete::Hidden);
    };
    // A repository a path-scoped target names to the caller is known to it;
    // which of its paths the caller may touch is decided per file by the
    // forwarded requests, under the grant of each file's own path (a folder
    // path itself need not match a `<folder>/**` include).
    let known = grant.named.contains(key);
    let readable = may_on_every(state, user, grant, id, visibility, "read", paths).await;
    let permitted = readable
        && (action == "read"
            || may_on_every(state, user, grant, id, visibility, action, paths).await);
    match multi_delete_gate(readable || known, permitted || known) {
        MultiDelete::Allowed => Ok((id, repo_type)),
        refused => Err(refused),
    }
}

/// Decide a multi-file delete of `paths` in repository `key` (R20): read on
/// every path before anything else, then delete on every path. `Ok` lets
/// it go on; `Err(None)` asks for the caller's own "not found" answer (the
/// caller cannot see the repository); `Err(Some(_))` is the `403` to send.
/// A repository a path-scoped target names to the caller is known to it,
/// so a refusal there is always the `403`.
pub async fn multi_delete(
    state: &SharedState,
    user: Option<&AuthExtension>,
    grant: &PathGrant,
    repo_id: Uuid,
    key: &str,
    paths: &[String],
) -> Result<(), Option<Response>> {
    delete_refusal(state, user, grant, repo_id, key, paths)
        .await
        .map_err(|refusal| {
            refusal.map(|message| ArtifactoryError::forbidden(message).into_response())
        })
}

/// [`multi_delete`]'s decision with the `403` as its message only, for a
/// caller that answers in its own shape (a move, R38).
pub async fn delete_refusal(
    state: &SharedState,
    user: Option<&AuthExtension>,
    grant: &PathGrant,
    repo_id: Uuid,
    key: &str,
    paths: &[String],
) -> Result<(), Option<String>> {
    let visibility: Option<RepositoryVisibility> =
        arsenal_store::query_scalar("SELECT visibility FROM repositories WHERE id = $1")
            .bind(repo_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some(visibility) = visibility else {
        return Err(None);
    };
    let readable = may_on_every(state, user, grant, repo_id, visibility, "read", paths).await;
    let deletable =
        readable && may_on_every(state, user, grant, repo_id, visibility, "delete", paths).await;
    match multi_delete_gate(readable || grant.named.contains(key), deletable) {
        MultiDelete::Allowed => Ok(()),
        MultiDelete::Hidden => Err(None),
        MultiDelete::Refused => {
            let first = grant
                .first_ungranted(repo_id, "delete", paths)
                .or(paths.first().map(String::as_str))
                .unwrap_or_default();
            Err(Some(ungranted_refusal("delete", key, first)))
        }
    }
}

/// Whether the caller of a content request may `action` (`read` or
/// `write`) `path` of repository `key`, for the answers the compat layer
/// gives itself before the native route runs (folder index, checksum
/// sidecars, matrix-parameter checks). Read is decided first, then
/// `action`, with the token's scope and repository restriction applied
/// ([`may_on_every`]). A credential that does not resolve, or a missing
/// repository, is `false`: the request then goes to the native route,
/// which answers it with its own refusal (C1-C3 of the wave-core review).
///
/// Must run outside the grant's scope (see [`refuse_ungranted`]).
pub async fn may_content(
    state: &SharedState,
    auth: &CompatAuthState,
    grant: &PathGrant,
    parts: &Parts,
    key: &str,
    action: &str,
    path: &str,
) -> bool {
    let Ok(user) = caller(auth, grant, parts).await else {
        return false;
    };
    let row: Option<(Uuid, RepositoryVisibility)> = arsenal_store::query_as(
        "SELECT id, visibility FROM repositories WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((id, visibility)) = row else {
        return false;
    };
    let paths = [path.trim_matches('/').to_string()];
    let user = user.as_ref();
    may_on_every(state, user, grant, id, visibility, "read", &paths).await
        && (action == "read"
            || may_on_every(state, user, grant, id, visibility, action, &paths).await)
}

/// The message of a refused multi-file action.
pub fn ungranted_refusal(action: &str, key: &str, path: &str) -> String {
    format!(
        "Not enough permissions to {action} artifact '{key}:{}'",
        path.trim_start_matches('/')
    )
}

/// Marks a checksum deploy's own `404` (no stored item with the checksum the
/// caller may read): it is the answer a client falls back to a full upload
/// on, not the native gate's existence-hiding `404`, so
/// [`known_repo_refusal`] leaves it alone. A candidate outside the caller's
/// grant answers the same as no candidate at all.
#[derive(Debug, Clone, Copy)]
pub struct ChecksumMiss;

/// A deploy the native gate refused with its existence-hiding `404`, on a
/// repository a path-scoped target lets the caller know about, is the
/// Artifactory `403` (REQ-SECURITY-028).
pub fn known_repo_refusal(
    grant: &PathGrant,
    method: &Method,
    key: &str,
    path: &str,
    response: Response,
) -> Response {
    if *method != Method::PUT
        || response.status() != axum::http::StatusCode::NOT_FOUND
        || !grant.named.contains(key)
        || response.extensions().get::<ChecksumMiss>().is_some()
    {
        return response;
    }
    ArtifactoryError::forbidden(format!(
        "Not enough permissions to deploy '{key}:{}'",
        path.trim_start_matches('/')
    ))
    .into_response()
}

/// Turn an unconditional deploy into a replace of the stored file: a Maven
/// deploy is marked [`Overwrite`] (REQ-MAVEN-008), a generic one becomes a
/// conditional replace.
fn allow_replace(
    headers: &mut axum::http::HeaderMap,
    extensions: &mut axum::http::Extensions,
    maven: bool,
) {
    if maven {
        extensions.insert(Overwrite);
        return;
    }
    if !headers.contains_key(header::IF_MATCH) && !headers.contains_key(header::IF_NONE_MATCH) {
        headers.insert(header::IF_MATCH, HeaderValue::from_static("*"));
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::access_scope::AccessScope;
    use axum::body::Body;

    fn parts(req: axum::http::request::Builder) -> Parts {
        req.body(Body::empty()).unwrap().into_parts().0
    }

    #[test]
    fn replace_is_added_once_and_never_over_a_client_precondition() {
        let mut r = parts(Request::builder());
        allow_replace(&mut r.headers, &mut r.extensions, false);
        assert_eq!(r.headers[header::IF_MATCH], "*");
        assert!(r.extensions.get::<Overwrite>().is_none());
        let mut m = parts(Request::builder());
        allow_replace(&mut m.headers, &mut m.extensions, true);
        assert!(m.extensions.get::<Overwrite>().is_some());
        assert!(!m.headers.contains_key(header::IF_MATCH));
        let mut r = parts(Request::builder().header(header::IF_NONE_MATCH, "*"));
        allow_replace(&mut r.headers, &mut r.extensions, false);
        assert!(!r.headers.contains_key(header::IF_MATCH));
    }

    fn principal(is_admin: bool, scope: AccessScope) -> AuthExtension {
        AuthExtension {
            username: "u".into(),
            is_admin,
            allowed_repo_ids: scope,
            ..Default::default()
        }
    }

    #[test]
    fn overwrite_rule_binds_the_token_restriction_ahead_of_admin() {
        let repo = Uuid::new_v4();
        let other = AccessScope::Restricted(vec![Uuid::new_v4()]);
        let own = AccessScope::Restricted(vec![repo]);
        assert_eq!(overwrite_rule(None, repo), OverwriteRule::Native);
        // A repository-restricted admin token outside its list is not
        // marked for replace (finding 7): the native write decides.
        let p = principal(true, other.clone());
        assert_eq!(overwrite_rule(Some(&p), repo), OverwriteRule::Native);
        let p = principal(false, other);
        assert_eq!(overwrite_rule(Some(&p), repo), OverwriteRule::Native);
        for scope in [AccessScope::Admin, own.clone()] {
            let p = principal(true, scope);
            assert_eq!(overwrite_rule(Some(&p), repo), OverwriteRule::Replace);
        }
        for scope in [AccessScope::Admin, own] {
            let p = principal(false, scope);
            assert_eq!(overwrite_rule(Some(&p), repo), OverwriteRule::NeedsDelete);
        }
    }

    #[test]
    fn overwrite_needs_the_delete_scope_even_for_admin() {
        let repo = Uuid::new_v4();
        for is_admin in [true, false] {
            for scope in [AccessScope::Admin, AccessScope::Restricted(vec![repo])] {
                let mut p = principal(is_admin, scope);
                p.scopes = Some(vec!["write:artifacts".into()]);
                assert_eq!(
                    overwrite_rule(Some(&p), repo),
                    OverwriteRule::NoDeleteScope,
                    "a write-only token must not overwrite (admin={is_admin})"
                );
                p.scopes = Some(vec!["write:artifacts".into(), "delete:artifacts".into()]);
                assert_ne!(overwrite_rule(Some(&p), repo), OverwriteRule::NoDeleteScope);
                p.scopes = Some(vec!["*".into()]);
                assert_ne!(overwrite_rule(Some(&p), repo), OverwriteRule::NoDeleteScope);
            }
        }
        // Restricted away from the repository: the native write decides.
        let mut p = principal(false, AccessScope::Restricted(vec![Uuid::new_v4()]));
        p.scopes = Some(vec!["write:artifacts".into()]);
        assert_eq!(overwrite_rule(Some(&p), repo), OverwriteRule::Native);
    }

    #[test]
    fn hidden_deploy_refusals_on_a_known_repository_are_403() {
        let grant = PathGrant {
            named: ["r".to_string()].into(),
            ..PathGrant::default()
        };
        let nf = || axum::http::StatusCode::NOT_FOUND.into_response();
        let out = known_repo_refusal(&grant, &Method::PUT, "r", "/a/x", nf());
        assert_eq!(out.status(), axum::http::StatusCode::FORBIDDEN);
        for (m, k) in [
            (Method::PUT, "other"),
            (Method::GET, "r"),
            (Method::DELETE, "r"),
        ] {
            let out = known_repo_refusal(&grant, &m, k, "a", nf());
            assert_eq!(out.status(), axum::http::StatusCode::NOT_FOUND, "{m} {k}");
        }
        let mut miss = nf();
        miss.extensions_mut().insert(ChecksumMiss);
        let out = known_repo_refusal(&grant, &Method::PUT, "r", "a", miss);
        assert_eq!(
            out.status(),
            axum::http::StatusCode::NOT_FOUND,
            "checksum miss"
        );
        let ok = axum::http::StatusCode::CREATED.into_response();
        let out = known_repo_refusal(&grant, &Method::PUT, "r", "a", ok);
        assert_eq!(out.status(), axum::http::StatusCode::CREATED);
    }

    #[test]
    fn a_multi_delete_decides_read_before_delete() {
        assert_eq!(multi_delete_gate(false, false), MultiDelete::Hidden);
        // Unreadable is hidden even if a delete grant exists (no oracle).
        assert_eq!(multi_delete_gate(false, true), MultiDelete::Hidden);
        assert_eq!(multi_delete_gate(true, false), MultiDelete::Refused);
        assert_eq!(multi_delete_gate(true, true), MultiDelete::Allowed);
    }

    #[test]
    fn ungranted_refusal_names_the_item() {
        assert_eq!(
            ungranted_refusal("delete", "r", "/a/x.secret"),
            "Not enough permissions to delete artifact 'r:a/x.secret'"
        );
    }

    #[test]
    fn refusal_names_the_item_and_the_user() {
        assert_eq!(
            overwrite_refusal("bob", "r", "/a/b.txt"),
            "Not enough permissions to delete/overwrite artifact 'r:a/b.txt' (user: 'bob' \
             needs DELETE permission)."
        );
    }

    /// Finding 6 of the 2026-11-23 review: a read of repositories no
    /// path-scoped target covers is not evaluated; anything else is.
    #[test]
    fn only_uncovered_reads_skip_the_path_scoped_decision() {
        use crate::compat::security::permissions::{RepoRef, Section, Target};
        let scoped = PathScoped {
            targets: vec![Target {
                name: "t".into(),
                sections: [(
                    "repo".to_string(),
                    Section {
                        repositories: vec!["covered".into()],
                        include: vec!["a/**".into()],
                        ..Section::default()
                    },
                )]
                .into(),
            }],
            repos: ["covered", "plain"]
                .iter()
                .enumerate()
                .map(|(i, k)| RepoRef {
                    id: Uuid::from_u128(i as u128 + 1),
                    key: k.to_string(),
                    repo_type: "local".into(),
                })
                .collect(),
        };
        let plain = vec!["plain".to_string()];
        let both = vec!["plain".to_string(), "covered".to_string()];
        assert!(skips(&Method::GET, Some(&plain), &scoped));
        assert!(skips(&Method::HEAD, Some(&plain), &scoped));
        assert!(!skips(&Method::GET, Some(&both), &scoped));
        assert!(!skips(&Method::GET, None, &scoped), "a virtual is decided");
        for m in [Method::PUT, Method::DELETE, Method::POST] {
            assert!(!skips(&m, Some(&plain), &scoped), "{m} is decided");
        }
    }

    #[test]
    fn changing_actions_need_their_token_scope_and_reads_none() {
        assert_eq!(write_scope("write"), Some("write:artifacts"));
        assert_eq!(write_scope("delete"), Some("delete:artifacts"));
        assert_eq!(write_scope("read"), None);
    }
}
