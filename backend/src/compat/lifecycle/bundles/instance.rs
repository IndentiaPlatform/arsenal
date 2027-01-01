//! Instance-level release bundle reads (task 2.5, REQ-LIFECYCLE-035, 044):
//! `config`, `environments`, `environments/all`, `signing_keys`,
//! `internal/names`, `internal/system/version` and the `received` family.
//!
//! This instance is a distribution source only: it never receives bundles,
//! so every `received` read is an empty page and every received version is
//! unknown (`404`).

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::repo::BUNDLE_REPO;

use super::model::decode_segment;
use super::sign::DEFAULT_KEY;

/// The default repository of application versions.
pub const APPLICATION_VERSIONS_REPO: &str = "application-versions";
/// The signing key type the original reports for its default key.
pub const DEFAULT_KEY_TYPE: &str = "GPG";

/// `GET config`.
pub fn config_body() -> Value {
    json!({
        "default_release_bundles_repository_key": BUNDLE_REPO,
        "default_application_versions_repository_key": APPLICATION_VERSIONS_REPO,
    })
}

/// `GET signing_keys`.
pub fn signing_keys_body() -> Value {
    json!({ "signing_keys": [{ "name": DEFAULT_KEY, "type": DEFAULT_KEY_TYPE }] })
}

/// `GET environments` and `environments/all`.
pub fn environments_body(names: Vec<String>) -> Value {
    json!({ "environments": names })
}

/// The service version `internal/system/version` answers.
pub fn service_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// `GET received`.
pub fn received_body() -> Value {
    json!({ "release_bundles": [], "total": 0 })
}

/// `GET received/<n>`.
pub fn received_versions_body() -> Value {
    json!({ "versions": [], "total": 0 })
}

/// `GET received/<n>/<v>/artifacts`.
pub fn received_artifacts_body() -> Value {
    json!({ "artifacts": [], "total": 0, "limit": super::read::DEFAULT_LIMIT, "offset": 0 })
}

pub async fn config(CompatUser(_user): CompatUser) -> Json<Value> {
    Json(config_body())
}

pub async fn signing_keys(CompatUser(_user): CompatUser) -> Json<Value> {
    Json(signing_keys_body())
}

/// The global stages, in creation order.
pub async fn environments(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
) -> Response {
    let rows = arsenal_store::query_scalar::<_, String>(
        "SELECT name FROM compat_lc_stages WHERE project_key IS NULL ORDER BY created_at, name",
    )
    .fetch_all(&state.db)
    .await;
    match rows {
        Ok(names) => Json(environments_body(names)).into_response(),
        Err(e) => {
            ArtifactoryError::from(crate::error::AppError::Database(e.to_string())).into_response()
        }
    }
}

pub async fn system_version(CompatUser(_user): CompatUser) -> Response {
    (
        [(header::CONTENT_TYPE, "text/plain")],
        service_version().to_string(),
    )
        .into_response()
}

pub async fn received(CompatUser(_user): CompatUser) -> Json<Value> {
    Json(received_body())
}

pub async fn received_versions(
    CompatUser(_user): CompatUser,
    Path(_name): Path<String>,
) -> Json<Value> {
    Json(received_versions_body())
}

pub async fn received_artifacts(
    CompatUser(_user): CompatUser,
    Path(_nv): Path<(String, String)>,
) -> Json<Value> {
    Json(received_artifacts_body())
}

/// `GET received/<n>/<v>[/status]` and `DELETE received/<n>/<v>`: no
/// received version exists.
pub async fn received_unknown(
    CompatUser(_user): CompatUser,
    Path((name, version)): Path<(String, String)>,
) -> Response {
    unknown_received(&name, &decode_segment(&version)).into_response()
}

pub fn unknown_received(name: &str, version: &str) -> ArtifactoryError {
    ArtifactoryError::new(
        StatusCode::NOT_FOUND,
        format!("Received release bundle {name}/{version} not found"),
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_names_the_default_repositories() {
        let b = config_body();
        assert_eq!(
            b["default_release_bundles_repository_key"],
            "release-bundles-v2"
        );
        assert_eq!(
            b["default_application_versions_repository_key"],
            "application-versions"
        );
    }

    #[test]
    fn signing_keys_list_the_default_gpg_key() {
        let b = signing_keys_body();
        assert_eq!(b["signing_keys"][0]["name"], "default-lifecycle-key");
        assert_eq!(b["signing_keys"][0]["type"], "GPG");
    }

    #[test]
    fn environments_wrap_the_names() {
        let b = environments_body(vec!["DEV".into(), "PROD".into()]);
        assert_eq!(b, json!({"environments": ["DEV", "PROD"]}));
    }

    #[test]
    fn service_version_is_semver() {
        let v = service_version();
        let parts: Vec<_> = v.split('.').take(3).collect();
        assert_eq!(parts.len(), 3);
        assert!(parts[0].parse::<u64>().is_ok() && parts[1].parse::<u64>().is_ok());
    }

    #[test]
    fn received_pages_are_empty() {
        assert_eq!(received_body()["total"], 0);
        assert_eq!(
            received_versions_body(),
            json!({"versions": [], "total": 0})
        );
        let a = received_artifacts_body();
        assert_eq!(a["artifacts"], json!([]));
        assert_eq!(a["total"], 0);
        assert_eq!(unknown_received("n", "1").status, StatusCode::NOT_FOUND);
    }
}
