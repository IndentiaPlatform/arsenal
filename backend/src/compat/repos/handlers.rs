//! HTTP handlers of the repository configuration API.

use std::collections::HashMap;

use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::handlers::repositories as native;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::error::AppError;
use crate::models::repository::Repository;
use crate::services::repository_service::RepositoryService;

use super::model::{self, PackageType, RClass, RepoView, REDACTED_PASSWORD};
use super::{cache_policy, config_extra, pkg_extra, store};
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::federation::members as federation;
use crate::compat::self_upstream;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Upper bound of the repositories one list or configurations call reads.
const LIST_CAP: i64 = 100_000;

fn bad_request(message: impl Into<String>) -> ArtifactoryError {
    ArtifactoryError::bad_request(message)
}

fn not_found(key: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("Repository {key} does not exist"))
}

fn text_ok(message: String) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"))],
        message,
    )
        .into_response()
}

/// The JSON object of a create/update body: `415` for a non-JSON content
/// type, `400` for a body that is not a JSON object (REQ-REPOS-006).
fn parse_body(headers: &HeaderMap, body: &[u8]) -> ApiResult<Map<String, Value>> {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    if !model::is_json_content_type(ct) {
        return Err(ArtifactoryError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            format!("Unsupported media type '{}'", ct.unwrap_or_default()),
        ));
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(bad_request(
            "The repository configuration must be a JSON object",
        )),
        Err(e) => Err(bad_request(format!("Malformed JSON: {e}"))),
    }
}

/// A body `key`, when present, must equal the path key (REQ-REPOS-004/013).
fn check_body_key(body: &Map<String, Value>, key: &str) -> ApiResult<()> {
    match body.get("key") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(k)) if k == key => Ok(()),
        Some(_) => Err(bad_request(format!(
            "Repository key in the request body does not match the path key '{key}'"
        ))),
    }
}

fn body_str<'a>(body: &'a Map<String, Value>, field: &str) -> ApiResult<Option<&'a str>> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(bad_request(format!(
            "Invalid value for '{field}': expected a string"
        ))),
    }
}

/// The `packageType` of a create body. An unknown name falls back to `generic`, as the
/// original does for the Java client's arbitrary types (REQ-INTEGRATIONS-033, REQ-REPOS-051);
/// a non-string value is still a `400`.
fn parse_package_type(body: &Map<String, Value>) -> ApiResult<Option<PackageType>> {
    Ok(body_str(body, "packageType")?.map(|p| {
        PackageType::parse(p)
            .unwrap_or_else(|| PackageType::parse("generic").expect("generic is a package type"))
    }))
}

pub(crate) fn artifactory_base(headers: &HeaderMap, uri: &axum::http::Uri) -> String {
    format!(
        "{}/artifactory",
        crate::api::extractors::request_base_url_from_request(headers, Some(uri))
            .trim_end_matches('/')
    )
}

async fn get_repo(service: &RepositoryService, key: &str) -> ApiResult<Option<Repository>> {
    match service.get_by_key(key).await {
        Ok(r) => Ok(Some(r)),
        Err(AppError::NotFound(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

async fn view_of(state: &SharedState, repo: Repository) -> ApiResult<RepoView> {
    let mut views = store::load_views(&state.db, std::slice::from_ref(&repo)).await?;
    views
        .pop()
        .ok_or_else(|| ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "view"))
}

/// Resolve the `repositories` of a virtual (REQ-REPOS-010): every member must
/// exist and suit the virtual's package type; no member may close a cycle.
async fn resolve_members(
    service: &RepositoryService,
    pkg: &PackageType,
    self_key: &str,
    self_id: Option<Uuid>,
    value: &Value,
) -> ApiResult<Vec<Repository>> {
    let keys: Vec<&str> = match value {
        Value::Null => vec![],
        Value::Array(items) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .ok_or_else(|| bad_request("'repositories' must be a list of repository keys"))
            })
            .collect::<ApiResult<_>>()?,
        _ => {
            return Err(bad_request(
                "'repositories' must be a list of repository keys",
            ))
        }
    };
    let mut members: Vec<Repository> = Vec::with_capacity(keys.len());
    for key in keys {
        if key == self_key {
            return Err(bad_request(format!(
                "Virtual repository {self_key} cannot include itself"
            )));
        }
        if members.iter().any(|m| m.key == key) {
            continue;
        }
        let member = get_repo(service, key)
            .await?
            .ok_or_else(|| bad_request(format!("Repository {key} does not exist")))?;
        if !pkg.accepts_member(&member.format) {
            return Err(bad_request(format!(
                "Repository {key} has a package type that does not match the virtual repository's type '{}'",
                pkg.name
            )));
        }
        if let Some(id) = self_id {
            if service.would_create_cycle(id, member.id).await? {
                return Err(bad_request(format!(
                    "Adding repository {key} would create a cycle of virtual repositories"
                )));
            }
        }
        members.push(member);
    }
    Ok(members)
}

/// The stored `defaultDeploymentRepo` of a virtual: the canonical key of a
/// hosted repository, otherwise cleared (DEEP-REPO-070).
async fn resolve_deploy_target(
    service: &RepositoryService,
    config: &mut Map<String, Value>,
) -> ApiResult<()> {
    let target = config
        .get("defaultDeploymentRepo")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let resolved = match target {
        Some(key) => get_repo(service, &key)
            .await?
            .filter(|r| r.repo_type.is_hosted())
            .map(|r| r.key),
        None => None,
    };
    match resolved {
        Some(key) => config.insert("defaultDeploymentRepo".into(), json!(key)),
        None => config.remove("defaultDeploymentRepo"),
    };
    Ok(())
}

async fn set_members(
    service: &RepositoryService,
    virtual_id: Uuid,
    members: &[Repository],
) -> ApiResult<()> {
    let desired: Vec<(Uuid, i32)> = members
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id, i32::try_from(i).unwrap_or(i32::MAX)))
        .collect();
    service.set_virtual_members(virtual_id, &desired).await?;
    Ok(())
}

/// What a create/update body asks of the upstream credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialChange {
    Keep,
    Remove,
    Set { username: String, password: String },
}

/// Decide the credential change of a remote write. The redacted placeholder a
/// config read returns means "keep"; an empty password with an empty username
/// removes the credentials.
pub fn credential_change(
    username: Option<&str>,
    password: Option<&str>,
    stored_username: Option<&str>,
) -> CredentialChange {
    match password {
        None | Some(REDACTED_PASSWORD) => CredentialChange::Keep,
        Some("") => match username {
            Some("") => CredentialChange::Remove,
            _ => CredentialChange::Keep,
        },
        Some(p) => match username.or(stored_username).filter(|u| !u.is_empty()) {
            Some(u) => CredentialChange::Set {
                username: u.to_string(),
                password: p.to_string(),
            },
            None => CredentialChange::Keep,
        },
    }
}

/// `PUT /artifactory/api/repositories/<key>`: create (DEEP-REPO-014).
pub async fn create(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(key): Path<String>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let mut body = parse_body(&headers, &body)?;
    check_body_key(&body, &key)?;
    // The class as sent: access's federation module rewrites a federated
    // create to `local` before the class is parsed (plan 11.1).
    let wire_rclass = body_str(&body, "rclass")?.unwrap_or_default().to_string();
    let is_federated = federation::is_rclass(&wire_rclass);
    let fed_members = federation::normalize_create(&mut body).map_err(bad_request)?;
    let rclass = match body_str(&body, "rclass")? {
        None => return Err(bad_request("Missing repository type (rclass)")),
        Some(c) if federation::is_rclass(c) => federation::storage_class(),
        Some(c) => RClass::parse(c)
            .ok_or_else(|| bad_request(format!("Unsupported repository type '{c}'")))?,
    };
    crate::compat::scan::index::normalize(rclass, &mut body); // H4 (wave scan)
    let pkg = parse_package_type(&body)?
        .unwrap_or_else(|| PackageType::parse("generic").expect("generic is a package type"));
    crate::compat::later::repo_rules::check(&state, &key, rclass, &pkg, &body, None, false).await?; // H6
    model::validate_key(&key, rclass, &pkg).map_err(bad_request)?;
    pkg_extra::check_create(&key, &wire_rclass, &pkg)?;
    // The formats wave's class matrix and field validation see the wire
    // class: a federated create is stored as local (federation::members) but is
    // refused or accepted as federated (CLOUD-001, OS-001).
    let wire_class = if is_federated {
        RClass::Federated
    } else {
        rclass
    };
    crate::compat::formats::types::check(&state, &key, wire_class, &pkg, &body, None).await?;
    let url = body_str(&body, "url")?;
    if rclass == RClass::Remote {
        let url = url.ok_or_else(|| bad_request("A remote repository requires a 'url'"))?;
        model::validate_url(url).map_err(bad_request)?;
    }
    let mut config = Map::new();
    model::apply_fields(&mut config, &body, rclass, &pkg).map_err(bad_request)?;
    config_extra::check_create(&config, &pkg).map_err(bad_request)?;
    crate::compat::later::repo_rules::apply(&mut config, &Map::new(), &body, rclass, &pkg); // H6
    crate::compat::later::repo_rules::certificate(&state.db, &mut config, &body, rclass).await?; // H6b
    model::set_create_defaults(&mut config, rclass, &pkg);
    if fed_members.is_some() {
        // Same-host refusal and no `disableProxy`; the member list itself is
        // stored below (REQ-AF-REPOS-002/046).
        let own = self_upstream::own_bases(&headers, &uri, &state.config.bind_address);
        federation::check_create(&mut config, &body, &key, &own).map_err(bad_request)?;
    }
    if let Some(existing) = store::existing_key_ci(&state.db, &key).await? {
        return Err(bad_request(format!("Repository {existing} already exists")));
    }
    if let Some(members) = fed_members {
        // Plan 11.1: every member is checked before anything is stored; the
        // list always holds the self member.
        let base = artifactory_base(&headers, &uri);
        let members = federation::with_self(members, &base, &key);
        federation::validate(&members, &base, &key, true).await?;
        config.insert(
            federation::MEMBERS_FIELD.into(),
            federation::to_value(&members),
        );
    }
    let project = crate::compat::access::project_repos::project_of_body(&state.db, &body).await?;
    let service = state.create_repository_service();
    let members = match (rclass, body.get("repositories")) {
        (RClass::Virtual, Some(v)) => resolve_members(&service, &pkg, &key, None, v).await?,
        _ => vec![],
    };
    if rclass == RClass::Virtual {
        resolve_deploy_target(&service, &mut config).await?;
        config_extra::check_external_remote(&service, &config).await?;
    }

    let username = body_str(&body, "username")?;
    let mut payload = json!({
        "key": key,
        "name": key,
        "description": body_str(&body, "description")?,
        "format": pkg_extra::native_format(&pkg, rclass.as_str()).as_key(),
        "repo_type": rclass.repo_type().as_str(),
    });
    if rclass == RClass::Remote {
        let declared = url.unwrap_or_default();
        let own = self_upstream::own_bases(&headers, &uri, &state.config.bind_address);
        let fetched = model::fetch_upstream(&pkg, declared, &config);
        let upstream = self_upstream::route(&mut config, &own, declared, fetched);
        if upstream != declared {
            config.insert(store::URL_FIELD.into(), json!(declared));
        }
        payload["upstream_url"] = json!(upstream);
        let realms = model::trusted_token_realms(&pkg, &upstream);
        if !realms.is_empty() {
            payload["oci_trusted_bearer_realms"] = json!(realms);
        }
        let credentials = credential_change(username, body_str(&body, "password")?, None);
        pkg_extra::gate_content_sync(
            &mut config,
            &body,
            matches!(credentials, CredentialChange::Set { .. }),
        );
        if let CredentialChange::Set { username, password } = credentials {
            payload["upstream_auth_type"] = json!("basic");
            payload["upstream_username"] = json!(username);
            payload["upstream_password"] = json!(password);
        }
        if let Some(u) = username.filter(|u| !u.is_empty()) {
            config.insert(store::USERNAME_FIELD.into(), json!(u));
        }
    }
    let payload = serde_json::to_vec(&payload).map_err(|e| bad_request(e.to_string()))?;
    native::create_repository(
        State(state.clone()),
        Extension(Some(auth)),
        Bytes::from(payload),
    )
    .await
    .map_err(conflict_is_bad_request)?;

    let repo = service.get_by_key(&key).await?;
    if !members.is_empty() {
        set_members(&service, repo.id, &members).await?;
    }
    store::save(&state.db, repo.id, rclass, &pkg, &config).await?;
    crate::compat::scan::index::on_repo_saved(&state, repo.id, rclass, None, &config).await?; // H3 (wave scan)
                                                                                              // H7: primaryKeyPairRef becomes the native metadata key (formats finding 4).
    crate::compat::formats::keypairs::sync_repo(&state, repo.id, None, &config).await?;
    crate::compat::access::project_repos::assign_on_create(&state, repo.id, &key, project).await?;
    cache_policy::apply(
        &state,
        repo.id,
        rclass,
        &config,
        &model::defaults(rclass, &pkg),
        cache_policy::Touched::All,
    )
    .await?;
    // REQ-SECURITY-033: `ANY`/`ANY LOCAL`/`ANY REMOTE` targets cover the new
    // repository too.
    crate::compat::security::permissions::sync_grants(&state).await?;
    crate::compat::formats::smart::apply_origin_absence(
        &state,
        repo.id,
        rclass.as_str(),
        config.get(crate::compat::formats::smart::FIELD),
    )
    .await
    .map_err(|e| crate::error::AppError::Database(e.to_string()))?;
    crate::compat::formats::lifecycle::on_created(&state, &key, rclass.as_str(), pkg.name).await;
    Ok(text_ok(format!("Successfully created repository '{key}'")))
}

/// A create that lost a race on its key answers like any duplicate create
/// (REQ-REPOS-005): `400`, not the fork's `409`.
fn conflict_is_bad_request(e: AppError) -> ArtifactoryError {
    match e {
        AppError::Conflict(m) => bad_request(m),
        other => other.into(),
    }
}

/// `POST /artifactory/api/repositories/<key>`: partial update
/// (REQ-REPOS-012..015).
pub async fn update(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(key): Path<String>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let mut body = parse_body(&headers, &body)?;
    let service = state.create_repository_service();
    let repo = get_repo(&service, &key)
        .await?
        .ok_or_else(|| not_found(&key))?;
    let view = view_of(&state, repo.clone()).await?;
    check_body_key(&body, &key)?;
    let fed_members = federation::normalize_update(&mut body, &view.config).map_err(bad_request)?;
    if let Some(c) = body_str(&body, "rclass")? {
        if !federation::update_rclass_ok(&view, c) {
            return Err(bad_request(
                "The repository type (rclass) cannot be changed",
            ));
        }
    }
    if let Some(p) = body_str(&body, "packageType")? {
        if !p.eq_ignore_ascii_case(view.package_type.name) {
            return Err(bad_request(
                "The package type of a repository cannot be changed",
            ));
        }
    }
    let rclass = view.rclass;
    let pkg = view.package_type.clone();
    crate::compat::scan::index::normalize(rclass, &mut body); // H4 (wave scan)
    crate::compat::later::repo_rules::check(
        &state,
        &key,
        rclass,
        &pkg,
        &body,
        Some(&view.config),
        view.has_password,
    )
    .await?; // H6
    crate::compat::formats::types::check(&state, &key, rclass, &pkg, &body, Some(&view.config))
        .await?;
    let mut config = view.config.clone();
    // Attribute mode (REQ-AF-REPOS-046): any accepted update makes the
    // repository a plain local one.
    federation::drop_members(&mut config);
    if let Some(u) = view.username.as_deref() {
        config.insert(store::USERNAME_FIELD.into(), json!(u));
    }
    let before = config.clone();
    model::apply_fields(&mut config, &body, rclass, &pkg).map_err(bad_request)?;
    // An update naming `members` still has them checked: a refused list is
    // `400` and leaves the repository as it was (plan 11.1,
    // REQ-FEDERATION-003). An accepted list of enabled members without a
    // `mode` (the Terraform provider's update, REQ-TF-104) is stored again;
    // any other accepted update stays dropped above (attribute mode,
    // REQ-AF-REPOS-046).
    if let Some(members) = fed_members {
        let base = artifactory_base(&headers, &uri);
        let keep = federation::keeps_federation(&body, &members);
        let members = federation::with_self(members, &base, &key);
        federation::validate(&members, &base, &key, false).await?;
        if keep {
            config.insert(
                federation::MEMBERS_FIELD.into(),
                federation::to_value(&members),
            );
        }
    }
    crate::compat::later::repo_rules::apply(&mut config, &before, &body, rclass, &pkg); // H6
    crate::compat::later::repo_rules::certificate(&state.db, &mut config, &body, rclass).await?; // H6b

    let mut patch = Map::new();
    if body.contains_key("description") {
        patch.insert(
            "description".into(),
            json!(body_str(&body, "description")?.unwrap_or_default()),
        );
    }
    let mut credentials = CredentialChange::Keep;
    if rclass == RClass::Remote {
        let declared = match body_str(&body, "url")? {
            Some(url) => {
                model::validate_url(url).map_err(bad_request)?;
                Some(url.to_string())
            }
            None => view.url.clone(),
        };
        if let Some(declared) = declared {
            let own = self_upstream::own_bases(&headers, &uri, &state.config.bind_address);
            let fetched = model::fetch_upstream(&pkg, &declared, &config);
            let upstream = self_upstream::route(&mut config, &own, &declared, fetched);
            if upstream == declared {
                config.remove(store::URL_FIELD);
            } else {
                config.insert(store::URL_FIELD.into(), json!(declared));
            }
            if repo.upstream_url.as_deref() != Some(upstream.as_str()) {
                patch.insert("upstream_url".into(), json!(upstream));
                let realms = model::trusted_token_realms(&pkg, &upstream);
                if !realms.is_empty() {
                    patch.insert("oci_trusted_bearer_realms".into(), json!(realms));
                }
            }
        }
        let username = body_str(&body, "username")?;
        credentials = credential_change(
            username,
            body_str(&body, "password")?,
            view.username.as_deref(),
        );
        let has_credentials = match &credentials {
            CredentialChange::Keep => view.has_password,
            CredentialChange::Remove => false,
            CredentialChange::Set { .. } => true,
        };
        pkg_extra::gate_content_sync(&mut config, &body, has_credentials);
        match username {
            Some("") => {
                config.remove(store::USERNAME_FIELD);
            }
            Some(u) => {
                config.insert(store::USERNAME_FIELD.into(), json!(u));
            }
            None => {}
        }
    }
    let members = match (rclass, body.get("repositories")) {
        (RClass::Virtual, Some(v)) => {
            Some(resolve_members(&service, &pkg, &key, Some(repo.id), v).await?)
        }
        _ => None,
    };
    if rclass == RClass::Virtual {
        resolve_deploy_target(&service, &mut config).await?;
        config_extra::check_external_remote(&service, &config).await?;
    }

    let ext = Extension(Some(auth));
    if !patch.is_empty() {
        let req: native::UpdateRepositoryRequest =
            serde_json::from_value(Value::Object(patch)).map_err(|e| bad_request(e.to_string()))?;
        native::update_repository(
            State(state.clone()),
            ext.clone(),
            Path(key.clone()),
            crate::api::extractors::Json(req),
        )
        .await?;
    }
    let auth_body = match &credentials {
        CredentialChange::Keep => None,
        CredentialChange::Remove => Some(json!({"auth_type": "none"})),
        CredentialChange::Set { username, password } => Some(json!({
            "auth_type": "basic", "username": username, "password": password
        })),
    };
    let auth_body = auth_body
        .or_else(|| crate::compat::later::repo_rules::offline_token(rclass, &pkg, &body, &config)); // H18
    if let Some(auth_body) = auth_body {
        let req: native::UpstreamAuthRequest =
            serde_json::from_value(auth_body).map_err(|e| bad_request(e.to_string()))?;
        native::set_upstream_auth(
            State(state.clone()),
            ext,
            Path(key.clone()),
            crate::api::extractors::Json(req),
        )
        .await?;
    }
    if let Some(members) = members {
        set_members(&service, repo.id, &members).await?;
    }
    // R19: a partial update writes only what its body names. A native
    // repository gets a compat row only for a compat-only field, and its
    // native TTLs and upstream mode change only when the body sets them.
    if store::update_needs_row(store::has_row(&state.db, repo.id).await?, &before, &config) {
        store::save(&state.db, repo.id, rclass, &pkg, &config).await?;
        // New environments change which Access project roles reach the
        // repository (review M4).
        if before.get("environments") != config.get("environments") {
            crate::compat::access::project_repos::resync(&state, [repo.project_id]).await?;
        }
    }
    crate::compat::scan::index::on_repo_saved(&state, repo.id, rclass, Some(&before), &config)
        .await?; // H3 (wave scan)
                 // H7: a changed primaryKeyPairRef moves the native metadata key (formats finding 4).
    crate::compat::formats::keypairs::sync_repo(&state, repo.id, Some(&before), &config).await?;
    cache_policy::apply(
        &state,
        repo.id,
        rclass,
        &config,
        &model::defaults(rclass, &pkg),
        cache_policy::Touched::Body(&body),
    )
    .await?;
    crate::compat::formats::smart::apply_origin_absence(
        &state,
        repo.id,
        rclass.as_str(),
        body.get(crate::compat::formats::smart::FIELD),
    )
    .await
    .map_err(|e| crate::error::AppError::Database(e.to_string()))?;
    crate::compat::formats::hooks::invalidate(&key).await; // H7: config reaches the format hooks at once
    Ok(text_ok(format!("Repository '{key}' update successful")))
}

fn delete_report(key: &str, status: StatusCode, message: &str, count: i64) -> Response {
    (
        status,
        Json(json!({
            "repoKey": key,
            "statusMsg": message,
            "deletedArtifactsCount": count,
            "success": status.is_success(),
        })),
    )
        .into_response()
}

/// `DELETE /artifactory/api/repositories/<key>` (REQ-REPOS-016..018). The
/// fork's asynchronous delete job removes the content; the key is free and
/// unreachable as soon as it is queued.
pub async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(key): Path<String>,
) -> ApiResult<Response> {
    let service = state.create_repository_service();
    let Some(repo) = get_repo(&service, &key).await? else {
        return Ok(delete_report(
            &key,
            StatusCode::NOT_FOUND,
            &format!("Repository {key} does not exist"),
            0,
        ));
    };
    let count = store::artifact_count(&state.db, repo.id).await?;
    // R28: the memberships go only once the native delete was accepted, so
    // a refused delete leaves the repository in every virtual it was in.
    native::delete_repository(
        State(state.clone()),
        Extension(Some(auth)),
        Path(key.clone()),
    )
    .await?;
    store::remove_from_virtuals(&state.db, repo.id).await?;
    crate::compat::security::permissions::invalidate_path_scoped();
    Ok(delete_report(
        &key,
        StatusCode::OK,
        &format!("Repository '{key}' and all its content have been removed successfully."),
        count,
    ))
}

/// `GET /artifactory/api/repositories/<key>`. A non-admin sees only
/// repositories it may read; any other key is "not found".
pub async fn get_one(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    let service = state.create_repository_service();
    let missing = crate::compat::later::repo_rules::missing_repo; // H27 (wave rest): 400 as the original
    let repo = get_repo(&service, &key)
        .await?
        .ok_or_else(|| missing(&key))?;
    if !crate::compat::auth::may_access_repo(&state, &user, repo.id, "read").await? {
        return Err(missing(&key));
    }
    let side = crate::compat::nexus::repos::store::load(&state.db, repo.id)
        .await
        .map_err(AppError::from)?;
    let routing = if crate::services::repository_service::format_handler_key(&repo.format) == "oci"
    {
        Some(
            super::docker_routing::load(&state.db, repo.id)
                .await
                .map_err(AppError::from)?,
        )
    } else {
        None
    };
    let docker_stats =
        if crate::services::repository_service::format_handler_key(&repo.format) == "oci" {
            crate::compat::oci_storage::counts(&state, repo.id).await
        } else {
            None
        };
    let mut view = view_of(&state, repo).await?;
    if !crate::compat::auth::is_unscoped_admin(&user) {
        let readable = readable_member_keys(&state, &service, &user, &view.members).await?;
        view.confine_to_reader(|k| readable.contains(k));
    }
    let mut body = view.render();
    let host = std::env::var(DOCKER_CONNECTOR_HOST_ENV).ok();
    if let Some(obj) = body.as_object_mut() {
        if let Some(route) = routing {
            let path_enabled = route.use_path
                || side.as_ref().is_none_or(|s| {
                    s.document
                        .pointer("/docker/pathEnabled")
                        .and_then(Value::as_bool)
                        == Some(true)
                });
            obj.insert("dockerPathEnabled".into(), json!(path_enabled));
            if crate::compat::auth::is_unscoped_admin(&user) {
                obj.insert("dockerRouting".into(), json!(route));
            }
            if let Some(mut connector) = side.and_then(|s| {
                docker_connector(
                    &s.document,
                    route.connector_host.as_deref().or(host.as_deref()),
                )
            }) {
                connector["pathEnabled"] = json!(path_enabled);
                obj.insert("dockerConnector".into(), connector);
            }
        }
        if let Some((images, tags)) = docker_stats {
            obj.insert(
                "dockerStats".into(),
                json!({ "images": images, "tags": tags }),
            );
        }
    }
    Ok(Json(body))
}

/// The host (name or address, without port) docker clients reach the
/// per-repository connector ports on, when it differs from the host the UI
/// is served from (a reverse proxy that only forwards 443, for example).
pub const DOCKER_CONNECTOR_HOST_ENV: &str = "DOCKER_CONNECTOR_HOST";

/// Arsenal extension of the repository document: the connector a docker
/// repository with its own `docker.httpPort` is served on, so a client
/// setup names `<host>:<port>/<image>` instead of a repository path the
/// main port does not serve for it. `host` is [`DOCKER_CONNECTOR_HOST_ENV`]
/// when set; without it the UI uses its own host name.
fn docker_connector(document: &Value, host: Option<&str>) -> Option<Value> {
    let port = crate::compat::nexus::docker::connectors::http_port(document)?;
    let path_enabled = document
        .pointer("/docker/pathEnabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let host = host.map(str::trim).filter(|h| !h.is_empty());
    Some(json!({ "port": port, "host": host, "pathEnabled": path_enabled }))
}

/// R28: the members of a virtual that `user` may read (a member that
/// vanished in between is simply left out).
async fn readable_member_keys(
    state: &SharedState,
    service: &RepositoryService,
    user: &AuthExtension,
    members: &[String],
) -> ApiResult<std::collections::HashSet<String>> {
    let mut readable = std::collections::HashSet::new();
    for key in members {
        let Some(member) = get_repo(service, key).await? else {
            continue;
        };
        if crate::compat::auth::may_access_repo(state, user, member.id, "read").await? {
            readable.insert(key.clone());
        }
    }
    Ok(readable)
}

pub(crate) async fn all_views(
    state: &SharedState,
    user: &AuthExtension,
) -> ApiResult<Vec<RepoView>> {
    let repos = crate::compat::auth::readable_repos(state, Some(user), LIST_CAP).await?;
    let repos: Vec<Repository> = repos
        .into_iter()
        .filter(|r| !r.key.starts_with('~'))
        .filter(|r| !crate::compat::system_repos::is_hidden(&r.key))
        .collect();
    Ok(store::load_views(&state.db, &repos).await?)
}

/// Filter list entries by `type` and `packageType` (REQ-REPOS-020).
pub fn filter_views(views: Vec<RepoView>, rtype: Option<&str>, pkg: Option<&str>) -> Vec<RepoView> {
    views
        .into_iter()
        .filter(|v| rtype.is_none_or(|t| v.rclass_name().eq_ignore_ascii_case(t)))
        // the display name too (`?packageType=YUM`, REQ-TF-101..103)
        .filter(|v| {
            pkg.is_none_or(|p| {
                v.package_type.name.eq_ignore_ascii_case(p)
                    || v.package_type.display.eq_ignore_ascii_case(p)
            })
        })
        .collect()
}

/// `GET /artifactory/api/repositories` (REQ-REPOS-019..021).
pub async fn list(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let page = model::parse_page(
        q.get("limit").map(String::as_str),
        q.get("offset").map(String::as_str),
    )
    .map_err(bad_request)?;
    let views = filter_views(
        all_views(&state, &user).await?,
        q.get("type").map(String::as_str),
        q.get("packageType").map(String::as_str),
    );
    let views = crate::compat::access::project_repos::filter_by_project(
        &state.db,
        views,
        q.get("project").map(String::as_str),
    )
    .await?;
    let base = artifactory_base(&headers, &uri);
    let total = views.len();
    let (offset, limit) = page.map_or((0, usize::MAX), |p| (p.offset, p.limit));
    let entries: Vec<Value> = views
        .iter()
        .skip(offset)
        .take(limit)
        .map(|v| v.list_entry(&base))
        .collect();
    let mut resp = Json(entries).into_response();
    if let Some(p) = page {
        let h = resp.headers_mut();
        for (name, value) in [
            ("x-total-count", total),
            ("x-result-offset", p.offset),
            ("x-result-limit", p.limit),
        ] {
            h.insert(name, HeaderValue::from(value));
        }
    }
    Ok(resp)
}

/// `GET /artifactory/api/repositories/configurations` (REQ-REPOS-022).
pub async fn configurations(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
) -> ApiResult<Json<Value>> {
    let mut groups: Map<String, Value> = Map::new();
    for c in [
        RClass::Local,
        RClass::Remote,
        RClass::Virtual,
        RClass::Federated,
    ] {
        groups.insert(c.list_type().into(), json!([]));
    }
    for view in all_views(&state, &auth).await? {
        if let Some(Value::Array(items)) = groups.get_mut(view.rclass.list_type()) {
            items.push(view.render());
        }
    }
    Ok(Json(Value::Object(groups)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_connector_names_the_port_and_the_configured_host() {
        let doc = json!({"docker": {"httpPort": 5000, "pathEnabled": false}});
        assert_eq!(
            docker_connector(&doc, None),
            Some(json!({"port": 5000, "host": null, "pathEnabled": false}))
        );
        assert_eq!(
            docker_connector(&doc, Some(" 10.0.0.5 ")),
            Some(json!({"port": 5000, "host": "10.0.0.5", "pathEnabled": false}))
        );
        assert_eq!(
            docker_connector(&doc, Some("")).unwrap()["host"],
            Value::Null
        );
        // No connector port: the repository is served on its path only.
        assert_eq!(
            docker_connector(&json!({"docker": {"pathEnabled": true}}), None),
            None
        );
        assert_eq!(docker_connector(&json!({}), None), None);
    }

    #[test]
    fn credential_changes() {
        use CredentialChange::*;
        assert_eq!(credential_change(Some("u"), None, None), Keep);
        assert_eq!(
            credential_change(Some("u"), Some(REDACTED_PASSWORD), None),
            Keep
        );
        assert_eq!(
            credential_change(Some("u"), Some("p"), None),
            Set {
                username: "u".into(),
                password: "p".into()
            }
        );
        assert_eq!(
            credential_change(None, Some("p"), Some("old")),
            Set {
                username: "old".into(),
                password: "p".into()
            }
        );
        assert_eq!(credential_change(None, Some("p"), None), Keep);
        assert_eq!(credential_change(Some(""), Some(""), Some("old")), Remove);
        assert_eq!(credential_change(None, Some(""), Some("old")), Keep);
    }

    #[test]
    fn body_parsing() {
        let mut h = HeaderMap::new();
        assert!(parse_body(&h, br#"{"a":1}"#).is_ok());
        assert_eq!(
            parse_body(&h, b"nope").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            parse_body(&h, b"[1]").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        assert_eq!(
            parse_body(&h, br#"{"a":1}"#).unwrap_err().status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
    }

    #[test]
    fn body_key_must_match_the_path() {
        let ok = serde_json::from_value::<Map<String, Value>>(json!({"key": "a"})).unwrap();
        assert!(check_body_key(&ok, "a").is_ok());
        assert!(check_body_key(&ok, "b").is_err());
        assert!(check_body_key(&Map::new(), "b").is_ok());
        let bad = serde_json::from_value::<Map<String, Value>>(json!({"key": 1})).unwrap();
        assert!(check_body_key(&bad, "b").is_err());
    }

    #[test]
    fn package_type_parsing() {
        let m = |v: Value| serde_json::from_value::<Map<String, Value>>(v).unwrap();
        assert_eq!(parse_package_type(&m(json!({}))).unwrap(), None);
        assert_eq!(
            parse_package_type(&m(json!({"packageType": "Npm"})))
                .unwrap()
                .unwrap()
                .name,
            "npm"
        );
        assert_eq!(
            parse_package_type(&m(json!({"packageType": "zzz"})))
                .unwrap()
                .unwrap()
                .name,
            "generic"
        );
        assert!(parse_package_type(&m(json!({"packageType": 3}))).is_err());
    }

    #[test]
    fn every_package_type_resolves_through_the_native_format_parser() {
        for name in [
            "generic", "maven", "npm", "pypi", "docker", "oci", "helmoci", "gems",
        ] {
            let p = PackageType::parse(name).unwrap();
            assert_eq!(
                crate::services::repository_service::parse_format_str(p.format.as_key()),
                Some(p.format.clone()),
                "{name}"
            );
        }
    }

    fn v(key: &str, rclass: RClass, pkg: &str) -> RepoView {
        RepoView {
            key: key.into(),
            rclass,
            package_type: PackageType::parse(pkg).unwrap(),
            description: None,
            url: None,
            username: None,
            has_password: false,
            members: vec![],
            config: Map::new(),
        }
    }

    #[test]
    fn list_filters() {
        let all = vec![
            v("a", RClass::Local, "generic"),
            v("b", RClass::Remote, "generic"),
            v("c", RClass::Remote, "npm"),
        ];
        let keys = |vs: Vec<RepoView>| vs.into_iter().map(|v| v.key).collect::<Vec<_>>();
        assert_eq!(keys(filter_views(all.clone(), None, None)), ["a", "b", "c"]);
        assert_eq!(keys(filter_views(all.clone(), Some("local"), None)), ["a"]);
        assert_eq!(
            keys(filter_views(all.clone(), Some("remote"), Some("Generic"))),
            ["b"]
        );
        assert!(filter_views(all, Some("nosuchtype"), None).is_empty());
    }

    #[test]
    fn delete_reports() {
        let r = delete_report("k", StatusCode::NOT_FOUND, "gone", 0);
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
}
