//! Per-format maintenance calls Artifactory answers and the fork does not
//! (plan task 3.15).
//!
//! - `POST /artifactory/api/terraform/<r>/reindex` (REQ-LATER-MISC-020): the
//!   fork builds the Terraform registry answers from the database on every
//!   read, so there is no index to recalculate; the call is acknowledged with
//!   Artifactory's `text/plain` "scheduled to run" line. An unknown key is
//!   `404 "Not Found"`, another format `400`.
//! - npm audit on a local repository (REQ-LATER-MISC-021, hook H19 in
//!   `compat/content/mod.rs`): `POST <local>/-/npm/v1/security/advisories/bulk`
//!   (and the `audits` / `audits/quick` forms of the same service) answers
//!   `404` "Repo <r> does not support npm audit". Remote and virtual
//!   repositories keep the native audit proxy.
//! - `GET /artifactory/api/npm/auth` (REQ-NPM-032, REQ-JF-CLI-LATER-011, hook
//!   H20 in `compat/npm_api.rs::npmrc_body`): the original answers only the
//!   `_auth` line, no `always-auth` and no `email`. Wrapped `jf npm` copies
//!   this fragment verbatim into the temporary project `.npmrc`.
//! - `POST /artifactory/api/gems/<r>/api/v1/gems` (REQ-JF-CLI-LATER-025, hook
//!   H21 in `api/handlers/rubygems.rs::push_gem`): Artifactory keeps every
//!   gem of a local repository in `gems/<file>.gem`; the native handler stored
//!   a push under `<name>/<version>/`, so `jf ruby gem push` stamped its build
//!   properties there and `api/storage/<r>/gems/<file>` answered 404.
//! - NuGet V3 service index (REQ-JF-CLI-LATER-037, REQ-SECURITY-002, hook H25
//!   in `compat/formats/lang/nuget.rs::serve_v3`): Artifactory answers an
//!   anonymous `api/nuget/v3/<r>/index.json` of a repository the anonymous
//!   user may not read with `401` and a Basic challenge, like every other
//!   read. Tomcat writes no reason phrase, so .NET reports "Response status
//!   code does not indicate success: 401." and PSResourceGet's publish fails
//!   in its service-index branch ("The Credential provided was incorrect.
//!   Exception '…'"). The fork served the index to anyone.
//! - Hugging Face ML layout (REQ-JF-CLI-LATER-026, hook H22 in
//!   `compat/formats/cloud/huggingface.rs`): Artifactory names a revision
//!   folder `<rev>_<ISO-8601 UTC timestamp>` and its info document
//!   `.jfrog_huggingface_<kind>_info.json`; the fork used epoch millis and
//!   `huggingface_<kind>_info.json`, so `jf hf upload` found no info file.

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Router,
};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::authz::{self, Denied, Refusal};

pub fn routes() -> Router<SharedState> {
    Router::new().route(
        "/artifactory/api/terraform/{repo}/reindex",
        post(terraform_reindex),
    )
}

fn text_plain(status: StatusCode, body: String) -> Response {
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}

/// `(format, repo_type)` of the live repository `key`.
async fn repo_kind(state: &SharedState, key: &str) -> Option<(String, String)> {
    arsenal_store::query_as(
        "SELECT format::text, repo_type::text FROM repositories \
         WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

/// Database formats Artifactory files under the `terraform` package type.
pub fn is_terraform(format: &str) -> bool {
    matches!(format, "terraform" | "opentofu")
}

/// The answer to a Terraform reindex of `key` whose format is `format`
/// (`None`: no such repository).
pub fn terraform_reindex_answer(key: &str, format: Option<&str>) -> Response {
    match format {
        Some(f) if is_terraform(f) => text_plain(
            StatusCode::OK,
            format!("Recalculating index for terraform repository {key} scheduled to run"),
        ),
        Some(_) => {
            ArtifactoryError::bad_request(format!("Repository {key} is not a terraform repository"))
                .into_response()
        }
        None => ArtifactoryError::not_found("Not Found").into_response(),
    }
}

async fn terraform_reindex(
    State(state): State<SharedState>,
    _admin: CompatAdmin,
    Path(key): Path<String>,
) -> Response {
    let format = repo_kind(&state, &key).await.map(|(f, _)| f);
    terraform_reindex_answer(&key, format.as_deref())
}

/// Whether `rest` (below `api/npm/<key>/`) is a call of the npm audit service.
/// The `.npmrc` fragment `api/npm/auth` answers: the `_auth` line only.
pub fn npm_auth_fragment(auth: &str) -> String {
    format!("_auth = {auth}\n")
}

pub fn is_npm_audit(method: &Method, rest: &str) -> bool {
    method == Method::POST
        && matches!(
            rest.trim_end_matches('/'),
            "-/npm/v1/security/advisories/bulk"
                | "-/npm/v1/security/audits"
                | "-/npm/v1/security/audits/quick"
        )
}

/// The refusal of an npm audit through the local repository `key`.
pub fn npm_audit_refusal(key: &str) -> Response {
    text_plain(
        StatusCode::NOT_FOUND,
        format!("Repo {key} does not support npm audit"),
    )
}

/// Hook H19: an npm audit call through a local npm repository is refused like
/// Artifactory does; anything else (`None`) goes on to the native handler.
pub async fn npm_local_audit(
    state: &SharedState,
    method: &Method,
    key: &str,
    rest: &str,
) -> Option<Response> {
    if !is_npm_audit(method, rest) {
        return None;
    }
    let key = urlencoding::decode(key)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| key.to_string());
    match repo_kind(state, &key).await {
        Some((format, repo_type))
            if repo_type == "local" && crate::compat::npm::is_npm(&format) =>
        {
            Some(npm_audit_refusal(&key))
        }
        _ => None,
    }
}

/// The repository path a pushed gem is stored at: `gems/<file>` as on
/// Artifactory (hook H21). A file name that is not one plain path segment
/// (a gemspec name or version carrying `/`, `\\`, `%` or a leading dot)
/// keeps the native `<name>/<version>/<file>` form, so the caller's
/// traversal check rejects it exactly as before.
pub fn gem_push_path(name: &str, version: &str, filename: &str) -> String {
    let plain =
        !filename.is_empty() && !filename.starts_with('.') && !filename.contains(['/', '\\', '%']);
    if plain {
        format!("gems/{filename}")
    } else {
        format!("{name}/{version}/{filename}")
    }
}

/// The info document of a Hugging Face revision folder (hook H22):
/// `.jfrog_huggingface_model_info.json` / `.jfrog_huggingface_dataset_info.json`.
pub fn hf_info_file(singular: &str) -> String {
    format!(".jfrog_huggingface_{singular}_info.json")
}

/// The timestamp half of a Hugging Face revision folder `<rev>_<stamp>`
/// (hook H22): ISO-8601 UTC with milliseconds, e.g. `2026-12-04T14:56:00.593Z`.
pub fn hf_folder_stamp(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// Epoch millis of a revision folder's stamp (hook H22): the ISO form
/// [`hf_folder_stamp`] writes, or the plain millis of folders written before.
pub fn hf_folder_millis(stamp: &str) -> Option<i64> {
    if let Ok(ms) = stamp.parse::<i64>() {
        return Some(ms);
    }
    chrono::DateTime::parse_from_rfc3339(stamp)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// Hook H25: `Some(401)` when an anonymous caller (or one whose credential
/// does not resolve) asks for the V3 service index of repository `key` that
/// the anonymous user may not read. An
/// authenticated caller, or an anonymous one with a read grant, gets `None`
/// and the index as before.
pub async fn nuget_index_gate(headers: &HeaderMap, key: &str, path: &str) -> Option<Response> {
    use crate::compat::auth::{AUTH_REQUIRED, BAD_CREDENTIALS};
    match authz::decide(headers, key, "read", "").await {
        Err(Denied::Refused(Refusal::Unauthenticated)) => Some(bare_401(path, AUTH_REQUIRED)),
        // NuGet answers the challenge with `Basic Og==` (empty user and
        // password) when it holds no credential; Artifactory refuses that too.
        Err(Denied::Respond(r)) if r.status() == StatusCode::UNAUTHORIZED => {
            Some(bare_401(path, BAD_CREDENTIALS))
        }
        _ => None,
    }
}

/// The `401` of [`nuget_index_gate`]: the Artifactory challenge and envelope,
/// with an empty reason phrase (`HTTP/1.1 401 `) as Tomcat writes it.
pub fn bare_401(path: &str, message: &str) -> Response {
    let mut resp = crate::compat::auth::unauthorized(path, message);
    resp.extensions_mut()
        .insert(hyper::ext::ReasonPhrase::from_static(b""));
    resp
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    #[test]
    fn nuget_index_refusal_is_a_bare_401_with_the_basic_challenge() {
        let r = super::bare_401(
            "/artifactory/api/nuget/v3/r/index.json",
            crate::compat::auth::AUTH_REQUIRED,
        );
        assert_eq!(r.status(), axum::http::StatusCode::UNAUTHORIZED);
        assert_eq!(
            r.headers()
                .get(axum::http::header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok()),
            Some(crate::compat::auth::REALM_CHALLENGE)
        );
        let reason = r.extensions().get::<hyper::ext::ReasonPhrase>();
        assert_eq!(reason.map(|p| p.as_bytes()), Some(&b""[..]));
    }

    #[tokio::test]
    async fn nuget_index_gate_fails_closed_without_the_authz_context() {
        // Before `authz::install` every caller is "hidden", never
        // "unauthenticated": the gate then leaves the index alone.
        let h = axum::http::HeaderMap::new();
        assert!(super::nuget_index_gate(&h, "r", "/x").await.is_none());
    }

    #[test]
    fn hf_layout_names_match_artifactory() {
        assert_eq!(
            super::hf_info_file("model"),
            ".jfrog_huggingface_model_info.json"
        );
        assert_eq!(
            super::hf_info_file("dataset"),
            ".jfrog_huggingface_dataset_info.json"
        );
        let s = super::hf_folder_stamp(1_796_396_160_526);
        assert_eq!(s, "2026-12-04T14:56:00.526Z");
        assert_eq!(super::hf_folder_millis(&s), Some(1_796_396_160_526));
        assert_eq!(super::hf_folder_stamp(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            super::hf_folder_millis("1700000000000"),
            Some(1_700_000_000_000)
        );
        assert_eq!(super::hf_folder_millis("lead"), None);
    }

    #[test]
    fn a_pushed_gem_is_stored_in_the_gems_folder() {
        assert_eq!(
            super::gem_push_path("rails", "7.0.8", "rails-7.0.8.gem"),
            "gems/rails-7.0.8.gem"
        );
        assert_eq!(
            super::gem_push_path("nokogiri", "1.0", "nokogiri-1.0-x86_64-linux.gem"),
            "gems/nokogiri-1.0-x86_64-linux.gem"
        );
    }

    #[test]
    fn a_gem_file_name_with_path_characters_keeps_the_rejected_native_form() {
        for (name, version) in [
            ("../evil", "1.0.0"),
            ("rails", "1.0/../../x"),
            ("%2e%2e", "1.0.0"),
            ("..", "1.0.0"),
        ] {
            let filename = format!("{name}-{version}.gem");
            let path = super::gem_push_path(name, version, &filename);
            assert!(!path.starts_with("gems/"), "{path}");
            assert!(
                crate::services::upload_service::validate_artifact_path(&path).is_err(),
                "{path} must be rejected"
            );
        }
        assert_eq!(
            super::gem_push_path("a\\b", "1", "a\\b-1.gem"),
            "a\\b/1/a\\b-1.gem"
        );
        assert_eq!(super::gem_push_path("x", "1", ".x-1.gem"), "x/1/.x-1.gem");
    }

    #[test]
    fn npm_auth_fragment_is_the_auth_line_only() {
        let b = super::npm_auth_fragment("YTpi");
        assert_eq!(b, "_auth = YTpi\n");
        assert!(!b.contains("always-auth"));
        assert!(!b.contains("email"));
    }

    use super::*;
    use axum::body::to_bytes;

    #[allow(clippy::disallowed_methods)] // test: tiny bounded bodies
    async fn body(resp: Response) -> String {
        String::from_utf8(to_bytes(resp.into_body(), 1 << 16).await.unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn terraform_reindex_acknowledges_a_terraform_repository() {
        let resp = terraform_reindex_answer("tf-local", Some("terraform"));
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain"));
        assert_eq!(
            body(resp).await,
            "Recalculating index for terraform repository tf-local scheduled to run"
        );
        assert_eq!(
            terraform_reindex_answer("tofu", Some("opentofu")).status(),
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn terraform_reindex_refuses_unknown_and_foreign_repositories() {
        let resp = terraform_reindex_answer("nope", None);
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let b = body(resp).await;
        assert!(b.contains("\"message\":\"Not Found\""), "{b}");
        assert!(b.contains("\"status\":404"), "{b}");
        assert_eq!(
            terraform_reindex_answer("npm-local", Some("npm")).status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn npm_audit_paths_are_recognised() {
        for rest in [
            "-/npm/v1/security/advisories/bulk",
            "-/npm/v1/security/audits",
            "-/npm/v1/security/audits/quick/",
        ] {
            assert!(is_npm_audit(&Method::POST, rest), "{rest}");
        }
        assert!(!is_npm_audit(
            &Method::GET,
            "-/npm/v1/security/advisories/bulk"
        ));
        assert!(!is_npm_audit(&Method::POST, "lodash"));
        assert!(!is_npm_audit(&Method::POST, "-/v1/search"));
    }

    #[tokio::test]
    async fn npm_audit_refusal_names_the_repository() {
        let resp = npm_audit_refusal("npm-local");
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            body(resp).await,
            "Repo npm-local does not support npm audit"
        );
    }
}
