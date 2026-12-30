//! Cleanup policy CRUD (task 8.4, REQ-AF-CLEANUP-001, 004, 005, 010, 011,
//! 017) on `compat_cu_policies`, for the three kinds under
//! `$CU/<packages|builds|bundles>/policies` and the package policies under
//! `$CUI/packages/policies` (the UI variant shares the store).
//!
//! - `POST .../<key>` validates the document as sent, stores it with
//!   [`with_defaults`] and answers `201`; a taken key answers `409`.
//! - `GET .../<key>` and the list read it back; an unknown key is `404`
//!   "Policy '<key>' does not exist".
//! - `PUT .../<key>` replaces it (`404` unknown, `400` on a changed
//!   `enabled` or while a run is in progress); an omitted `enabled` keeps
//!   the stored value.
//! - `POST .../<key>/enablement {"enabled":bool}` toggles it.
//! - `DELETE .../<key>` answers `200` with an `info` text (`400` while a
//!   run is in progress). Runs keep the key as text, so they survive.
//! - `PUT .../<key>/run` is [`super::run::trigger`] (task 8.7).
//!
//! - `PUT $CU/packages/policies/forceDisableAll` disables every package
//!   policy (`200`, empty body).
//!
//! Every route is admin-only: anonymous gets `401`.

use arsenal_store::StorePool;
use axum::{
    extract::{OriginalUri, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde_json::{json, Value};

use super::model::CU;
use super::policy::{with_defaults, PolicyKind};
use super::validate::{explicit_repos, validate, Known, KnownRepo, Mode, Refusal};
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::models::repository::{RepositoryFormat, RepositoryType};

/// `$CUI`: the cleanup UI API root; it serves package policies only.
pub const CUI: &str = "/artifactory/api/cleanup-ui";

type Answer = Result<Response, ArtifactoryError>;

/// The policy kind a request path names (`.../<segment>/policies...`).
pub fn kind_of_path(path: &str) -> Option<PolicyKind> {
    let rest = path
        .strip_prefix(CUI)
        .or_else(|| path.strip_prefix(CU))?
        .strip_prefix('/')?;
    let (segment, tail) = rest.split_once('/')?;
    if !(tail == "policies" || tail.starts_with("policies/")) {
        return None;
    }
    PolicyKind::from_segment(segment)
}

fn kind_of(uri: &OriginalUri) -> Result<PolicyKind, ArtifactoryError> {
    kind_of_path(uri.0.path()).ok_or_else(|| ArtifactoryError::not_found("Not Found"))
}

/// `404` for an unknown policy key.
pub fn not_found(key: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("Policy '{key}' does not exist"))
}

fn refusal((status, message): Refusal) -> ArtifactoryError {
    ArtifactoryError::new(status, message)
}

fn running(key: &str) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!(
        "Policy '{key}' cannot be changed while a run is in progress"
    ))
}

/// The noun the delete answer uses for a kind.
pub fn noun(kind: PolicyKind) -> &'static str {
    match kind {
        PolicyKind::Package => "Package",
        PolicyKind::Build => "Build",
        PolicyKind::ReleaseBundle => "Release Bundle",
    }
}

/// The `info` text of a successful delete.
pub fn deleted_info(kind: PolicyKind, key: &str) -> Value {
    json!({ "info": format!("{} Cleanup Policy {key} was deleted successfully.", noun(kind)) })
}

/// The document a `PUT` stores: an omitted `enabled` keeps the stored
/// value; a sent one that differs is refused.
pub fn merge_enabled(mut doc: Value, stored_enabled: bool) -> Result<Value, Refusal> {
    if let Value::Object(o) = &mut doc {
        match o.get("enabled") {
            None | Some(Value::Null) => {
                o.insert("enabled".into(), json!(stored_enabled));
            }
            Some(v) if v.as_bool() == Some(stored_enabled) => {}
            Some(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Invalid policy: the enabled state cannot be changed by an update, use the \
                     enablement endpoint"
                        .into(),
                ))
            }
        }
    }
    Ok(doc)
}

/// Whether a repository type holds packages a policy can clean.
pub fn hosts_packages(t: RepositoryType) -> bool {
    matches!(t, RepositoryType::Local | RepositoryType::Staging)
}

/// The `projectKey` column of a stored document.
fn project_key(doc: &Value) -> Option<String> {
    doc.get("projectKey")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub mod store {
    use super::*;

    fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
        tracing::error!("compat cleanup policies: {e}");
        ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
    }

    /// The explicit repositories and live bundle names validation needs.
    pub async fn known(
        db: &StorePool,
        kind: PolicyKind,
        doc: &Value,
    ) -> Result<Known, ArtifactoryError> {
        let mut known = Known::default();
        match kind {
            PolicyKind::Package => {
                let keys = explicit_repos(doc);
                if !keys.is_empty() {
                    let rows: Vec<(String, RepositoryFormat, RepositoryType)> =
                        arsenal_store::query_as(
                            "SELECT key, format, repo_type FROM repositories WHERE key = ANY($1)",
                        )
                        .bind(&keys)
                        .fetch_all(db)
                        .await
                        .map_err(db_err)?;
                    for (key, format, t) in rows {
                        known.repos.insert(
                            key,
                            KnownRepo {
                                hosts_packages: hosts_packages(t),
                                format,
                            },
                        );
                    }
                }
            }
            PolicyKind::ReleaseBundle => {
                known.bundle_names = arsenal_store::query_scalar(
                    "SELECT DISTINCT name FROM compat_lc_bundles WHERE deleted_at IS NULL",
                )
                .fetch_all(db)
                .await
                .map_err(db_err)?;
            }
            PolicyKind::Build => {}
        }
        Ok(known)
    }

    /// The stored document and `enabled` of a policy of `kind`.
    pub async fn get(
        db: &StorePool,
        kind: PolicyKind,
        key: &str,
    ) -> Result<Option<(Value, bool)>, ArtifactoryError> {
        arsenal_store::query_as(
            "SELECT document, enabled FROM compat_cu_policies \
             WHERE policy_key = $1 AND item_type = $2",
        )
        .bind(key)
        .bind(kind.item_type())
        .fetch_optional(db)
        .await
        .map_err(db_err)
    }

    pub async fn list(db: &StorePool, kind: PolicyKind) -> Result<Vec<Value>, ArtifactoryError> {
        arsenal_store::query_scalar(
            "SELECT document FROM compat_cu_policies WHERE item_type = $1 ORDER BY policy_key",
        )
        .bind(kind.item_type())
        .fetch_all(db)
        .await
        .map_err(db_err)
    }

    /// Insert; `false` when the key is taken (by any kind).
    pub async fn insert(
        db: &StorePool,
        kind: PolicyKind,
        key: &str,
        doc: &Value,
    ) -> Result<bool, ArtifactoryError> {
        let r = arsenal_store::query(
            "INSERT INTO compat_cu_policies (policy_key, item_type, enabled, project_key, document) \
             VALUES ($1, $2, false, $3, $4) ON CONFLICT (policy_key) DO NOTHING",
        )
        .bind(key)
        .bind(kind.item_type())
        .bind(project_key(doc))
        .bind(doc)
        .execute(db)
        .await
        .map_err(db_err)?;
        Ok(r.rows_affected() == 1)
    }

    pub async fn update(db: &StorePool, key: &str, doc: &Value) -> Result<(), ArtifactoryError> {
        let enabled = doc.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        arsenal_store::query(
            "UPDATE compat_cu_policies SET document = $2, enabled = $3, project_key = $4, \
             updated_at = now() WHERE policy_key = $1",
        )
        .bind(key)
        .bind(doc)
        .bind(enabled)
        .bind(project_key(doc))
        .execute(db)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    /// Set `enabled` (column and document); `false` when unknown.
    pub async fn set_enabled(
        db: &StorePool,
        kind: PolicyKind,
        key: &str,
        enabled: bool,
    ) -> Result<bool, ArtifactoryError> {
        let r = arsenal_store::query(
            "UPDATE compat_cu_policies SET enabled = $3, \
             document = jsonb_set(document, '{enabled}', to_jsonb($3::boolean)), updated_at = now() \
             WHERE policy_key = $1 AND item_type = $2",
        )
        .bind(key)
        .bind(kind.item_type())
        .bind(enabled)
        .execute(db)
        .await
        .map_err(db_err)?;
        Ok(r.rows_affected() == 1)
    }

    /// Disable every policy of `kind`.
    pub async fn disable_all(db: &StorePool, kind: PolicyKind) -> Result<u64, ArtifactoryError> {
        let r = arsenal_store::query(
            "UPDATE compat_cu_policies SET enabled = false, \
             document = jsonb_set(document, '{enabled}', 'false'::jsonb), updated_at = now() \
             WHERE item_type = $1 AND enabled",
        )
        .bind(kind.item_type())
        .execute(db)
        .await
        .map_err(db_err)?;
        Ok(r.rows_affected())
    }

    pub async fn delete(
        db: &StorePool,
        kind: PolicyKind,
        key: &str,
    ) -> Result<bool, ArtifactoryError> {
        let r = arsenal_store::query(
            "DELETE FROM compat_cu_policies WHERE policy_key = $1 AND item_type = $2",
        )
        .bind(key)
        .bind(kind.item_type())
        .execute(db)
        .await
        .map_err(db_err)?;
        Ok(r.rows_affected() == 1)
    }

    /// Whether a run of the policy is still in progress.
    pub async fn is_running(db: &StorePool, key: &str) -> Result<bool, ArtifactoryError> {
        arsenal_store::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM compat_cu_runs \
             WHERE policy_key = $1 AND status = 'RUNNING')",
        )
        .bind(key)
        .fetch_one(db)
        .await
        .map_err(db_err)
    }
}

/// The CRUD routes for every kind under `$CU` and packages under `$CUI`.
pub fn routes() -> Router<SharedState> {
    let roots = [
        (CU, "packages"),
        (CU, "builds"),
        (CU, "bundles"),
        (CUI, "packages"),
    ];
    let force = format!("{CU}/packages/policies/forceDisableAll");
    roots.iter().fold(
        Router::new().route(&force, put(force_disable_all)),
        |r, (root, seg)| {
            let base = format!("{root}/{seg}/policies");
            r.route(&base, get(list))
                .route(
                    &format!("{base}/{{key}}"),
                    get(read).post(create).put(replace).delete(remove),
                )
                .route(&format!("{base}/{{key}}/enablement"), post(enablement))
                .route(&format!("{base}/{{key}}/run"), put(super::run::trigger))
        },
    )
}

fn parse_body(body: &[u8]) -> Result<Value, ArtifactoryError> {
    serde_json::from_slice(body).map_err(|_| {
        ArtifactoryError::bad_request(
            "An error has occurred while attempting to parse the sent JSON",
        )
    })
}

async fn list(
    State(state): State<SharedState>,
    uri: OriginalUri,
    CompatAdmin(_): CompatAdmin,
) -> Answer {
    let kind = kind_of(&uri)?;
    Ok(Json(store::list(&state.db, kind).await?).into_response())
}

async fn read(
    State(state): State<SharedState>,
    uri: OriginalUri,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> Answer {
    let kind = kind_of(&uri)?;
    let (doc, _) = store::get(&state.db, kind, &key)
        .await?
        .ok_or_else(|| not_found(&key))?;
    Ok(Json(doc).into_response())
}

async fn create(
    State(state): State<SharedState>,
    uri: OriginalUri,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
    body: axum::body::Bytes,
) -> Answer {
    let kind = kind_of(&uri)?;
    let raw = parse_body(&body)?;
    let known = store::known(&state.db, kind, &raw).await?;
    validate(kind, Mode::Create, &key, &raw, &known).map_err(refusal)?;
    let doc = with_defaults(kind, raw);
    if !store::insert(&state.db, kind, &key, &doc).await? {
        return Err(ArtifactoryError::new(
            StatusCode::CONFLICT,
            format!("Policy '{key}' already exists"),
        ));
    }
    Ok((StatusCode::CREATED, Json(doc)).into_response())
}

async fn replace(
    State(state): State<SharedState>,
    uri: OriginalUri,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
    body: axum::body::Bytes,
) -> Answer {
    let kind = kind_of(&uri)?;
    let (_, stored_enabled) = store::get(&state.db, kind, &key)
        .await?
        .ok_or_else(|| not_found(&key))?;
    let raw = parse_body(&body)?;
    let known = store::known(&state.db, kind, &raw).await?;
    validate(kind, Mode::Update, &key, &raw, &known).map_err(refusal)?;
    let raw = merge_enabled(raw, stored_enabled).map_err(refusal)?;
    if store::is_running(&state.db, &key).await? {
        return Err(running(&key));
    }
    let doc = with_defaults(kind, raw);
    store::update(&state.db, &key, &doc).await?;
    Ok(Json(doc).into_response())
}

async fn enablement(
    State(state): State<SharedState>,
    uri: OriginalUri,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
    body: axum::body::Bytes,
) -> Answer {
    let kind = kind_of(&uri)?;
    let enabled = parse_body(&body)?
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| ArtifactoryError::bad_request("enabled is mandatory"))?;
    if !store::set_enabled(&state.db, kind, &key, enabled).await? {
        return Err(not_found(&key));
    }
    Ok(StatusCode::OK.into_response())
}

async fn remove(
    State(state): State<SharedState>,
    uri: OriginalUri,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> Answer {
    let kind = kind_of(&uri)?;
    if store::get(&state.db, kind, &key).await?.is_none() {
        return Err(not_found(&key));
    }
    if store::is_running(&state.db, &key).await? {
        return Err(running(&key));
    }
    if !store::delete(&state.db, kind, &key).await? {
        return Err(not_found(&key));
    }
    Ok(Json(deleted_info(kind, &key)).into_response())
}

/// `PUT $CU/packages/policies/forceDisableAll` (task 8.5,
/// REQ-AF-CLEANUP-023): disables every package policy and answers `200`
/// with an empty body.
async fn force_disable_all(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> Answer {
    store::disable_all(&state.db, PolicyKind::Package).await?;
    Ok(StatusCode::OK.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_path() {
        let k = |p: &str| kind_of_path(p);
        assert_eq!(
            k(&format!("{CU}/packages/policies")),
            Some(PolicyKind::Package)
        );
        assert_eq!(
            k(&format!("{CU}/builds/policies/x")),
            Some(PolicyKind::Build)
        );
        assert_eq!(
            k(&format!("{CU}/bundles/policies/x/run")),
            Some(PolicyKind::ReleaseBundle)
        );
        assert_eq!(
            k(&format!("{CUI}/packages/policies/x")),
            Some(PolicyKind::Package)
        );
        assert_eq!(k(&format!("{CU}/packages/supportedPackages")), None);
        assert_eq!(k(&format!("{CU}/policies/runs/view")), None);
        assert_eq!(k("/artifactory/api/other/packages/policies"), None);
    }

    #[test]
    fn delete_info_names_the_kind() {
        assert_eq!(
            deleted_info(PolicyKind::Package, "k")["info"],
            "Package Cleanup Policy k was deleted successfully."
        );
        assert_eq!(
            deleted_info(PolicyKind::ReleaseBundle, "b")["info"],
            "Release Bundle Cleanup Policy b was deleted successfully."
        );
        assert_eq!(noun(PolicyKind::Build), "Build");
    }

    #[test]
    fn not_found_message() {
        let e = not_found("p");
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(
            e.body()["errors"][0]["message"],
            "Policy 'p' does not exist"
        );
        assert_eq!(running("p").status, StatusCode::BAD_REQUEST);
        assert_eq!(
            refusal((StatusCode::BAD_REQUEST, "m".into())).messages,
            ["m"]
        );
    }

    #[test]
    fn update_keeps_or_refuses_enabled() {
        let d = merge_enabled(json!({"key":"k"}), true).unwrap();
        assert_eq!(d["enabled"], true);
        let d = merge_enabled(json!({"key":"k","enabled":null}), false).unwrap();
        assert_eq!(d["enabled"], false);
        assert!(merge_enabled(json!({"enabled":true}), true).is_ok());
        let e = merge_enabled(json!({"enabled":false}), true).unwrap_err();
        assert_eq!(e.0, StatusCode::BAD_REQUEST);
        assert_eq!(merge_enabled(json!([1]), true).unwrap(), json!([1]));
    }

    #[test]
    fn package_hosts_and_projects() {
        assert!(hosts_packages(RepositoryType::Local));
        assert!(hosts_packages(RepositoryType::Staging));
        assert!(!hosts_packages(RepositoryType::Remote));
        assert!(!hosts_packages(RepositoryType::Virtual));
        assert_eq!(project_key(&json!({"projectKey":"p"})), Some("p".into()));
        assert_eq!(project_key(&json!({"projectKey":""})), None);
        assert_eq!(project_key(&json!({})), None);
    }

    #[test]
    fn body_must_be_json() {
        assert!(parse_body(b"{}").is_ok());
        let e = parse_body(b"nope").unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn routes_build() {
        let _ = routes();
    }
}
