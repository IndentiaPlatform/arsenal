//! The local-to-federated conversion (plan 11.1; REQ-FEDERATION-005).
//!
//! Push replications themselves (`api/replications/<key>`) are the core
//! wave's `compat::replication` on `compat_af_replications`; this wave's
//! single-target store (`compat_fd_replications`, 1071) was dropped by
//! migration 1211. The conversion deletes the repository's push
//! replication from the core table.
//!
//! - `POST api/federation/migrate/<key>`: a local repository becomes
//!   federated (its own member only) and loses its push replication.

use axum::{
    extract::{OriginalUri, Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::{handlers::artifactory_base, model::RClass, store};
use crate::error::AppError;
use crate::models::repository::{Repository, RepositoryType};

use super::members;

type ApiResult<T> = Result<T, ArtifactoryError>;

/// Placeholder a read shows instead of a stored password.
const REDACTED: &str = "**********";
/// Default socket timeout of a target.
const SOCKET_TIMEOUT_MS: i64 = 15_000;

/// The routes of this module.
/// `api/replications/<key>` belongs to the core wave's `compat::replication`
/// (reached through `compat::yielded`); only the conversion is routed here.
pub fn routes() -> Router<SharedState> {
    Router::new().route("/artifactory/api/federation/migrate/{key}", post(migrate))
}

fn internal(e: impl std::fmt::Display) -> ArtifactoryError {
    // The cause is only logged (review m6).
    tracing::error!(error = %e, "compat federation request failed");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

/// The answer the original gives a repository without replication (the
/// core wave's `compat::replication` serves the routes now).
#[cfg(test)]
fn no_replication() -> ArtifactoryError {
    ArtifactoryError::not_found("Could not find replication")
}

async fn find_repo(state: &SharedState, key: &str) -> ApiResult<Option<Repository>> {
    match state.create_repository_service().get_by_key(key).await {
        Ok(r) => Ok(Some(r)),
        Err(AppError::NotFound(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// A validated push target: the stored fields (without credentials).
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub url: String,
    pub username: String,
    pub password: Option<String>,
    pub config: Map<String, Value>,
}

fn bool_field(body: &Map<String, Value>, field: &str, default: bool) -> Result<bool, String> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("Invalid value for '{field}': expected a boolean")),
    }
}

/// Whether `cron` has the 6 or 7 fields of a Quartz expression.
pub fn is_cron(cron: &str) -> bool {
    matches!(cron.split_whitespace().count(), 6 | 7)
}

/// Parse a `PUT api/replications/<key>` body.
pub fn parse_target(body: &Value) -> Result<Target, String> {
    let body = body
        .as_object()
        .ok_or("The replication configuration must be a JSON object")?;
    let str_field = |f: &str| body.get(f).and_then(Value::as_str).map(str::trim);
    let url = str_field("url")
        .filter(|u| !u.is_empty())
        .ok_or("A push replication requires a target 'url'")?;
    let parsed = reqwest::Url::parse(url).map_err(|_| format!("Invalid target URL '{url}'"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("Invalid target URL '{url}'"));
    }
    if super::members::has_userinfo(url) {
        return Err(super::members::USERINFO_REFUSED.to_string());
    }
    let cron = str_field("cronExp").ok_or("A replication requires a 'cronExp'")?;
    if !is_cron(cron) {
        return Err(format!("Invalid cron expression '{cron}'"));
    }
    let socket = match body.get("socketTimeoutMillis") {
        None | Some(Value::Null) => SOCKET_TIMEOUT_MS,
        Some(v) => v
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or("Invalid value for 'socketTimeoutMillis'")?,
    };
    let mut config = Map::new();
    config.insert("cronExp".into(), json!(cron));
    config.insert("enabled".into(), json!(bool_field(body, "enabled", true)?));
    config.insert(
        "syncDeletes".into(),
        json!(bool_field(body, "syncDeletes", false)?),
    );
    config.insert(
        "syncProperties".into(),
        json!(bool_field(body, "syncProperties", true)?),
    );
    config.insert(
        "syncStatistics".into(),
        json!(bool_field(body, "syncStatistics", false)?),
    );
    config.insert(
        "enableEventReplication".into(),
        json!(bool_field(body, "enableEventReplication", false)?),
    );
    config.insert("socketTimeoutMillis".into(), json!(socket));
    if let Some(p) = str_field("pathPrefix") {
        config.insert("pathPrefix".into(), json!(p));
    }
    Ok(Target {
        url: url.to_string(),
        username: str_field("username").unwrap_or_default().to_string(),
        password: str_field("password")
            .filter(|p| !p.is_empty())
            .map(str::to_string),
        config,
    })
}

/// The read form of a stored target.
pub fn render(
    repo_key: &str,
    url: &str,
    username: &str,
    has_password: bool,
    replication_key: &str,
    config: &Map<String, Value>,
) -> Value {
    let mut doc = config.clone();
    doc.insert("repoKey".into(), json!(repo_key));
    doc.insert("url".into(), json!(url));
    doc.insert("username".into(), json!(username));
    doc.insert(
        "password".into(),
        json!(if has_password { REDACTED } else { "" }),
    );
    doc.insert("replicationKey".into(), json!(replication_key));
    Value::Object(doc)
}

/// Insert the federated config of a repository without a compat row, or
/// merge only the members field into an existing row that has no member
/// list yet (`$5`; review m14).
const MIGRATE_UPSERT_SQL: &str = "INSERT INTO compat_repo_config \
     (repository_id, rclass, package_type, config, updated_at) \
     VALUES ($1, $2, $3, $4, now()) \
     ON CONFLICT (repository_id) DO UPDATE \
     SET config = compat_repo_config.config || jsonb_build_object('members', $5::jsonb), \
         updated_at = now() \
     WHERE jsonb_typeof(compat_repo_config.config -> 'members') IS DISTINCT FROM 'array'";

/// `POST api/federation/migrate/<key>`: a local repository becomes a
/// federated one with only its own member; its push replication goes.
async fn migrate(
    State(state): State<SharedState>,
    _: CompatAdmin,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> ApiResult<Response> {
    let repo = find_repo(&state, &key)
        .await?
        .ok_or_else(|| ArtifactoryError::bad_request(format!("Repository '{key}' not found")))?;
    if repo.repo_type != RepositoryType::Local {
        return Err(ArtifactoryError::bad_request(format!(
            "Repository '{key}' is not a local repository"
        )));
    }
    let mut views = store::load_views(&state.db, std::slice::from_ref(&repo)).await?;
    let view = views.pop().ok_or_else(|| internal("view"))?;
    // Review m14: the conversion and the replication removal commit together,
    // and the members field is merged into the stored row in one statement
    // (a concurrent config write is not overwritten; a repeated or concurrent
    // migrate leaves an existing member list alone).
    let mut tx = state.db.begin().await.map_err(internal)?;
    if !members::is_federated_config(&view.config) {
        let base = artifactory_base(&headers, &uri);
        let own = members::to_value(&members::with_self(vec![], &base, &key));
        let mut config = view.config.clone();
        config.insert(members::MEMBERS_FIELD.into(), own.clone());
        arsenal_store::query(MIGRATE_UPSERT_SQL)
            .bind(repo.id)
            .bind(RClass::Local.as_str())
            .bind(view.package_type.name)
            .bind(Value::Object(config))
            .bind(own)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    // Push replications live in the core wave's `compat_af_replications`
    // (migration 917 renamed 911's `compat_replications`; `url IS NULL` is a
    // remote's pull replication, not touched here).
    arsenal_store::query(
        "DELETE FROM compat_af_replications WHERE repository_id = $1 AND url IS NOT NULL",
    )
    .bind(repo.id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"))],
        format!("Repository '{key}' was migrated to a federated repository"),
    )
        .into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_need_a_url_and_a_cron() {
        let t = parse_target(&json!({
            "url": "http://h/artifactory/t", "username": "u", "password": "p",
            "enabled": false, "cronExp": "0 0 12 * * ?"
        }))
        .unwrap();
        assert_eq!(t.url, "http://h/artifactory/t");
        assert_eq!(t.password.as_deref(), Some("p"));
        assert_eq!(t.config["enabled"], false);
        assert_eq!(t.config["syncProperties"], true);
        assert_eq!(t.config["socketTimeoutMillis"], SOCKET_TIMEOUT_MS);
        for bad in [
            json!([]),
            json!({"cronExp": "0 0 12 * * ?"}),
            json!({"url": "ftp://h/x", "cronExp": "0 0 12 * * ?"}),
            json!({"url": "http://h/x", "cronExp": "not a cron"}),
            json!({"url": "http://h/x"}),
            json!({"url": "http://h/x", "cronExp": "0 0 12 * * ?", "enabled": "yes"}),
            json!({"url": "http://h/x", "cronExp": "0 0 12 * * ?", "socketTimeoutMillis": -1}),
        ] {
            assert!(parse_target(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_never_show_the_password() {
        let t =
            parse_target(&json!({"url": "http://h/t", "cronExp": "0 0 12 * * ? 2030"})).unwrap();
        let doc = render("s", &t.url, "u", true, "rk", &t.config);
        assert_eq!(doc["password"], REDACTED);
        assert_eq!(doc["repoKey"], "s");
        assert_eq!(doc["replicationKey"], "rk");
        assert_eq!(doc["enableEventReplication"], false);
        assert_eq!(
            render("s", "u", "", false, "rk", &Map::new())["password"],
            ""
        );
        assert_eq!(no_replication().status, StatusCode::NOT_FOUND);
    }
}
