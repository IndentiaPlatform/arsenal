//! Recursive folder delete (PLAN 1.5, REQ-CLI-030, REQ-MAVEN-021):
//! `DELETE /artifactory/<repo>/<folder>[/]`.
//!
//! The native delete only knows files. When it answers `404` for a path of a
//! local repository that has live files below it, the path is a folder: each
//! file goes through the same native delete route, as the caller, so the
//! delete permission, promotion-only and immutability gates and the format
//! hooks (Maven metadata, caches) apply per file exactly as for a client
//! deleting them one by one. The folder's `compat_properties` go with it.
//!
//! Path-scoped permission targets (REQ-SECURITY-028) are decided per file,
//! not for the folder: each file's native delete runs under the caller's
//! grant re-resolved for that file's path, and before anything is deleted
//! every file must be deletable (by its path grant or a native
//! repository-wide permission). One file an exclude pattern protects
//! refuses the whole `DELETE` with `403`; nothing is deleted.

use axum::{
    body::Body,
    extract::Request,
    http::{request::Parts, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};

use super::access;
use super::copy::{drop_properties, files_under, repo_id};
use super::deploy::CloneParts;
use super::forward_plan;
use super::rewrite::{self, RepoKind};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::security::path_grants::PathGrant;

/// The folder a `DELETE` path names: decoded path without leading or
/// trailing slashes and without `.` segments. `None` for the repository
/// root and for a path with a `..` segment.
pub fn folder_of(path: &str) -> Option<String> {
    let segments: Vec<&str> = path
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if segments.is_empty() || segments.contains(&"..") {
        return None;
    }
    Some(segments.join("/"))
}

/// Whether a native `DELETE` answer may hide a folder: a `404` on a local
/// repository.
pub fn may_be_folder(status: StatusCode, repo: Option<&RepoKind>) -> bool {
    status == StatusCode::NOT_FOUND && repo.is_some_and(|r| r.repo_type == "local")
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// What one file's native `DELETE` answer means for a folder delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileDelete {
    /// The file was deleted by this request.
    Deleted,
    /// `404`: already gone (or hidden); counts as nothing deleted.
    Gone,
    /// Anything else: the folder delete stops with this answer.
    Failed,
}

/// Classify one file's native `DELETE` answer.
pub fn outcome(status: StatusCode) -> FileDelete {
    if status.is_success() {
        FileDelete::Deleted
    } else if status == StatusCode::NOT_FOUND {
        FileDelete::Gone
    } else {
        FileDelete::Failed
    }
}

/// Delete every live file of `key` below `folder` through the native route.
/// `None` when the caller keeps the native `404`: nothing below the folder,
/// a caller who cannot read the repository, or every file answering `404`
/// (R20). Otherwise `204`, `403` when the caller may read but not delete
/// every file (its path-scoped grant or a native repository-wide
/// permission), or the first failing file's (translated) answer. The
/// folder's properties go only when at least one file was deleted.
/// Runs outside `grant`'s scope: each file is scoped on its own.
#[allow(clippy::too_many_arguments)]
pub async fn delete(
    state: &SharedState,
    native: Router,
    parts: &Parts,
    user: Option<&AuthExtension>,
    grant: &PathGrant,
    key: &str,
    repo: &RepoKind,
    folder: &str,
) -> Option<Response> {
    let (repo_uuid, _) = repo_id(state, key).await?;
    let files = files_under(state, repo_uuid, folder).await;
    let files: Vec<_> = files.into_iter().filter(|f| f != folder).collect();
    if files.is_empty() {
        return None;
    }
    // R20: read and delete on the repository before the per-file retry; a
    // caller who cannot read it keeps the native `404`.
    if let Err(refusal) = access::multi_delete(state, user, grant, repo_uuid, key, &files).await {
        return refusal;
    }
    let key_enc = urlencoding::encode(key).into_owned();
    let mut deleted = 0usize;
    for file in &files {
        let plan = rewrite::plan_content(
            &Method::DELETE,
            &key_enc,
            &encode_path(file),
            Some(repo),
            None,
        );
        let mut p = parts.clone_without_body();
        p.method = Method::DELETE;
        let response = grant
            .for_path(file)
            .scope(forward_plan(
                native.clone(),
                Request::from_parts(p, Body::empty()),
                plan,
            ))
            .await;
        // A file another request removed meanwhile is gone either way.
        match outcome(response.status()) {
            FileDelete::Deleted => deleted += 1,
            FileDelete::Gone => {}
            FileDelete::Failed => return Some(response),
        }
    }
    // Every file answered `404`: nothing was deleted by this request, so it
    // is the native `404` and the folder's properties stay (no existence
    // oracle, no property wipe by a caller the native gate hid it from).
    if deleted == 0 {
        return None;
    }
    if let Err(e) = drop_properties(state, repo_uuid, folder).await {
        tracing::warn!(error = %e, "Deleted folder properties could not be removed");
    }
    Some(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_is_normalised_and_root_or_traversal_refused() {
        assert_eq!(folder_of("w/sub/").as_deref(), Some("w/sub"));
        assert_eq!(folder_of("/g/a/./2.0").as_deref(), Some("g/a/2.0"));
        assert_eq!(folder_of("w"), Some("w".into()));
        assert_eq!(folder_of(""), None);
        assert_eq!(folder_of("/"), None);
        assert_eq!(folder_of("w/../x"), None);
    }

    #[test]
    fn only_a_real_delete_counts_and_404_is_not_one() {
        assert_eq!(outcome(StatusCode::NO_CONTENT), FileDelete::Deleted);
        assert_eq!(outcome(StatusCode::OK), FileDelete::Deleted);
        assert_eq!(outcome(StatusCode::NOT_FOUND), FileDelete::Gone);
        assert_eq!(outcome(StatusCode::FORBIDDEN), FileDelete::Failed);
        assert_eq!(outcome(StatusCode::CONFLICT), FileDelete::Failed);
    }

    #[test]
    fn only_a_local_404_may_be_a_folder() {
        let kind = |t: &str| RepoKind {
            format: "generic".into(),
            repo_type: t.into(),
        };
        assert!(may_be_folder(StatusCode::NOT_FOUND, Some(&kind("local"))));
        assert!(!may_be_folder(StatusCode::NOT_FOUND, Some(&kind("remote"))));
        assert!(!may_be_folder(
            StatusCode::NOT_FOUND,
            Some(&kind("virtual"))
        ));
        assert!(!may_be_folder(StatusCode::NOT_FOUND, None));
        assert!(!may_be_folder(StatusCode::FORBIDDEN, Some(&kind("local"))));
        assert!(!may_be_folder(StatusCode::NO_CONTENT, Some(&kind("local"))));
    }
}
