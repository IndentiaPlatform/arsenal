//! `/v1/repositories...` and `/v1/repositorySettings` over the native
//! repositories (N2.1).
//!
//! Create and delete go through the fork's own repository handlers (same
//! key, storage and upstream validation and the same async delete job as
//! the native API); only the Nexus-only fields land in the side row.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde_json::{json, Map, Value};

use crate::api::handlers::repositories as native;
use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusCaller, NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::base_url::NexusBaseUrl;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json as nexus_json;
use crate::compat::nexus::system::webhooks::{self, Action, RepoRef};
use crate::error::AppError;
use crate::models::repository::Repository;
use crate::services::repository_service::RepoVisibility;

use super::blobstores;
use super::cleanup;
use super::formats::{self, NexusFormat, NexusType};
use super::groups;
use super::model::{self, Source};
use super::native_sync;
use super::routing;
use super::store::{self, SideRow};
use super::validate::{self, Op};

/// Upper bound of the repositories one list call reads.
const LIST_CAP: i64 = 100_000;

/// The `Violations` prefix of the create/update models.
const CREATE_PREFIX: &str = "createRepository.arg0";

/// The message Nexus sends for a name clash.
pub const NAME_IN_USE: &str = "Name is already used, must be unique (ignoring case)";

fn db_err(e: arsenal_store::Error) -> NexusError {
    AppError::Database(e.to_string()).into()
}

/// A native repository with its Nexus view.
pub(crate) struct Resolved {
    pub(crate) repo: Repository,
    side: Option<SideRow>,
    pub(crate) format: String,
    pub(crate) kind: NexusType,
    /// The stored member order of a group (REQ-NEXUS-REPOS-021).
    members: Vec<String>,
}

impl Resolved {
    /// The member names of a group, in order (empty otherwise).
    pub(crate) fn members(&self) -> &[String] {
        &self.members
    }

    fn new(repo: Repository, side: Option<SideRow>) -> Self {
        let kind = side
            .as_ref()
            .and_then(|s| NexusType::parse(&s.nexus_type))
            .unwrap_or_else(|| NexusType::of(&repo.repo_type));
        let format = side
            .as_ref()
            .map(|s| s.nexus_format.clone())
            .unwrap_or_else(|| formats::of_native(&repo.format).to_string());
        Self {
            repo,
            side,
            format,
            kind,
            members: Vec::new(),
        }
    }

    fn document(&self) -> Map<String, Value> {
        let mut doc = self
            .side
            .as_ref()
            .map(SideRow::document)
            .unwrap_or_default();
        if self.kind == NexusType::Group {
            groups::with_members(&mut doc, &self.members);
        }
        doc
    }

    /// Nexus `online` (absent → online).
    pub(crate) fn online(&self) -> bool {
        self.document()
            .get("online")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    /// Nexus `<format>.v1Enabled`, the legacy registry v1 API (absent → off).
    pub(crate) fn docker_v1_enabled(&self) -> bool {
        let doc = self.document();
        ["docker", "oci"].iter().any(|b| {
            doc.get(*b)
                .and_then(|d| d.get("v1Enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
    }

    /// Nexus `docker.forceBasicAuth` (absent → `true`, the Nexus default).
    pub(crate) fn docker_force_basic_auth(&self) -> bool {
        self.document()
            .get("docker")
            .and_then(|d| d.get("forceBasicAuth"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    /// The stored `storage.<key>`, if any.
    fn storage_value(&self, key: &str) -> Option<Value> {
        self.document()
            .get("storage")
            .and_then(Value::as_object)
            .and_then(|s| s.get(key))
            .cloned()
    }

    /// Nexus `storage.writePolicy`, upper-case (absent → `ALLOW_ONCE`, the
    /// hosted default the reads report).
    pub(crate) fn write_policy(&self) -> String {
        self.storage_value("writePolicy")
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_ascii_uppercase)
            .unwrap_or_else(|| "ALLOW_ONCE".to_string())
    }

    /// Nexus `<raw|maven>.contentDisposition`, upper-case, for the formats
    /// that carry one (absent → raw `ATTACHMENT`, maven2 `INLINE`).
    pub(crate) fn content_disposition(&self) -> Option<String> {
        let (block, default) = match self.format.as_str() {
            "raw" => ("raw", "ATTACHMENT"),
            "maven2" => ("maven", "INLINE"),
            _ => return None,
        };
        Some(
            self.document()
                .get(block)
                .and_then(|b| b.get("contentDisposition"))
                .and_then(Value::as_str)
                .map(str::to_ascii_uppercase)
                .unwrap_or_else(|| default.to_string()),
        )
    }

    /// Nexus `maven.versionPolicy` and `maven.layoutPolicy`, upper-case
    /// (absent → `MIXED` / `PERMISSIVE`: a repository Nexus never configured
    /// is not restricted).
    pub(crate) fn maven_policies(&self) -> (String, String) {
        let doc = self.document();
        let get = |key: &str, default: &str| {
            doc.get("maven")
                .and_then(|m| m.get(key))
                .and_then(Value::as_str)
                .map(str::to_ascii_uppercase)
                .unwrap_or_else(|| default.to_string())
        };
        (
            get("versionPolicy", "MIXED"),
            get("layoutPolicy", "PERMISSIVE"),
        )
    }

    /// The blob store the repository is placed in (absent → `default`).
    pub(crate) fn blob_store(&self) -> &str {
        self.side
            .as_ref()
            .map(|s| s.blob_store.as_str())
            .unwrap_or(model::DEFAULT_BLOB_STORE)
    }

    /// The stored `<block>.<key>` string of the Nexus document, if any
    /// (`apt.distribution`, `aptSigning.keypair`, ...).
    /// The value of `key` in the format block `block`, as stored.
    pub(crate) fn block_value(&self, block: &str, key: &str) -> Option<Value> {
        self.document().get(block).and_then(|b| b.get(key)).cloned()
    }

    pub(crate) fn block_str(&self, block: &str, key: &str) -> Option<String> {
        self.document()
            .get(block)
            .and_then(|b| b.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// Nexus `storage.strictContentTypeValidation` (absent → true).
    pub(crate) fn strict_content_type(&self) -> bool {
        self.storage_value("strictContentTypeValidation")
            .as_ref()
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    fn render_with<T>(&self, base: &NexusBaseUrl, f: impl FnOnce(&Source<'_>) -> T) -> T {
        let doc = self.document();
        let blob = self.blob_store();
        let src = Source {
            name: &self.repo.key,
            url: base.repository(&self.repo.key),
            format: &self.format,
            kind: self.kind,
            online: doc.get("online").and_then(Value::as_bool).unwrap_or(true),
            blob_store: blob,
            remote_url: self.repo.upstream_url.as_deref(),
            document: &doc,
        };
        f(&src)
    }

    fn config(&self, base: &NexusBaseUrl) -> Value {
        self.render_with(base, model::render)
    }

    fn summary(&self, base: &NexusBaseUrl, size: Option<i64>) -> Value {
        self.render_with(base, |s| model::summary(s, size))
    }
}

pub(crate) async fn find(state: &SharedState, name: &str) -> NexusResult<Option<Resolved>> {
    let service = state.create_repository_service();
    let repo = match service.get_by_key(name).await {
        Ok(r) => r,
        Err(AppError::NotFound(_)) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let side = store::load(&state.db, repo.id).await.map_err(db_err)?;
    let mut r = Resolved::new(repo, side);
    if r.kind == NexusType::Group {
        r.members = groups::names(&state.db, Some(r.repo.id))
            .await
            .map_err(db_err)?
            .remove(&r.repo.id)
            .unwrap_or_default();
    }
    Ok(Some(r))
}

async fn all(state: &SharedState) -> NexusResult<Vec<Resolved>> {
    let service = state.create_repository_service();
    let (repos, _) = service
        .list(0, LIST_CAP, None, None, RepoVisibility::All, None, None)
        .await?;
    let mut sides = store::load_all(&state.db).await.map_err(db_err)?;
    let mut members = groups::names(&state.db, None).await.map_err(db_err)?;
    let mut out: Vec<Resolved> = repos
        .into_iter()
        .map(|r| {
            let side = sides.remove(&r.id);
            let mut r = Resolved::new(r, side);
            r.members = members.remove(&r.repo.id).unwrap_or_default();
            r
        })
        .collect();
    out.sort_by(|a, b| a.repo.key.cmp(&b.repo.key));
    Ok(out)
}

/// Every repository whose content `user` may browse or read
/// (`nexus:repository-view:<format>:<name>:browse|read`), by name: the
/// scope of the search API (N3.2).
pub(crate) async fn content_visible(
    state: &SharedState,
    principal: &NexusPrincipal,
    authz: &Authz,
) -> NexusResult<Vec<Resolved>> {
    let perms = authz.permissions_of(principal).await;
    let view = |r: &Resolved, a: &str| {
        perms.permits_str(&format!(
            "nexus:repository-view:{}:{}:{a}",
            r.format, r.repo.key
        ))
    };
    Ok(all(state)
        .await?
        .into_iter()
        .filter(|r| view(r, "browse") || view(r, "read"))
        .collect())
}

/// `nexus:repository-admin:<format>:<name>:<action>` for `principal`.
pub(super) async fn require_admin(
    authz: &Authz,
    principal: &NexusPrincipal,
    format: &str,
    name: &str,
    action: &str,
    uri: &Uri,
) -> Result<(), Response> {
    let perm = format!("nexus:repository-admin:{format}:{name}:{action}");
    authz.require(principal, &perm, uri.path()).await
}

/// `nexus:repository-admin:*:*:<action>` filtered per repository.
pub(super) async fn permits(
    authz: &Authz,
    principal: &NexusPrincipal,
    format: &str,
    name: &str,
    action: &str,
) -> bool {
    authz
        .permissions_of(principal)
        .await
        .permits_str(&format!("nexus:repository-admin:{format}:{name}:{action}"))
}

fn path_format(format: &str, kind: &str) -> NexusResult<(&'static NexusFormat, NexusType)> {
    let fmt = formats::by_path(format);
    let t = NexusType::parse(kind);
    match (fmt, t) {
        (Some(f), Some(t)) if formats::supports(f, t) => Ok((f, t)),
        _ => Err(NexusError::siesta(StatusCode::NOT_FOUND)),
    }
}

/// Connector ports are unique across the `httpPort` and `httpsPort` of
/// every repository (REQ-NEXUS-REPOS-037); `own` is the repository being
/// updated.
async fn check_ports(
    state: &SharedState,
    body: &Map<String, Value>,
    format: &str,
    own: Option<uuid::Uuid>,
) -> NexusResult<()> {
    let wanted = validate::requested_ports(body, format);
    if wanted.is_empty() {
        return Ok(());
    }
    for (other, other_format, doc) in store::connector_documents(&state.db, own)
        .await
        .map_err(db_err)?
    {
        let doc = doc.as_object().cloned().unwrap_or_default();
        let taken = validate::requested_ports(&doc, &other_format);
        for (field, port) in &wanted {
            if taken.iter().any(|(_, p)| p == port) {
                return Err(validate::port_clash(field, &other));
            }
        }
    }
    Ok(())
}

/// The SSRF check of a proxy's remote host (REQ-NEXUS-REPOS-018).
async fn check_remote(
    state: &SharedState,
    body: &Map<String, Value>,
    t: NexusType,
    op: Op,
) -> NexusResult<()> {
    if t != NexusType::Proxy {
        return Ok(());
    }
    let Some(url) = body
        .get("proxy")
        .and_then(|p| p.get("remoteUrl"))
        .and_then(Value::as_str)
    else {
        return Ok(());
    };
    match crate::compat::nexus::ssrf::check_host(&state.db, url).await {
        Ok(()) => Ok(()),
        Err(block) => Err(NexusError::validation([(
            format!("{}.proxy.remoteUrl", op.arg()),
            block.message_with("Proxy URL blocked: "),
        )])),
    }
}

/// Upstream handed to the native layer when the real one is opened only by
/// the Nexus SSRF settings: `.invalid` never resolves, so the native guard
/// accepts it, and the real URL is written over it right after.
const STAND_IN_UPSTREAM: &str = "https://nexus-allow-listed.invalid/";

/// The upstream URL for the native create/update and, when the native guard
/// refuses `url` but `/v1/security/ssrf-protection` explicitly opens it
/// (`localhost` on the allow-list), the URL to store over the stand-in.
async fn native_upstream(state: &SharedState, url: &str) -> (String, Option<String>) {
    if crate::api::validation::validate_outbound_url(url, "Upstream URL").is_err()
        && crate::compat::nexus::ssrf::opens_native_block(&state.db, url).await
    {
        (STAND_IN_UPSTREAM.to_string(), Some(url.to_string()))
    } else {
        (url.to_string(), None)
    }
}

/// Store an allow-listed upstream over the native stand-in and evict the
/// cached repository.
async fn write_upstream(
    state: &SharedState,
    repository_id: uuid::Uuid,
    key: &str,
    url: &str,
) -> NexusResult<()> {
    arsenal_store::query("UPDATE repositories SET upstream_url = $2 WHERE id = $1")
        .bind(repository_id)
        .bind(url)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    crate::services::cache_invalidation::notify_repository_created(&state.db, key).await;
    Ok(())
}

/// A native validation refusal of the key surfaces as Nexus's name error.
fn native_create_error(e: AppError) -> NexusError {
    match e {
        AppError::Conflict(_) => {
            NexusError::validation([(format!("{CREATE_PREFIX}.name"), NAME_IN_USE)])
        }
        AppError::Validation(_) => NexusError::validation([(
            format!("{CREATE_PREFIX}.name"),
            "{org.sonatype.nexus.validation.constraint.name}",
        )]),
        other => other.into(),
    }
}

pub(super) fn principal_of(user: &NexusUser) -> NexusPrincipal {
    NexusPrincipal::User(user.0.clone())
}

/// `POST /v1/repositories/{format}/{type}` → 201 (REQ-NEXUS-SMOKE-003,
/// REPOS-005/006 common part).
pub async fn create(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path((format, kind)): Path<(String, String)>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let response = match create_inner(&state, &user, &authz, &format, &kind, &uri, &body).await {
        Ok(r) | Err(r) => r,
    };
    if response.status() == StatusCode::CREATED {
        let config: Map<String, Value> = serde_json::from_slice(&body).unwrap_or_default();
        if let Some(name) = config.get("name").and_then(Value::as_str) {
            publish_repository(&state, name, Action::Created, Some(&config)).await;
        }
        // A wildcard privilege (`nx-repository-view-*-*-read`, the anonymous
        // role's) covers the new repository too: project it now, or native
        // reads of it (and group walks through it) stay refused until the
        // next role change.
        crate::compat::nexus::security::reproject(&state).await;
    }
    response
}

/// The repository events of `name` as it now is (REQ-NEXUS-SYSTEM-044/046).
async fn publish_repository(
    state: &SharedState,
    name: &str,
    action: Action,
    config: Option<&Map<String, Value>>,
) {
    if let Ok(Some(r)) = find(state, name).await {
        webhooks::repository(action, repo_ref(&r), r.online(), config);
    }
}

fn repo_ref(r: &Resolved) -> RepoRef {
    RepoRef {
        name: r.repo.key.clone(),
        format: r.format.clone(),
        kind: r.kind.as_str().to_string(),
    }
}

async fn create_inner(
    state: &SharedState,
    user: &NexusUser,
    authz: &Authz,
    format: &str,
    kind: &str,
    uri: &Uri,
    body: &[u8],
) -> Result<Response, Response> {
    let (fmt, t) = path_format(format, kind).map_err(IntoResponse::into_response)?;
    let mut body: Map<String, Value> =
        nexus_json::parse(body).map_err(IntoResponse::into_response)?;
    validate::validate(&body, fmt, t, Op::Create).map_err(IntoResponse::into_response)?;
    routing_references(state, &mut body, t)
        .await
        .map_err(IntoResponse::into_response)?;
    let name = body["name"].as_str().unwrap_or_default().to_string();
    require_admin(authz, &principal_of(user), fmt.name, &name, "add", uri).await?;

    if store::existing_name_ci(&state.db, &name)
        .await
        .map_err(|e| db_err(e).into_response())?
        .is_some()
    {
        return Err(
            NexusError::validation([(format!("{CREATE_PREFIX}.name"), NAME_IN_USE)])
                .into_response(),
        );
    }
    check_ports(state, &body, fmt.name, None)
        .await
        .map_err(IntoResponse::into_response)?;
    let blob_store = model::blob_store_of(&body);
    if !blob_store_exists(state, &blob_store)
        .await
        .map_err(IntoResponse::into_response)?
    {
        return Err(
            NexusError::star(StatusCode::BAD_REQUEST, "Blob store not found").into_response(),
        );
    }
    blobstores::usable(state, &blob_store).map_err(IntoResponse::into_response)?;
    check_remote(state, &body, t, Op::Create)
        .await
        .map_err(IntoResponse::into_response)?;
    cleanup::check_references(&state.db, &body, &name, fmt.name, &Op::Create.arg())
        .await
        .map_err(IntoResponse::into_response)?;
    let members = if t == NexusType::Group {
        groups::resolve(&state.db, &Op::Create.arg(), None, &name, fmt.name, &body)
            .await
            .map_err(IntoResponse::into_response)?
    } else {
        Vec::new()
    };

    let mut payload = json!({
        "key": name,
        "name": name,
        "format": fmt.native,
        "repo_type": t.native(),
    });
    let mut allow_listed = None;
    if t == NexusType::Proxy {
        if let Some(url) = body
            .get("proxy")
            .and_then(|p| p.get("remoteUrl"))
            .and_then(Value::as_str)
        {
            let (native_url, real) = native_upstream(state, url).await;
            payload["upstream_url"] = json!(native_url);
            allow_listed = real;
        }
    }
    let payload = serde_json::to_vec(&payload)
        .map_err(|e| NexusError::server_text(e.to_string()).into_response())?;
    native::create_repository(
        State(state.clone()),
        Extension(Some(user.0.clone())),
        Bytes::from(payload),
    )
    .await
    .map_err(|e| native_create_error(e).into_response())?;

    let created = state
        .create_repository_service()
        .get_by_key(&name)
        .await
        .map_err(|e| NexusError::from(e).into_response())?;
    if let Some(url) = allow_listed {
        write_upstream(state, created.id, &name, &url)
            .await
            .map_err(IntoResponse::into_response)?;
    }
    blobstores::place_repository(
        state,
        created.id,
        &name,
        &blob_store,
        t == NexusType::Hosted,
    )
    .await
    .map_err(IntoResponse::into_response)?;
    let mut document = model::side_document(&body);
    model::normalize_format(&mut document, fmt.name, t);
    cleanup::normalize(&mut document);
    let upstream = native_sync::auth_change(&mut document, false);
    store::save(
        &state.db,
        created.id,
        &name,
        fmt.name,
        t.as_str(),
        &document,
        &blob_store,
    )
    .await
    .map_err(|e| db_err(e).into_response())?;
    cleanup::sync_assignments(&state.db, created.id, &document)
        .await
        .map_err(|e| db_err(e).into_response())?;
    if t == NexusType::Group {
        groups::store(state, created.id, &members)
            .await
            .map_err(IntoResponse::into_response)?;
    }
    native_sync::apply(state, created.id, t, &document, &upstream)
        .await
        .map_err(|e| NexusError::from(e).into_response())?;
    Ok(StatusCode::CREATED.into_response())
}

/// The routing rule a proxy body references must exist (REQ-NEXUS-REPOS-026);
/// the legacy `routingRule` alias is folded into `routingRuleName`. Other
/// repository types have no routing rule field: theirs is dropped.
async fn routing_references(
    state: &SharedState,
    body: &mut Map<String, Value>,
    t: NexusType,
) -> NexusResult<()> {
    if t != NexusType::Proxy {
        body.remove("routingRule");
        body.remove("routingRuleName");
        return Ok(());
    }
    routing::check_reference(&state.db, body).await?;
    routing::normalize(body);
    Ok(())
}

/// Whether a blob store of that name exists (N2.6).
async fn blob_store_exists(state: &SharedState, name: &str) -> NexusResult<bool> {
    blobstores::exists(&state.db, name).await.map_err(db_err)
}

/// The business rule an update breaks, if any (REQ-NEXUS-REPOS-010):
/// renames are refused, and the blob store can never change.
pub fn update_rule_error(
    path_name: &str,
    body_name: &str,
    current_store: &str,
    wanted_store: &str,
    wanted_exists: bool,
) -> Option<NexusError> {
    if body_name != path_name {
        return Some(NexusError::star(
            StatusCode::BAD_REQUEST,
            "Renaming a repository is not supported",
        ));
    }
    if !wanted_exists {
        return Some(NexusError::star(
            StatusCode::BAD_REQUEST,
            "Blob store not found",
        ));
    }
    if wanted_store != current_store {
        return Some(NexusError::star(
            StatusCode::BAD_REQUEST,
            "You cannot change a repository\u{2019}s blob store through the API",
        ));
    }
    None
}

/// `PUT /v1/repositories/{format}/{type}/{name}` → 204 (REQ-NEXUS-REPOS-010):
/// the full model replaces the stored document; unknown name → 404 empty.
pub async fn update(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path((format, kind, name)): Path<(String, String, String)>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let response =
        match update_inner(&state, &user, &authz, &format, &kind, &name, &uri, &body).await {
            Ok(r) | Err(r) => r,
        };
    if response.status() == StatusCode::NO_CONTENT {
        publish_repository(&state, &name, Action::Updated, None).await;
    }
    response
}

#[allow(clippy::too_many_arguments)]
async fn update_inner(
    state: &SharedState,
    user: &NexusUser,
    authz: &Authz,
    format: &str,
    kind: &str,
    name: &str,
    uri: &Uri,
    body: &[u8],
) -> Result<Response, Response> {
    let ir = IntoResponse::into_response;
    let (fmt, t) = path_format(format, kind).map_err(ir)?;
    let mut body: Map<String, Value> = nexus_json::parse(body).map_err(ir)?;
    validate::validate(&body, fmt, t, Op::Update).map_err(ir)?;
    let r = match find(state, name).await.map_err(ir)? {
        Some(r) => r,
        None => return Err(NexusError::empty(StatusCode::NOT_FOUND).into_response()),
    };
    require_admin(authz, &principal_of(user), &r.format, name, "edit", uri).await?;
    // Unlike the oracle, the format segment is checked (REQ-NEXUS-REPOS-011).
    if r.format != fmt.name || r.kind != t {
        return Err(
            NexusError::star(StatusCode::NOT_FOUND, "Repository not found").into_response(),
        );
    }
    let wanted = model::blob_store_of(&body);
    let current = r
        .side
        .as_ref()
        .map(|s| s.blob_store.clone())
        .unwrap_or_else(|| model::DEFAULT_BLOB_STORE.to_string());
    let exists = blob_store_exists(state, &wanted).await.map_err(ir)?;
    let body_name = body["name"].as_str().unwrap_or_default();
    if let Some(e) = update_rule_error(name, body_name, &current, &wanted, exists) {
        return Err(e.into_response());
    }
    check_ports(state, &body, &r.format, Some(r.repo.id))
        .await
        .map_err(ir)?;
    check_remote(state, &body, t, Op::Update)
        .await
        .map_err(ir)?;
    cleanup::check_references(&state.db, &body, name, &r.format, &Op::Update.arg())
        .await
        .map_err(ir)?;
    routing_references(state, &mut body, t).await.map_err(ir)?;
    let members = if t == NexusType::Group {
        groups::resolve(
            &state.db,
            &Op::Update.arg(),
            Some(r.repo.id),
            &r.repo.key,
            &r.format,
            &body,
        )
        .await
        .map_err(ir)?
    } else {
        Vec::new()
    };

    if t == NexusType::Proxy {
        let url = body
            .get("proxy")
            .and_then(|p| p.get("remoteUrl"))
            .and_then(Value::as_str);
        if let Some(url) = url.filter(|u| Some(*u) != r.repo.upstream_url.as_deref()) {
            let (native_url, allow_listed) = native_upstream(state, url).await;
            let payload: native::UpdateRepositoryRequest =
                serde_json::from_value(json!({ "upstream_url": native_url }))
                    .map_err(|e| NexusError::server_text(e.to_string()).into_response())?;
            native::update_repository(
                State(state.clone()),
                Extension(Some(user.0.clone())),
                Path(r.repo.key.clone()),
                crate::api::extractors::Json(payload),
            )
            .await
            .map_err(|e| NexusError::from(e).into_response())?;
            if let Some(url) = allow_listed {
                write_upstream(state, r.repo.id, &r.repo.key, &url)
                    .await
                    .map_err(ir)?;
            }
        }
    }

    let mut document = model::side_document(&body);
    model::normalize_format(&mut document, fmt.name, t);
    cleanup::normalize(&mut document);
    let upstream = native_sync::auth_change(&mut document, true);
    store::save(
        &state.db,
        r.repo.id,
        &r.repo.key,
        &r.format,
        t.as_str(),
        &document,
        &current,
    )
    .await
    .map_err(|e| db_err(e).into_response())?;
    cleanup::sync_assignments(&state.db, r.repo.id, &document)
        .await
        .map_err(|e| db_err(e).into_response())?;
    if t == NexusType::Group {
        groups::store(state, r.repo.id, &members)
            .await
            .map_err(ir)?;
    }
    native_sync::apply(state, r.repo.id, t, &document, &upstream)
        .await
        .map_err(|e| NexusError::from(e).into_response())?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /v1/repositories/{format}/{type}/{name}` (REQ-NEXUS-SMOKE-003,
/// REPOS-101..126).
pub async fn get_config(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    Path((format, kind, name)): Path<(String, String, String)>,
) -> Response {
    let not_found = || NexusError::star(StatusCode::NOT_FOUND, "Repository not found");
    let wanted = (formats::by_path(&format), NexusType::parse(&kind));
    let (Some(fmt), Some(t)) = wanted else {
        return NexusError::siesta(StatusCode::NOT_FOUND).into_response();
    };
    // A repository the caller may not administer-read is hidden (404, not
    // 403; REQ-NEXUS-SECURITY-025). Unauthenticated callers never get here.
    if !permits(&authz, &principal_of(&user), fmt.name, &name, "read").await {
        return not_found().into_response();
    }
    match find(&state, &name).await {
        Ok(Some(r)) if r.format == fmt.name && r.kind == t => Json(r.config(&base)).into_response(),
        Ok(_) => not_found().into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /v1/repositories/{name}` (REQ-NEXUS-REPOS-002): the summary
/// without `size`.
pub async fn get_summary(
    State(state): State<SharedState>,
    NexusCaller(principal): NexusCaller,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    Path(name): Path<String>,
) -> Response {
    match find(&state, &name).await {
        Ok(Some(r)) if permits(&authz, &principal, &r.format, &name, "read").await => {
            Json(r.summary(&base, None)).into_response()
        }
        Ok(_) => NexusError::siesta(StatusCode::NOT_FOUND).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /v1/repositories` (REQ-NEXUS-REPOS-001): the repositories the
/// caller may browse (`nexus:repository-view:<format>:<name>:browse`, as
/// Nexus's `userCanBrowseRepositories`; REQ-NEXUS-SECURITY-023), with `size`.
pub async fn list(
    State(state): State<SharedState>,
    NexusCaller(principal): NexusCaller,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
) -> Response {
    let repos = match all(&state).await {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let perms = authz.permissions_of(&principal).await;
    let sizes = sizes(&state).await.unwrap_or_default();
    let out: Vec<Value> = repos
        .iter()
        .filter(|r| perms.permits_str(&listing_permission(&r.format, &r.repo.key)))
        .map(|r| r.summary(&base, Some(sizes.get(&r.repo.id).copied().unwrap_or(0))))
        .collect();
    Json(out).into_response()
}

/// The permission that puts a repository in `GET /v1/repositories`.
fn listing_permission(format: &str, name: &str) -> String {
    format!("nexus:repository-view:{format}:{name}:browse")
}

/// `GET /v1/repositorySettings` (REQ-NEXUS-REPOS-004).
pub async fn settings(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
) -> Response {
    let repos = match all(&state).await {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let perms = authz.permissions_of(&principal_of(&user)).await;
    let out: Vec<Value> = repos
        .iter()
        .filter(|r| {
            perms.permits_str(&format!(
                "nexus:repository-admin:{}:{}:read",
                r.format, r.repo.key
            ))
        })
        .map(|r| r.config(&base))
        .collect();
    Json(out).into_response()
}

/// Live artifact bytes per repository.
async fn sizes(
    state: &SharedState,
) -> Result<std::collections::HashMap<uuid::Uuid, i64>, arsenal_store::Error> {
    let rows: Vec<(uuid::Uuid, i64)> = arsenal_store::query_as(
        "SELECT repository_id, COALESCE(SUM(size_bytes), 0)::BIGINT FROM artifacts \
         WHERE is_deleted = false GROUP BY repository_id",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(rows.into_iter().collect())
}

/// `DELETE /v1/repositories/{name}` → 204, unknown → 404 without a body
/// (REQ-NEXUS-REPOS-003, SMOKE-003). The native job removes the content;
/// the name is gone and free at once.
pub async fn delete(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(name): Path<String>,
) -> Response {
    let r = match find(&state, &name).await {
        Ok(Some(r)) => r,
        Ok(None) => return NexusError::empty(StatusCode::NOT_FOUND).into_response(),
        Err(e) => return e.into_response(),
    };
    // Without the admin `delete` privilege the repository is hidden: 404
    // with no body, nothing removed (REQ-NEXUS-SECURITY-025).
    if !permits(&authz, &principal_of(&user), &r.format, &name, "delete").await {
        return NexusError::empty(StatusCode::NOT_FOUND).into_response();
    }
    let pre = async {
        store::remove_from_groups(&state.db, r.repo.id).await?;
        cleanup::sync_assignments(&state.db, r.repo.id, &Map::new()).await?;
        store::delete(&state.db, r.repo.id).await
    };
    if let Err(e) = pre.await {
        return db_err(e).into_response();
    }
    match native::delete_repository(
        State(state.clone()),
        Extension(Some(user.0.clone())),
        Path(r.repo.key.clone()),
    )
    .await
    {
        Ok(_) => {
            webhooks::repository(Action::Deleted, repo_ref(&r), false, None);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => NexusError::from(e).into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repository_list_follows_view_browse_not_read() {
        use crate::compat::nexus::authz::{Permission, PermissionSet};
        let held = |p: &str| {
            let mut set = PermissionSet::default();
            set.push(Permission::parse(p).unwrap());
            set
        };
        let wanted = listing_permission("raw", "r");
        assert!(held("nexus:repository-view:raw:r:browse").permits_str(&wanted));
        assert!(held("nexus:repository-view:*:*:*").permits_str(&wanted));
        assert!(!held("nexus:repository-view:raw:r:read").permits_str(&wanted));
        assert!(!held("nexus:repository-admin:raw:r:read").permits_str(&wanted));
        assert!(!held("nexus:repository-view:raw:other:browse").permits_str(&wanted));
    }

    #[test]
    fn path_formats() {
        assert!(path_format("raw", "hosted").is_ok());
        assert!(path_format("maven", "proxy").is_ok());
        assert!(path_format("p2", "hosted").is_err());
        assert!(path_format("generic", "hosted").is_err());
        assert!(path_format("raw", "local").is_err());
    }

    #[tokio::test]
    async fn update_rules() {
        assert!(update_rule_error("a", "a", "default", "default", true).is_none());
        let rename = update_rule_error("a", "b", "default", "default", true).unwrap();
        assert_eq!(rename.status(), StatusCode::BAD_REQUEST);
        async fn body(e: NexusError) -> String {
            #[allow(clippy::disallowed_methods)] // a bounded, in-memory test body
            let b = axum::body::to_bytes(e.into_response().into_body(), 1 << 16)
                .await
                .unwrap();
            String::from_utf8_lossy(&b).to_string()
        }
        assert!(body(rename)
            .await
            .contains("Renaming a repository is not supported"));
        let unknown = update_rule_error("a", "a", "default", "nope", false).unwrap();
        assert!(body(unknown).await.contains("Blob store not found"));
        let other = update_rule_error("a", "a", "default", "other", true).unwrap();
        assert!(body(other).await.contains("repository\u{2019}s blob store"));
    }

    #[test]
    fn native_conflicts_become_the_name_error() {
        let e = native_create_error(AppError::Conflict("x".into()));
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        let e = native_create_error(AppError::Validation("bad key".into()));
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        let e = native_create_error(AppError::Database("boom".into()));
        assert_eq!(e.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
