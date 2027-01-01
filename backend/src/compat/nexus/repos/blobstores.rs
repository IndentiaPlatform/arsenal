//! Blob stores (N2.6, REQ-NEXUS-REPOS-029..036): `/service/rest/v1/blobstores`.
//!
//! The fork's storage backends come only from the environment, so Nexus's
//! `default` store is the configured native backend: always present, used by
//! every repository without another store. Other **File** stores are named
//! filesystem roots in `nexus_blob_stores` (migration 605); a hosted
//! repository created with one is moved under `<root>/<repository>` right
//! after the native create, before it holds content. Usage counters come from
//! the native `artifacts` rows of the repositories naming the store.
//!
//! S3, Azure and Google stores: request validation and the unknown-store
//! answers only. The fork has no cloud store configuration to create one in.

use std::path::{Path as FsPath, PathBuf};

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json as nexus_json;
use crate::models::repository::DELETING_PREFIX;

use super::cleanup::db_err;
use super::model::DEFAULT_BLOB_STORE;
use super::routing::valid_name;

pub const BLOBSTORES: &str = "/service/rest/v1/blobstores";

const FILE_CREATE: &str = "FileBlobStoreApiResource.createFileBlobStore.arg0";
const FILE_UPDATE: &str = "FileBlobStoreApiResource.updateFileBlobStore.arg1";
const NAME_REQUIRED: &str = "Name is required";
const PATH_REQUIRED: &str = "Path is required";
const PATH_ESCAPES: &str = "Path must not contain '..' segments";
const PATH_OUTSIDE_ROOTS: &str =
    "Absolute path must be below a blob store root (NEXUS_BLOBSTORE_ROOTS)";
const NAME_RULE: &str = "{org.sonatype.nexus.validation.constraint.name}";
const NAME_TAKEN: &str = "Name is already used, must be unique (ignoring case)";
const NO_QUOTA_TYPE: &str = "To enable Soft Quota, you must select a Type of Quota";
const MUST_NOT_BE_NULL: &str = "must not be null";
const AZURE_CONTAINER: &str = "Container names can contain only lowercase letters, numbers, and the dash (-) character, and must be 3-63 characters long.";

pub fn routes() -> Router<SharedState> {
    let mut r = Router::new()
        .route(BLOBSTORES, get(list))
        .route(&format!("{BLOBSTORES}/{{name}}"), delete(delete_store))
        .route(
            &format!("{BLOBSTORES}/{{name}}/quota-status"),
            get(quota_status),
        )
        .route(
            &format!("{BLOBSTORES}/file"),
            post(create_file).delete(|s, u, a, uri| delete_fixed(s, u, a, uri, "file")),
        )
        .route(
            &format!("{BLOBSTORES}/file/{{name}}"),
            get(get_file).put(update_file),
        )
        .route(
            &format!("{BLOBSTORES}/test-connection"),
            post(test_connection)
                .delete(|s, u, a, uri| delete_fixed(s, u, a, uri, "test-connection")),
        )
        .route(
            &format!("{BLOBSTORES}/group"),
            post(|u, a, uri| group_licence(u, a, uri, GroupOp::Create))
                .delete(|s, u, a, uri| delete_fixed(s, u, a, uri, "group")),
        )
        .route(
            &format!("{BLOBSTORES}/group/{{name}}"),
            get(get_group).put(|u, a, uri| group_licence(u, a, uri, GroupOp::Update)),
        )
        .route(
            &format!("{BLOBSTORES}/group/promote/{{name}}"),
            post(|u, a, uri| group_licence(u, a, uri, GroupOp::Create)),
        )
        .route(
            &format!("{BLOBSTORES}/group/convert/{{name}}/{{new_name}}"),
            post(|u, a, uri| group_licence(u, a, uri, GroupOp::Create)),
        );
    for cloud in [Cloud::S3, Cloud::Azure, Cloud::Google] {
        let seg = cloud.segment();
        let create = post(move |s, u, a, uri, b| create_cloud(s, u, a, uri, b, cloud));
        // A nameless S3 delete is not the generic delete of a store called
        // `s3`: Nexus answers its own 404 text (REQ-NEXUS-REPOS-131).
        let create = if cloud == Cloud::S3 {
            create.delete(delete_s3_nameless)
        } else {
            create.delete(move |s, u, a, uri| delete_fixed(s, u, a, uri, seg))
        };
        r = r.route(&format!("{BLOBSTORES}/{seg}"), create).route(
            &format!("{BLOBSTORES}/{seg}/{{name}}"),
            get(move |s, u, a, p, uri| get_cloud(s, u, a, p, uri, cloud))
                .put(move |s, u, a, p, uri, b| update_cloud(s, u, a, p, uri, b, cloud)),
        );
    }
    r
}

// ------------------------------------------------------------------- model

/// A configured soft quota: `spaceUsedQuota` or `spaceRemainingQuota`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoftQuota {
    pub kind: String,
    pub limit: i64,
}

impl SoftQuota {
    pub fn render(&self) -> Value {
        json!({"type": self.kind, "limit": self.limit})
    }

    fn from_stored(v: &Value) -> Option<Self> {
        Some(Self {
            kind: v.get("type")?.as_str()?.to_string(),
            limit: v.get("limit")?.as_i64()?,
        })
    }

    fn label(kind: &str) -> &'static str {
        if kind == "spaceRemainingQuota" {
            "Space Remaining"
        } else {
            "Space Used"
        }
    }
}

/// A file store (a row, or the virtual `default`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStore {
    pub name: String,
    pub path: String,
    pub soft_quota: Option<SoftQuota>,
}

impl FileStore {
    fn default_store() -> Self {
        Self {
            name: DEFAULT_BLOB_STORE.into(),
            path: DEFAULT_BLOB_STORE.into(),
            soft_quota: None,
        }
    }

    fn render_quota(&self) -> Value {
        self.soft_quota
            .as_ref()
            .map(SoftQuota::render)
            .unwrap_or(Value::Null)
    }

    /// `GET /v1/blobstores/file/{name}`.
    pub fn render(&self) -> Value {
        json!({"softQuota": self.render_quota(), "path": self.path})
    }

    /// One entry of `GET /v1/blobstores`.
    pub fn render_list(&self, usage: Usage, available: i64) -> Value {
        json!({
            "name": self.name,
            "type": "File",
            "softQuota": self.render_quota(),
            "unavailable": false,
            "blobCount": usage.count,
            "totalSizeInBytes": usage.bytes,
            "availableSpaceInBytes": available,
        })
    }
}

/// Blobs a store holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub count: i64,
    pub bytes: i64,
}

/// The directories an operator lets blob stores use by absolute path:
/// `NEXUS_BLOBSTORE_ROOTS`, comma-separated absolute paths. None by default:
/// a store path is then relative to the data directory.
pub fn operator_roots() -> Vec<PathBuf> {
    std::env::var("NEXUS_BLOBSTORE_ROOTS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(PathBuf::from)
        .filter(|r| r.is_absolute())
        .collect()
}

/// A relative path, or an absolute one below one of `roots`.
fn absolute_path_allowed(path: &str, roots: &[PathBuf]) -> bool {
    let p = FsPath::new(path);
    !p.is_absolute() || roots.iter().any(|r| p.starts_with(r))
}

/// The directory a store's repositories live under: relative paths are
/// relative to the data directory (`STORAGE_PATH`). An absolute path is
/// used as-is only below the data directory or an operator root; any other
/// (a row stored before that rule) is confined under the data directory.
pub fn store_root(data_dir: &str, path: &str) -> PathBuf {
    store_root_in(data_dir, path, &operator_roots())
}

fn store_root_in(data_dir: &str, path: &str, roots: &[PathBuf]) -> PathBuf {
    let p = FsPath::new(path);
    if !p.is_absolute() {
        return FsPath::new(data_dir).join(p);
    }
    if !has_parent_segment(path) && (p.starts_with(data_dir) || absolute_path_allowed(path, roots))
    {
        return p.to_path_buf();
    }
    let relative: PathBuf = p
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .collect();
    FsPath::new(data_dir).join(relative)
}

/// `n` bytes in decimal units with two decimals ("0.00 B", "1.05 MB").
pub fn decimal_size(n: i64) -> String {
    const UNITS: [&str; 7] = ["B", "kB", "MB", "GB", "TB", "PB", "EB"];
    let mut v = n as f64;
    let mut i = 0;
    while v.abs() >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    format!("{v:.2} {}", UNITS[i])
}

/// `GET /v1/blobstores/{name}/quota-status` body.
pub fn quota_status_of(store: &FileStore, usage: Usage, available: i64) -> Value {
    let n = &store.name;
    let (violation, message) = match &store.soft_quota {
        None => (false, format!("Blob store {n} has no quota")),
        Some(q) if q.kind == "spaceRemainingQuota" => (
            available < q.limit,
            format!(
                "Blob store {n} has {} space remaining and has a limit of {}",
                decimal_size(available),
                decimal_size(q.limit)
            ),
        ),
        Some(q) => (
            usage.bytes > q.limit,
            format!(
                "Blob store {n} is using {} space and has a limit of {}",
                decimal_size(usage.bytes),
                decimal_size(q.limit)
            ),
        ),
    };
    json!({"isViolation": violation, "message": message, "blobStoreName": n})
}

/// The soft quota of a request body (`None`: no quota), or its 400.
pub fn parse_quota(body: &Map<String, Value>) -> NexusResult<Option<SoftQuota>> {
    let Some(q) = body.get("softQuota").filter(|q| !q.is_null()) else {
        return Ok(None);
    };
    let kind = q.get("type").and_then(Value::as_str).unwrap_or_default();
    if !matches!(kind, "spaceUsedQuota" | "spaceRemainingQuota") {
        return Err(NexusError::validation([("*", NO_QUOTA_TYPE)]));
    }
    match q.get("limit").and_then(Value::as_i64) {
        Some(limit) if limit > 0 => Ok(Some(SoftQuota {
            kind: kind.to_string(),
            limit,
        })),
        _ => Err(NexusError::validation([(
            "*",
            format!(
                "{} quotas must have a Quota Limit greater than 0",
                SoftQuota::label(kind)
            ),
        )])),
    }
}

fn has_parent_segment(path: &str) -> bool {
    FsPath::new(path)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// Bean validation of a file store create (`taken`: the name exists,
/// ignoring case). Fields first, then uniqueness, then the quota.
pub fn parse_create(body: &Map<String, Value>, taken: bool) -> NexusResult<FileStore> {
    let mut v = nexus_json::Violations::new(FILE_CREATE);
    let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
    if name.is_empty() {
        v.add("name", NAME_REQUIRED);
    } else if !valid_name(name) {
        v.add("name", NAME_RULE);
    }
    let path = body.get("path").and_then(Value::as_str).unwrap_or_default();
    if path.is_empty() {
        v.add("path", PATH_REQUIRED);
    } else if has_parent_segment(path) {
        v.add("path", PATH_ESCAPES);
    } else if !absolute_path_allowed(path, &operator_roots()) {
        v.add("path", PATH_OUTSIDE_ROOTS);
    }
    v.finish()?;
    if taken {
        return Err(NexusError::validation([("name", NAME_TAKEN)]));
    }
    Ok(FileStore {
        name: name.to_string(),
        path: path.to_string(),
        soft_quota: parse_quota(body)?,
    })
}

/// Validation of a file store update: the body replaces path and quota.
pub fn parse_update(name: &str, body: &Map<String, Value>) -> NexusResult<FileStore> {
    let mut v = nexus_json::Violations::new(FILE_UPDATE);
    let path = body.get("path").and_then(Value::as_str).unwrap_or_default();
    if path.is_empty() {
        v.add("path", PATH_REQUIRED);
    } else if has_parent_segment(path) {
        v.add("path", PATH_ESCAPES);
    } else if !absolute_path_allowed(path, &operator_roots()) {
        v.add("path", PATH_OUTSIDE_ROOTS);
    }
    v.finish()?;
    Ok(FileStore {
        name: name.to_string(),
        path: path.to_string(),
        soft_quota: parse_quota(body)?,
    })
}

// ------------------------------------------------------------- cloud stores

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cloud {
    S3,
    Azure,
    Google,
}

impl Cloud {
    fn segment(self) -> &'static str {
        match self {
            Cloud::S3 => "s3",
            Cloud::Azure => "azure",
            Cloud::Google => "google",
        }
    }

    /// The type name Nexus puts in its lookup errors.
    fn label(self) -> &'static str {
        match self {
            Cloud::S3 => "S3",
            Cloud::Azure => "Azure Cloud Storage",
            Cloud::Google => "Google Cloud Storage",
        }
    }

    fn prefix(self, update: bool) -> &'static str {
        match (self, update) {
            (Cloud::S3, false) => "S3BlobStoreApiResource.createBlobStore.arg0",
            (Cloud::S3, true) => "S3BlobStoreApiResource.updateBlobStore.arg1",
            (Cloud::Azure, false) => "AzureBlobStoreApiResource.create.arg0",
            (Cloud::Azure, true) => "AzureBlobStoreApiResource.update.arg1",
            (Cloud::Google, false) => "GoogleCloudBlobstoreApiResource.create.arg0",
            (Cloud::Google, true) => "GoogleCloudBlobstoreApiResource.update.arg1",
        }
    }

    /// GET (and Google PUT) of an unknown store.
    pub fn not_found(self, name: &str) -> NexusError {
        NexusError::star_raw(
            StatusCode::NOT_FOUND,
            format!("Unable to find {} '{name}' blobstore", self.label()),
        )
    }

    /// PUT of an unknown store.
    pub fn update_unknown(self, name: &str) -> NexusError {
        match self {
            Cloud::S3 => {
                NexusError::validation([("name", format!("No S3 blob store called '{name}'"))])
            }
            Cloud::Azure => {
                NexusError::validation([("name", format!("No Azure blob store called '{name}'"))])
            }
            Cloud::Google => self.not_found(name),
        }
    }

    /// Bean validation of a create/update body.
    pub fn validate(self, body: &Map<String, Value>, update: bool) -> NexusResult<()> {
        let mut v = nexus_json::Violations::new(self.prefix(update));
        match body.get("bucketConfiguration").filter(|b| !b.is_null()) {
            None => {
                v.add("bucketConfiguration", MUST_NOT_BE_NULL);
            }
            Some(cfg) => match self {
                Cloud::S3 => match cfg.get("bucket").filter(|b| !b.is_null()) {
                    None => {
                        v.add("bucketConfiguration.bucket", MUST_NOT_BE_NULL);
                    }
                    Some(b) if b.get("name").is_none_or(Value::is_null) => {
                        v.add("bucketConfiguration.bucket.name", MUST_NOT_BE_NULL);
                    }
                    Some(_) => {}
                },
                Cloud::Azure => {
                    let c = cfg
                        .get("containerName")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !valid_container(c) {
                        v.add("bucketConfiguration.containerName", AZURE_CONTAINER);
                    }
                }
                Cloud::Google => {}
            },
        }
        if !update && body.get("name").is_none_or(Value::is_null) {
            v.add("name", MUST_NOT_BE_NULL);
        }
        v.finish()
    }
}

/// Azure container names: 3-63 lowercase letters, digits and dashes.
pub fn valid_container(c: &str) -> bool {
    (3..=63).contains(&c.len())
        && c.chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
}

// ----------------------------------------------------------------- storage

#[derive(arsenal_store::FromRow)]
struct Row {
    name: String,
    path: String,
    soft_quota: Option<Value>,
}

impl From<Row> for FileStore {
    fn from(r: Row) -> Self {
        Self {
            name: r.name,
            path: r.path,
            soft_quota: r.soft_quota.as_ref().and_then(SoftQuota::from_stored),
        }
    }
}

/// The store called `name` (exact), the virtual `default` included.
pub async fn load(db: &StorePool, name: &str) -> Result<Option<FileStore>, arsenal_store::Error> {
    let row = arsenal_store::query_as::<_, Row>(
        "SELECT name, path, soft_quota FROM nexus_blob_stores WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(db)
    .await?;
    Ok(match row {
        Some(r) => Some(r.into()),
        None if name == DEFAULT_BLOB_STORE => Some(FileStore::default_store()),
        None => None,
    })
}

/// Whether a store of that name exists (repository references).
pub async fn exists(db: &StorePool, name: &str) -> Result<bool, arsenal_store::Error> {
    Ok(load(db, name).await?.is_some())
}

pub async fn load_all(db: &StorePool) -> Result<Vec<FileStore>, arsenal_store::Error> {
    let rows = arsenal_store::query_as::<_, Row>(
        "SELECT name, path, soft_quota FROM nexus_blob_stores ORDER BY name",
    )
    .fetch_all(db)
    .await?;
    let mut out: Vec<FileStore> = rows.into_iter().map(FileStore::from).collect();
    if !out.iter().any(|s| s.name == DEFAULT_BLOB_STORE) {
        out.insert(0, FileStore::default_store());
    }
    Ok(out)
}

async fn name_taken(db: &StorePool, name: &str) -> Result<bool, arsenal_store::Error> {
    if name.eq_ignore_ascii_case(DEFAULT_BLOB_STORE) {
        return Ok(true);
    }
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM nexus_blob_stores WHERE name_lower = lower($1))",
    )
    .bind(name)
    .fetch_one(db)
    .await
}

async fn upsert(db: &StorePool, s: &FileStore) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "INSERT INTO nexus_blob_stores (name, name_lower, path, soft_quota) \
         VALUES ($1, lower($1), $2, $3) \
         ON CONFLICT (name) DO UPDATE SET path = EXCLUDED.path, \
         soft_quota = EXCLUDED.soft_quota, updated_at = NOW()",
    )
    .bind(&s.name)
    .bind(&s.path)
    .bind(s.soft_quota.as_ref().map(SoftQuota::render))
    .execute(db)
    .await?;
    Ok(())
}

/// Live repositories using the store.
async fn users(db: &StorePool, name: &str) -> Result<i64, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM nexus_repo_config c JOIN repositories r ON r.id = c.repository_id \
         WHERE c.blob_store = $1 AND NOT starts_with(r.key, $2)",
    )
    .bind(name)
    .bind(DELETING_PREFIX)
    .fetch_one(db)
    .await
}

/// Blob counters per store name (repositories without a side row are on
/// `default`).
async fn usage(db: &StorePool) -> Result<Vec<(String, Usage)>, arsenal_store::Error> {
    let rows: Vec<(String, i64, i64)> = arsenal_store::query_as(
        "SELECT COALESCE(c.blob_store, 'default'), COUNT(a.id)::BIGINT, \
                COALESCE(SUM(a.size_bytes), 0)::BIGINT \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         LEFT JOIN nexus_repo_config c ON c.repository_id = r.id \
         WHERE a.is_deleted = false GROUP BY 1",
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(n, count, bytes)| (n, Usage { count, bytes }))
        .collect())
}

fn usage_of(all: &[(String, Usage)], name: &str) -> Usage {
    all.iter()
        .find(|(n, _)| n == name)
        .map(|(_, u)| *u)
        .unwrap_or_default()
}

/// Free bytes on the file system holding `dir` (its nearest existing
/// ancestor); 0 when unknown.
pub fn available_space(dir: &FsPath) -> i64 {
    let mut p = dir;
    loop {
        if p.exists() {
            return statvfs_available(p).unwrap_or(0);
        }
        match p.parent() {
            Some(parent) => p = parent,
            None => return 0,
        }
    }
}

#[cfg(unix)]
fn statvfs_available(p: &FsPath) -> Option<i64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)]
    let bytes = (st.f_bavail as u128) * (st.f_frsize as u128);
    Some(i64::try_from(bytes).unwrap_or(i64::MAX))
}

#[cfg(not(unix))]
fn statvfs_available(_: &FsPath) -> Option<i64> {
    None
}

fn root_of(state: &SharedState, store: &FileStore) -> PathBuf {
    if store.name == DEFAULT_BLOB_STORE {
        PathBuf::from(&state.config.storage_path)
    } else {
        store_root(&state.config.storage_path, &store.path)
    }
}

async fn available_of(state: &SharedState, store: &FileStore) -> i64 {
    let root = root_of(state, store);
    tokio::task::spawn_blocking(move || available_space(&root))
        .await
        .unwrap_or(0)
}

// ------------------------------------------------------------- repositories

/// A repository may only name a non-default store on a filesystem instance.
pub fn usable(state: &SharedState, store: &str) -> NexusResult<()> {
    if store == DEFAULT_BLOB_STORE || state.config.storage_backend == "filesystem" {
        return Ok(());
    }
    Err(NexusError::star(
        StatusCode::BAD_REQUEST,
        format!("Blob store {store} is not available: this server does not store on a filesystem"),
    ))
}

/// Put a freshly created hosted repository's files under its store's
/// root (`<root>/<key>`). Proxies keep the native location: the proxy
/// cache resolves its objects against the global storage root.
pub async fn place_repository(
    state: &SharedState,
    repository_id: Uuid,
    key: &str,
    store: &str,
    hosted: bool,
) -> NexusResult<()> {
    if store == DEFAULT_BLOB_STORE || !hosted {
        return Ok(());
    }
    let Some(s) = load(&state.db, store).await.map_err(db_err)? else {
        return Ok(());
    };
    let path = store_root(&state.config.storage_path, &s.path).join(key);
    arsenal_store::query(
        "UPDATE repositories SET storage_path = $2 \
         WHERE id = $1 AND storage_backend = 'filesystem'",
    )
    .bind(repository_id)
    .bind(path.to_string_lossy().into_owned())
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

// ----------------------------------------------------------------- handlers

async fn require(authz: &Authz, user: &NexusUser, action: &str, uri: &Uri) -> Result<(), Response> {
    authz
        .require(
            &NexusPrincipal::User(user.0.clone()),
            &format!("nexus:blobstores:{action}"),
            uri.path(),
        )
        .await
}

fn respond(r: NexusResult<Response>) -> Response {
    r.unwrap_or_else(IntoResponse::into_response)
}

fn file_not_found(name: &str) -> NexusError {
    NexusError::star_raw(
        StatusCode::NOT_FOUND,
        format!("Unable to find File '{name}' blobstore"),
    )
}

async fn list(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "read", &uri).await {
        return r;
    }
    respond(
        async {
            let stores = load_all(&state.db).await.map_err(db_err)?;
            let counters = usage(&state.db).await.map_err(db_err)?;
            let mut out = Vec::with_capacity(stores.len());
            for s in &stores {
                let available = available_of(&state, s).await;
                out.push(s.render_list(usage_of(&counters, &s.name), available));
            }
            Ok(Json(out).into_response())
        }
        .await,
    )
}

async fn quota_status(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "read", &uri).await {
        return r;
    }
    respond(
        async {
            let Some(s) = load(&state.db, &name).await.map_err(db_err)? else {
                return Err(NexusError::siesta(StatusCode::NOT_FOUND));
            };
            let counters = usage(&state.db).await.map_err(db_err)?;
            let available = available_of(&state, &s).await;
            Ok(Json(quota_status_of(&s, usage_of(&counters, &name), available)).into_response())
        }
        .await,
    )
}

async fn get_file(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "read", &uri).await {
        return r;
    }
    respond(
        async {
            match load(&state.db, &name).await.map_err(db_err)? {
                Some(s) => Ok(Json(s.render()).into_response()),
                None => Err(file_not_found(&name)),
            }
        }
        .await,
    )
}

async fn create_file(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(r) = require(&authz, &user, "create", &uri).await {
        return r;
    }
    respond(
        async {
            let body: Map<String, Value> = nexus_json::parse(&body)?;
            let taken = match body.get("name").and_then(Value::as_str) {
                Some(n) if !n.is_empty() => name_taken(&state.db, n).await.map_err(db_err)?,
                _ => false,
            };
            let store = parse_create(&body, taken)?;
            upsert(&state.db, &store).await.map_err(db_err)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

async fn update_file(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(r) = require(&authz, &user, "update", &uri).await {
        return r;
    }
    respond(
        async {
            if load(&state.db, &name).await.map_err(db_err)?.is_none() {
                return Err(file_not_found(&name));
            }
            let body: Map<String, Value> = nexus_json::parse(&body)?;
            // Repositories already placed keep their directory; a new path
            // applies to repositories created afterwards.
            let store = parse_update(&name, &body)?;
            upsert(&state.db, &store).await.map_err(db_err)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

async fn delete_inner(state: &SharedState, name: &str) -> NexusResult<Response> {
    if load(&state.db, name).await.map_err(db_err)?.is_none() {
        return Err(NexusError::star_raw(
            StatusCode::NOT_FOUND,
            format!("Unable to find  '{name}' blobstore"),
        ));
    }
    // `default` is the native backend: it cannot go away.
    if name == DEFAULT_BLOB_STORE || users(&state.db, name).await.map_err(db_err)? > 0 {
        return Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            format!("BlobStore {name} is in use and cannot be deleted"),
        ));
    }
    arsenal_store::query("DELETE FROM nexus_blob_stores WHERE name = $1")
        .bind(name)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_store(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "delete", &uri).await {
        return r;
    }
    respond(delete_inner(&state, &name).await)
}

/// `DELETE /v1/blobstores/<type>`: the generic delete of a store whose
/// name is a type segment.
async fn delete_fixed(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    name: &'static str,
) -> Response {
    if let Err(r) = require(&authz, &user, "delete", &uri).await {
        return r;
    }
    respond(delete_inner(&state, name).await)
}

async fn create_cloud(
    State(_state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    body: Bytes,
    cloud: Cloud,
) -> Response {
    if let Err(r) = require(&authz, &user, "create", &uri).await {
        return r;
    }
    respond((|| {
        let body: Map<String, Value> = nexus_json::parse(&body)?;
        cloud.validate(&body, false)?;
        let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
        Err(NexusError::server_text(format!(
            "Failed to create {} blob store '{name}': no cloud storage is configured on this server",
            cloud.label()
        )))
    })())
}

async fn get_cloud(
    State(_state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
    cloud: Cloud,
) -> Response {
    if let Err(r) = require(&authz, &user, "read", &uri).await {
        return r;
    }
    cloud.not_found(&name).into_response()
}

async fn update_cloud(
    State(_state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
    body: Bytes,
    cloud: Cloud,
) -> Response {
    if let Err(r) = require(&authz, &user, "update", &uri).await {
        return r;
    }
    respond((|| {
        let body: Map<String, Value> = nexus_json::parse(&body)?;
        cloud.validate(&body, true)?;
        Err(cloud.update_unknown(&name))
    })())
}

// ------------------------------------------- REQ-NEXUS-REPOS-131..135 extras

const BLOB_STORE_NOT_FOUND: &str = "Blob store not found";
const CONNECTION_FAILED: &str = "Connection failed, check the logs for more information.";
const GROUP_LICENCE: &str = "Blob store groups are not supported by this server";

/// A plain-text body under `Content-Type: application/json`, as Nexus sends
/// for the nameless S3 delete and the failed connection test.
fn json_typed_text(status: StatusCode, text: &'static str) -> Response {
    let mut resp = (status, text).into_response();
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    resp
}

/// `DELETE /v1/blobstores/s3` (also `?name=`): 404, nothing deleted.
async fn delete_s3_nameless(
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "delete", &uri).await {
        return r;
    }
    json_typed_text(StatusCode::NOT_FOUND, BLOB_STORE_NOT_FOUND)
}

/// `POST /v1/blobstores/test-connection`: the fork has no cloud store
/// configuration, so no configuration can connect; nothing is saved.
async fn test_connection(
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    _body: Bytes,
) -> Response {
    if let Err(r) = require(&authz, &user, "create", &uri).await {
        return r;
    }
    json_typed_text(StatusCode::BAD_REQUEST, CONNECTION_FAILED)
}

/// The answer to `GET /v1/blobstores/group/{name}` given whether a (File)
/// store of that name exists: no group can exist (Pro only).
pub fn group_read_answer(name: &str, exists: bool) -> NexusError {
    if exists {
        NexusError::star(
            StatusCode::BAD_REQUEST,
            "Unable to read non-group blob store configuration (type was File)",
        )
    } else {
        NexusError::star_raw(
            StatusCode::NOT_FOUND,
            format!("Unable to find Group '{name}' blobstore"),
        )
    }
}

async fn get_group(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "read", &uri).await {
        return r;
    }
    respond(
        async {
            let exists = load(&state.db, &name).await.map_err(db_err)?.is_some();
            Err(group_read_answer(&name, exists))
        }
        .await,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupOp {
    Create,
    Update,
}

/// Blob store groups are not supported: answers
/// (create/promote/convert 403 star, update 400 entry list).
fn group_licence_answer(op: GroupOp) -> NexusError {
    match op {
        GroupOp::Create => NexusError::star(StatusCode::FORBIDDEN, GROUP_LICENCE),
        GroupOp::Update => {
            NexusError::validation_entries(vec![crate::compat::nexus::error::ValidationEntry::new(
                "*",
                GROUP_LICENCE,
            )])
        }
    }
}

async fn group_licence(
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    op: GroupOp,
) -> Response {
    let action = if op == GroupOp::Update {
        "update"
    } else {
        "create"
    };
    if let Err(r) = require(&authz, &user, action, &uri).await {
        return r;
    }
    group_licence_answer(op).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[allow(clippy::disallowed_methods)] // a bounded, in-memory test body
    fn body_of(e: NexusError) -> (StatusCode, Value) {
        let resp = e.into_response();
        let status = resp.status();
        let bytes =
            futures::executor::block_on(axum::body::to_bytes(resp.into_body(), 1 << 20)).unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[test]
    fn decimal_sizes() {
        assert_eq!(decimal_size(0), "0.00 B");
        assert_eq!(decimal_size(999), "999.00 B");
        assert_eq!(decimal_size(1_048_576), "1.05 MB");
        assert_eq!(decimal_size(2_097_152), "2.10 MB");
        assert_eq!(decimal_size(1500), "1.50 kB");
        assert_eq!(decimal_size(3_000_000_000), "3.00 GB");
    }

    #[test]
    fn quota_messages() {
        let mut s = FileStore {
            name: "b".into(),
            path: "b".into(),
            soft_quota: None,
        };
        let v = quota_status_of(&s, Usage::default(), 10);
        assert_eq!(
            v,
            json!({"isViolation": false, "message": "Blob store b has no quota", "blobStoreName": "b"})
        );
        s.soft_quota = Some(SoftQuota {
            kind: "spaceUsedQuota".into(),
            limit: 1_048_576,
        });
        let v = quota_status_of(&s, Usage::default(), 10);
        assert_eq!(
            v["message"],
            "Blob store b is using 0.00 B space and has a limit of 1.05 MB"
        );
        assert_eq!(v["isViolation"], false);
        let v = quota_status_of(
            &s,
            Usage {
                count: 1,
                bytes: 2_000_000,
            },
            10,
        );
        assert_eq!(v["isViolation"], true);
        s.soft_quota = Some(SoftQuota {
            kind: "spaceRemainingQuota".into(),
            limit: 100,
        });
        assert_eq!(
            quota_status_of(&s, Usage::default(), 50)["isViolation"],
            true
        );
        assert_eq!(
            quota_status_of(&s, Usage::default(), 500)["isViolation"],
            false
        );
    }

    #[test]
    fn quota_parsing() {
        assert_eq!(parse_quota(&obj(json!({}))).unwrap(), None);
        assert_eq!(parse_quota(&obj(json!({"softQuota": null}))).unwrap(), None);
        assert_eq!(
            parse_quota(&obj(
                json!({"softQuota": {"type": "spaceUsedQuota", "limit": 5}})
            ))
            .unwrap(),
            Some(SoftQuota {
                kind: "spaceUsedQuota".into(),
                limit: 5
            })
        );
        let (s, b) = body_of(
            parse_quota(&obj(json!({"softQuota": {"type": "bogus", "limit": 1}}))).unwrap_err(),
        );
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(b, json!([{"id": "*", "message": NO_QUOTA_TYPE}]));
        for (kind, limit, label) in [
            ("spaceRemainingQuota", json!(0), "Space Remaining"),
            ("spaceUsedQuota", Value::Null, "Space Used"),
            ("spaceUsedQuota", json!(-5), "Space Used"),
        ] {
            let (_, b) = body_of(
                parse_quota(&obj(json!({"softQuota": {"type": kind, "limit": limit}})))
                    .unwrap_err(),
            );
            assert_eq!(
                b,
                json!([{"id": "*", "message": format!("{label} quotas must have a Quota Limit greater than 0")}])
            );
        }
    }

    #[test]
    fn create_validation_order() {
        let (_, b) = body_of(parse_create(&obj(json!({"path": "x"})), false).unwrap_err());
        assert_eq!(b[0]["id"], format!("{FILE_CREATE}.name"));
        assert_eq!(b[0]["message"], NAME_REQUIRED);
        let (_, b) = body_of(parse_create(&obj(json!({"name": "a"})), false).unwrap_err());
        assert_eq!(b[0]["id"], format!("{FILE_CREATE}.path"));
        assert_eq!(b[0]["message"], PATH_REQUIRED);
        for bad in ["bad name", "_x", ".x"] {
            let (_, b) =
                body_of(parse_create(&obj(json!({"name": bad, "path": "p"})), false).unwrap_err());
            assert_eq!(b[0]["message"], NAME_RULE);
        }
        let (_, b) =
            body_of(parse_create(&obj(json!({"name": "a", "path": "p"})), true).unwrap_err());
        assert_eq!(b, json!([{"id": "name", "message": NAME_TAKEN}]));
        let (_, b) =
            body_of(parse_create(&obj(json!({"name": "a", "path": "../etc"})), false).unwrap_err());
        assert_eq!(b[0]["message"], PATH_ESCAPES);
        let s = parse_create(&obj(json!({"name": "a", "path": "p"})), false).unwrap();
        assert_eq!(s.render(), json!({"softQuota": null, "path": "p"}));
        let u = parse_update("a", &obj(json!({"path": "q"}))).unwrap();
        assert_eq!(u.soft_quota, None);
        assert!(parse_update("a", &obj(json!({}))).is_err());
    }

    #[test]
    fn list_entry_keys() {
        let v = FileStore::default_store().render_list(
            Usage {
                count: 2,
                bytes: 10,
            },
            7,
        );
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "availableSpaceInBytes",
                "blobCount",
                "name",
                "softQuota",
                "totalSizeInBytes",
                "type",
                "unavailable"
            ]
        );
        assert_eq!(v["type"], "File");
        assert_eq!(v["blobCount"], 2);
    }

    #[test]
    fn roots() {
        assert_eq!(store_root("/data", "b"), PathBuf::from("/data/b"));
        // M6: an absolute path outside the data directory and the operator
        // roots is confined under the data directory.
        assert_eq!(
            store_root_in("/data", "/abs/b", &[]),
            PathBuf::from("/data/abs/b")
        );
        assert_eq!(
            store_root_in("/data", "/abs/b", &[PathBuf::from("/abs")]),
            PathBuf::from("/abs/b")
        );
        assert_eq!(
            store_root_in("/data", "/data/x", &[]),
            PathBuf::from("/data/x")
        );
        assert!(absolute_path_allowed("rel", &[]));
        assert!(!absolute_path_allowed("/etc/cron.d", &[]));
        assert!(!absolute_path_allowed(
            "/absolute",
            &[PathBuf::from("/abs")]
        ));
        assert!(available_space(FsPath::new("/definitely/not/here/x")) >= 0);
        #[cfg(unix)]
        assert!(available_space(FsPath::new("/tmp")) > 0);
    }

    #[test]
    fn cloud_validation() {
        let (_, b) = body_of(
            Cloud::S3
                .validate(&obj(json!({"name": "x"})), false)
                .unwrap_err(),
        );
        assert!(b[0]["id"]
            .as_str()
            .unwrap()
            .ends_with("arg0.bucketConfiguration"));
        assert_eq!(b[0]["message"], MUST_NOT_BE_NULL);
        let (_, b) = body_of(
            Cloud::S3
                .validate(
                    &obj(json!({"bucketConfiguration": {"bucket": {"region": "r"}}})),
                    false,
                )
                .unwrap_err(),
        );
        assert!(b[0]["id"]
            .as_str()
            .unwrap()
            .ends_with("bucketConfiguration.bucket.name"));
        assert!(Cloud::S3
            .validate(
                &obj(json!({"name": "s", "bucketConfiguration": {"bucket": {"name": "n"}}})),
                false
            )
            .is_ok());
        // `{}`: both the configuration and the name are missing (127).
        let (_, b) = body_of(Cloud::S3.validate(&obj(json!({})), false).unwrap_err());
        let ids: Vec<&str> = b
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids.len(), 2);
        assert!(ids[0].ends_with("arg0.bucketConfiguration"));
        assert!(ids[1].ends_with("arg0.name"));
        // An update names the store in the path: no name entry.
        assert!(Cloud::S3
            .validate(
                &obj(json!({"bucketConfiguration": {"bucket": {"name": "n"}}})),
                true
            )
            .is_ok());
        for c in ["Bad_Name", "ab", &"a".repeat(64)] {
            let (_, b) = body_of(
                Cloud::Azure
                    .validate(
                        &obj(json!({"bucketConfiguration": {"containerName": c}})),
                        false,
                    )
                    .unwrap_err(),
            );
            assert_eq!(b[0]["message"], AZURE_CONTAINER);
        }
        assert!(valid_container("nr-c"));
        assert!(Cloud::Google
            .validate(&obj(json!({"bucketConfiguration": {}})), true)
            .is_ok());
        let (s, b) = body_of(Cloud::S3.update_unknown("q"));
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(
            b,
            json!([{"id": "name", "message": "No S3 blob store called 'q'"}])
        );
        let (s, b) = body_of(Cloud::Azure.update_unknown("q"));
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(b[0]["message"], "No Azure blob store called 'q'");
        let (s, b) = body_of(Cloud::Google.update_unknown("q"));
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(
            b,
            json!({"id": "*", "message": "Unable to find Google Cloud Storage 'q' blobstore"})
        );
    }

    #[test]
    fn routes_build() {
        let _ = routes();
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // a bounded, in-memory test body
    fn extras_shapes() {
        let r = json_typed_text(StatusCode::NOT_FOUND, BLOB_STORE_NOT_FOUND);
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(r.headers()["content-type"], "application/json");
        let b = futures::executor::block_on(axum::body::to_bytes(r.into_body(), 1024)).unwrap();
        assert_eq!(&b[..], BLOB_STORE_NOT_FOUND.as_bytes());

        let (st, v) = body_of(group_read_answer("default", true));
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(
            v,
            json!({"id":"*","message":"\"Unable to read non-group blob store configuration (type was File)\""})
        );
        let (st, v) = body_of(group_read_answer("x", false));
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(
            v,
            json!({"id":"*","message":"Unable to find Group 'x' blobstore"})
        );

        let (st, v) = body_of(group_licence_answer(GroupOp::Create));
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(
            v,
            json!({"id":"*","message": format!("\"{GROUP_LICENCE}\"")})
        );
        let (st, v) = body_of(group_licence_answer(GroupOp::Update));
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(v, json!([{"id":"*","message": GROUP_LICENCE}]));
    }
}
