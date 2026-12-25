//! Docker client addressing and optional one-way, read-only fallback.
//! A native path can coexist with a Nexus port without invalidating the
//! imported document. Routing is pinned to repository IDs, not reusable names.
use crate::{
    api::SharedState,
    compat::{auth::CompatAdmin, error::ArtifactoryError},
    error::AppError,
    models::repository::RepositoryType,
    services::repository_service::format_handler_key,
};
use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Default, Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Routing {
    pub use_path: bool,
    pub connector_host: Option<String>,
    /// Remote Docker repository, optionally followed by an upstream namespace.
    pub fallback: Option<String>,
    #[serde(skip_deserializing)]
    pub remote_id: Option<Uuid>,
}

fn setting(id: Uuid) -> String {
    format!("docker.route.{id}")
}

pub async fn load(db: &StorePool, id: Uuid) -> arsenal_store::Result<Routing> {
    let v: Option<Value> =
        arsenal_store::query_scalar("SELECT value FROM system_settings WHERE key = $1")
            .bind(setting(id))
            .fetch_optional(db)
            .await?;
    let Some(mut v) = v else {
        return Ok(Routing::default());
    };
    let remote_id = v
        .as_object_mut()
        .and_then(|o| o.remove("remoteId"))
        .filter(|s| !s.is_null())
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| arsenal_store::Error::Protocol(format!("invalid registry target: {e}")))?;
    let mut route: Routing = serde_json::from_value(v)
        .map_err(|e| arsenal_store::Error::Protocol(format!("invalid registry route: {e}")))?;
    route.remote_id = remote_id;
    Ok(route)
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

fn valid_target(s: &str) -> bool {
    s.len() <= 255
        && s.split('/').all(|p| {
            !matches!(p, "" | "." | "..")
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

pub async fn save(
    State(state): State<SharedState>,
    CompatAdmin(user): CompatAdmin,
    Path(key): Path<String>,
    Json(mut route): Json<Routing>,
) -> Result<Json<Routing>, ArtifactoryError> {
    let service = state.create_repository_service();
    let repo = service.get_by_key(&key).await?;
    let bad = ArtifactoryError::bad_request;
    if format_handler_key(&repo.format) != "oci" {
        return Err(bad("Docker or OCI repository required"));
    }
    if route
        .connector_host
        .as_deref()
        .is_some_and(|s| !valid_host(s))
    {
        return Err(bad(
            "Use a connector DNS name or IPv4 address without a port",
        ));
    }
    if let Some(target) = route.fallback.as_deref() {
        if repo.repo_type != RepositoryType::Local || !valid_target(target) {
            return Err(bad("Use a remote repository key and an optional namespace on a local Docker repository"));
        }
        let remote = service
            .get_by_key(target.split('/').next().unwrap_or_default())
            .await?;
        if remote.repo_type != RepositoryType::Remote
            || format_handler_key(&remote.format) != "oci"
            || remote.id == repo.id
        {
            return Err(bad(
                "Fallback must name a separate remote Docker repository",
            ));
        }
        route.remote_id = Some(remote.id);
    }
    arsenal_store::query(
        "INSERT INTO system_settings (key, value, updated_by) VALUES ($1,$2,$3)
        ON CONFLICT (key) DO UPDATE SET value=$2, updated_by=$3, updated_at=NOW()",
    )
    .bind(setting(repo.id))
    .bind(serde_json::json!(&route))
    .bind(user.user_id)
    .execute(&state.db)
    .await
    .map_err(AppError::from)?;
    Ok(Json(route))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connector_and_fallback_are_names_only() {
        assert!(valid_host("registry.site-2.test"));
        assert!(valid_host("10.0.0.1"));
        assert!(valid_target("peer-remote/docker-hosted"));
        for invalid in [
            "",
            "http://host",
            "u:p@repo",
            "foo..bar/",
            "a b",
            "a;cmd",
            "../x",
            "x//y",
            "x/%2e",
        ] {
            assert!(!valid_target(invalid));
            assert!(!valid_host(invalid));
        }
    }
}
