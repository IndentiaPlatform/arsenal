//! Build permissions imply build repository access (task 4.14,
//! REQ-LATER-MISC-051).
//!
//! On Artifactory a permission target's `build` section (repository
//! `artifactory-build-info`, patterns such as `<b>/**`) is the only way to
//! read a build: it grants `GET api/build/<b>/<n>` and the build's folder of
//! the build repository, which is not selectable as a normal repository.
//! Without it a run that exists answers `403`, not `404`, and a reader that
//! may not delete gets "The user: '<u>' is not authorized to delete build
//! info. Delete permission is needed.".
//!
//! The global runs live in `compat_build_info`, not in a repository, so the
//! storage view of `artifactory-build-info` is synthesised here from those
//! rows, filtered by the same [`BuildViewer`] rule the build API uses:
//! `<root>` lists the visible build names, `<b>` the runs as
//! `<n>-<started millis>.json` (the layout of
//! [`super::project_builds::stored_path`]), `<b>/<file>` the run's file info.
//!
//! Hooks: H28 (`compat/builds.rs::get_info`, a hidden run answers 403), H29
//! (`compat/builds.rs::delete`, the refusal text), H30
//! (`compat/storage.rs::serve`, after `split_target`). At R.1 H28/H29 move
//! into core's build module with H11.

use axum::{
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use md5::Md5;
use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAuthState;
use crate::compat::builds::{viewer, BuildViewer};
use crate::compat::error::ArtifactoryError;
use crate::compat::storage::{folder_info, storage_uri};

/// The global build repository's key.
pub const BUILD_REPO: &str = "artifactory-build-info";

/// Most runs one storage view reads.
const ROW_CAP: i64 = 10_000;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// `(name, number, started, created_at, created_by)` of a stored run.
type RunRow = (String, String, DateTime<Utc>, DateTime<Utc>, Option<Uuid>);

// ------------------------------------------------------------------ pure ----

/// The refusal of a build run that exists but the caller may not read.
pub fn read_refusal(username: &str) -> Response {
    ArtifactoryError::forbidden(format!(
        "The user: '{username}' is not authorized to read build info. Read permission is needed."
    ))
    .into_response()
}

/// The refusal of a build delete by a caller without delete permission.
pub fn delete_refusal(username: &str) -> Response {
    ArtifactoryError::forbidden(format!(
        "The user: '{username}' is not authorized to delete build info. Delete permission is needed."
    ))
    .into_response()
}

/// The file name of a run in its build's folder.
pub fn run_file(number: &str, started: DateTime<Utc>) -> String {
    format!("{number}-{}.json", started.timestamp_millis())
}

/// One run of the global build table, as the storage view needs it.
#[derive(Debug, Clone)]
pub struct Run {
    pub name: String,
    pub number: String,
    pub started: DateTime<Utc>,
    pub created: DateTime<Utc>,
    pub owner: Option<Uuid>,
}

/// What a storage path of the build repository resolves to.
#[derive(Debug, PartialEq)]
pub enum View {
    /// A folder and its `(name, is_folder)` children.
    Folder(Vec<(String, bool)>),
    /// The run at index `i` of the given rows.
    File(usize),
    /// Something exists there, but nothing the caller may read.
    Hidden,
    /// Nothing there.
    Missing,
}

/// Resolve `path` of the build repository against `runs`, keeping only the
/// runs `viewer` sees. The root always exists; a build folder or run file
/// that exists only for others is [`View::Hidden`].
pub fn view(viewer: &BuildViewer, runs: &[Run], path: &str) -> View {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let sees = |r: &Run| viewer.sees(&r.name, &r.number, r.owner);
    match segments.as_slice() {
        [] => {
            let mut names: Vec<String> = runs
                .iter()
                .filter(|r| sees(r))
                .map(|r| r.name.clone())
                .collect();
            names.sort();
            names.dedup();
            View::Folder(names.into_iter().map(|n| (n, true)).collect())
        }
        [name] => {
            let all: Vec<&Run> = runs.iter().filter(|r| r.name == *name).collect();
            if all.is_empty() {
                return View::Missing;
            }
            let mut files: Vec<(String, bool)> = all
                .into_iter()
                .filter(|r| sees(r))
                .map(|r| (run_file(&r.number, r.started), false))
                .collect();
            if files.is_empty() {
                return View::Hidden;
            }
            files.sort();
            files.dedup();
            View::Folder(files)
        }
        [name, file] => match runs
            .iter()
            .position(|r| r.name == *name && run_file(&r.number, r.started) == *file)
        {
            Some(i) if sees(&runs[i]) => View::File(i),
            Some(_) => View::Hidden,
            None => View::Missing,
        },
        _ => View::Missing,
    }
}

fn ms(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// The file info of a run's JSON document `bytes`.
pub fn file_body(base: &str, path: &str, run: &Run, by: &str, bytes: &[u8]) -> Value {
    let uri = storage_uri(base, BUILD_REPO, path);
    json!({
        "repo": BUILD_REPO,
        "path": format!("/{path}"),
        "created": ms(run.created),
        "createdBy": by,
        "lastModified": ms(run.created),
        "modifiedBy": by,
        "lastUpdated": ms(run.created),
        "downloadUri": format!("{base}/{BUILD_REPO}/{path}"),
        "mimeType": "application/json",
        "size": bytes.len().to_string(),
        "checksums": {
            "sha1": hex::encode(Sha1::digest(bytes)),
            "md5": hex::encode(Md5::digest(bytes)),
            "sha256": hex::encode(Sha256::digest(bytes)),
        },
        "originalChecksums": {"sha256": hex::encode(Sha256::digest(bytes))},
        "uri": uri,
    })
}

// --------------------------------------------------------------- handler ----

/// Hook H30: the storage API on `artifactory-build-info`. `None` for any
/// other repository key.
pub async fn storage(
    state: &SharedState,
    user: &AuthExtension,
    method: &Method,
    key: &str,
    path: &str,
    base: &str,
    headers: &HeaderMap,
) -> Option<ApiResult<Response>> {
    if key != BUILD_REPO {
        return None;
    }
    Some(serve(state, user, method, path, base, headers).await)
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    tracing::warn!(error = %e, "build repository view failed");
    ArtifactoryError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Build-info storage error",
    )
}

async fn serve(
    state: &SharedState,
    user: &AuthExtension,
    method: &Method,
    path: &str,
    base: &str,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    if *method != Method::GET {
        return Err(ArtifactoryError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "Only reads are supported on the build repository",
        ));
    }
    let auth = CompatAuthState::new(state);
    let secret = crate::compat::access_tokens::presented_secret(headers);
    let seen_by = viewer(state, &auth, user, secret)
        .await
        .map_err(|r| ArtifactoryError::new(r.status(), "Build permissions unavailable"))?;
    let name = path.split('/').find(|s| !s.is_empty());
    let rows: Vec<RunRow> = arsenal_store::query_as(
        "SELECT name, number, started, created_at, created_by FROM compat_build_info \
             WHERE ($1::text IS NULL OR name = $1) ORDER BY name, started DESC LIMIT $2",
    )
    .bind(name)
    .bind(ROW_CAP)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let runs: Vec<Run> = rows
        .into_iter()
        .map(|(name, number, started, created, owner)| Run {
            name,
            number,
            started,
            created,
            owner,
        })
        .collect();
    match view(&seen_by, &runs, path) {
        View::Folder(children) => {
            let created = runs
                .iter()
                .map(|r| r.created)
                .min()
                .unwrap_or_else(Utc::now);
            Ok(Json(folder_info(base, BUILD_REPO, path, created, &children)).into_response())
        }
        View::File(i) => {
            let run = &runs[i];
            let body: Value = arsenal_store::query_scalar(
                "SELECT body FROM compat_build_info WHERE name = $1 AND number = $2",
            )
            .bind(&run.name)
            .bind(&run.number)
            .fetch_one(&state.db)
            .await
            .map_err(db_err)?;
            let by: Option<String> = match run.owner {
                Some(id) => arsenal_store::query_scalar("SELECT username FROM users WHERE id = $1")
                    .bind(id)
                    .fetch_optional(&state.db)
                    .await
                    .map_err(db_err)?,
                None => None,
            };
            let bytes = serde_json::to_vec(&body).unwrap_or_default();
            let clean = path.trim_matches('/');
            Ok(Json(file_body(
                base,
                clean,
                run,
                by.as_deref().unwrap_or("anonymous"),
                &bytes,
            ))
            .into_response())
        }
        View::Hidden => Err(ArtifactoryError::forbidden(format!(
            "The user: '{}' is not authorized to read build info. Read permission is needed.",
            user.username
        ))),
        View::Missing => Err(ArtifactoryError::not_found(format!(
            "Unable to find item: {BUILD_REPO}/{path}"
        ))),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::security::permissions::Target as PermissionTarget;
    use chrono::TimeZone;

    fn run(name: &str, number: &str, owner: Option<Uuid>) -> Run {
        let t = Utc.timestamp_millis_opt(1_767_225_600_000).unwrap();
        Run {
            name: name.into(),
            number: number.into(),
            started: t,
            created: t,
            owner,
        }
    }

    fn reader(patterns: &[&str]) -> BuildViewer {
        let doc = json!({
            "build": {"repositories": [BUILD_REPO], "include-patterns": patterns,
                      "exclude-patterns": [], "actions": {"users": {"u": ["read"]}}}
        });
        let target = PermissionTarget::parse("p", doc.as_object().unwrap()).unwrap();
        let user = AuthExtension {
            user_id: Uuid::new_v4(),
            username: "u".into(),
            ..Default::default()
        };
        BuildViewer::new(&user, &[target], &["u".to_string()], &[])
    }

    #[test]
    fn refusal_texts_match_the_original() {
        let r = delete_refusal("bob");
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert_eq!(read_refusal("bob").status(), StatusCode::FORBIDDEN);
    }

    #[test]
    fn run_files_carry_the_start_millis() {
        let r = run("b", "7", None);
        assert_eq!(run_file(&r.number, r.started), "7-1767225600000.json");
    }

    #[test]
    fn a_build_section_opens_its_folder_only() {
        let runs = vec![
            run("a", "1", None),
            run("b", "1", None),
            run("b", "2", None),
        ];
        let v = reader(&["b/**"]);
        assert_eq!(view(&v, &runs, ""), View::Folder(vec![("b".into(), true)]));
        assert_eq!(
            view(&v, &runs, "b"),
            View::Folder(vec![
                ("1-1767225600000.json".into(), false),
                ("2-1767225600000.json".into(), false)
            ])
        );
        assert_eq!(view(&v, &runs, "b/2-1767225600000.json"), View::File(2));
        assert_eq!(view(&v, &runs, "a"), View::Hidden);
        assert_eq!(view(&v, &runs, "a/1-1767225600000.json"), View::Hidden);
        assert_eq!(view(&v, &runs, "c"), View::Missing);
        assert_eq!(view(&v, &runs, "b/9.json"), View::Missing);
        assert_eq!(view(&v, &runs, "b/x/y"), View::Missing);
    }

    #[test]
    fn without_a_section_only_own_runs_show() {
        let me = Uuid::new_v4();
        let runs = vec![run("a", "1", Some(me)), run("b", "1", None)];
        let mut v = reader(&["zzz/**"]);
        v.user_id = me;
        assert_eq!(view(&v, &runs, ""), View::Folder(vec![("a".into(), true)]));
        assert_eq!(view(&v, &runs, "b"), View::Hidden);
    }

    #[test]
    fn admins_see_everything() {
        let runs = vec![run("a", "1", None)];
        let v = BuildViewer {
            admin: true,
            ..Default::default()
        };
        assert_eq!(
            view(&v, &runs, "a"),
            View::Folder(vec![("1-1767225600000.json".into(), false)])
        );
    }

    #[test]
    fn file_info_has_checksums_and_uris() {
        let r = run("b", "1", None);
        let v = file_body(
            "http://h/artifactory",
            "b/1-1767225600000.json",
            &r,
            "u",
            b"{}",
        );
        assert_eq!(v["repo"], BUILD_REPO);
        assert_eq!(v["path"], "/b/1-1767225600000.json");
        assert_eq!(v["size"], "2");
        assert_eq!(
            v["uri"],
            "http://h/artifactory/api/storage/artifactory-build-info/b/1-1767225600000.json"
        );
        assert_eq!(
            v["checksums"]["sha1"],
            "bf21a9e8fbc5a3846fb05b4fa0859e0917b2202f"
        );
    }
}
