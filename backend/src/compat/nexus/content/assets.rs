//! Nexus assets over the native artifacts (N3.1): `GET /v1/assets?repository`,
//! `GET|DELETE /v1/assets/{id}` (REQ-NEXUS-CONTENT-001, 002, 003).
//!
//! An asset is a live native artifact row. Its id is [`ids::encode`] of the
//! repository name and the artifact id. The digests the native row lacks
//! (always sha512, sometimes md5/sha1) are hashed from the stored blob once
//! and cached in `nexus_asset_extra` (migration 620), keyed to the sha256 they
//! were computed for; the uploader's address is recorded there by the content
//! dispatcher after a successful `PUT` ([`record_upload`]).

use arsenal_store::StorePool;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::base_url::NexusBaseUrl;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::ids;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::{browse, handlers};
use crate::compat::nexus::security::selectors::{self, PathFilter};
use crate::compat::nexus::system::webhooks;
use crate::services::artifact_service::ArtifactService;

/// Items per page of `/v1/assets` and `/v1/components` (Nexus pages by 10).
pub const PAGE: usize = 10;

/// `?repository=&continuationToken=` of the two listings.
#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    pub repository: Option<String>,
    #[serde(rename = "continuationToken")]
    pub continuation_token: Option<String>,
}

/// One live native artifact with everything an asset document shows.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct AssetRow {
    pub id: Uuid,
    pub path: String,
    pub name: String,
    pub version: Option<String>,
    pub size_bytes: i64,
    pub checksum_sha256: String,
    pub checksum_md5: Option<String>,
    pub checksum_sha1: Option<String>,
    pub checksum_sha512: Option<String>,
    pub content_type: String,
    pub storage_key: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub uploader: Option<String>,
    pub uploader_ip: Option<String>,
    pub last_downloaded: Option<DateTime<Utc>>,
    /// The format object, when it is computed outside the native row
    /// (docker/oci: from the manifest and its config blob).
    #[store(skip)]
    pub attributes: Option<Value>,
    /// Searchable fields beyond the format object (a PyPI upload's form:
    /// `pypi.keywords`, `pypi.summary`, ...).
    #[store(skip)]
    pub search_attributes: Option<Value>,
    /// An asset with no native `artifacts` row (a docker blob, a manifest by
    /// digest): its missing digests are cached by sha256 in
    /// `nexus_docker_digests`, not in `nexus_asset_extra`.
    #[store(skip)]
    pub content_addressed: bool,
}

impl AssetRow {
    /// The path below the repository, with its leading `/`.
    pub fn nexus_path(&self) -> String {
        format!("/{}", self.path.trim_start_matches('/'))
    }

    fn digests_missing(&self) -> bool {
        [
            &self.checksum_md5,
            &self.checksum_sha1,
            &self.checksum_sha512,
        ]
        .iter()
        .any(|d| d.as_deref().map(str::trim).unwrap_or("").is_empty())
    }
}

/// The repository facts every asset document of it repeats.
#[derive(Debug, Clone)]
pub struct RepoFacts {
    pub name: String,
    pub format: String,
    pub blob_store: String,
}

impl RepoFacts {
    pub(crate) fn of(r: &handlers::Resolved) -> Self {
        Self {
            name: r.repo.key.clone(),
            format: r.format.clone(),
            blob_store: r.blob_store().to_string(),
        }
    }
}

/// Nexus's timestamp form, `2026-11-23T10:00:00.123+00:00`.
pub fn timestamp(at: &DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3f%:z").to_string()
}

fn digest(d: &Option<String>) -> Value {
    match d.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => json!(s),
        _ => Value::Null,
    }
}

/// The format object of an asset (`"raw":{}`, `"maven2":{...}`, ...).
pub fn format_attributes(format: &str, row: &AssetRow) -> Value {
    if let Some(a) = &row.attributes {
        return a.clone();
    }
    match format {
        "maven2" => match super::components::maven_coordinates(&row.nexus_path()) {
            Some(c) => {
                let mut m = json!({
                    "groupId": c.group,
                    "artifactId": c.artifact,
                    "version": c.version,
                    "extension": c.extension,
                });
                // `classifier` only when the file name has one.
                if let Some(classifier) = c.classifier {
                    m["classifier"] = json!(classifier);
                }
                m
            }
            None => json!({}),
        },
        "pypi" | "npm" | "nuget" | "helm" | "rubygems" | "conda" | "go" => json!({
            "name": row.name,
            "version": row.version.clone().unwrap_or_default(),
        }),
        _ => json!({}),
    }
}

/// The Nexus asset document of `row` (19 keys for raw).
pub fn render(base: &NexusBaseUrl, repo: &RepoFacts, row: &AssetRow) -> Value {
    let path = row.nexus_path();
    let mut doc = Map::new();
    doc.insert("downloadUrl".into(), json!(base.asset(&repo.name, &path)));
    doc.insert("path".into(), json!(path));
    doc.insert("id".into(), json!(ids::encode(&repo.name, row.id)));
    doc.insert("repository".into(), json!(repo.name));
    doc.insert("format".into(), json!(repo.format));
    doc.insert(
        "checksum".into(),
        json!({
            "sha1": digest(&row.checksum_sha1),
            "sha512": digest(&row.checksum_sha512),
            "sha256": row.checksum_sha256.trim(),
            "md5": digest(&row.checksum_md5),
        }),
    );
    let content_type = match repo.format.as_str() {
        "maven2" => super::maven::content_type(&path).map(str::to_string),
        "npm" if path.ends_with(".tgz") => Some("application/octet-stream".to_string()),
        _ => None,
    };
    doc.insert(
        "contentType".into(),
        json!(content_type.unwrap_or_else(|| row.content_type.clone())),
    );
    doc.insert("lastModified".into(), json!(timestamp(&row.updated_at)));
    doc.insert(
        "lastDownloaded".into(),
        row.last_downloaded
            .as_ref()
            .map(|t| json!(timestamp(t)))
            .unwrap_or(Value::Null),
    );
    doc.insert("uploader".into(), json!(row.uploader));
    doc.insert(
        "uploaderIp".into(),
        json!(row.uploader_ip.clone().unwrap_or_default()),
    );
    doc.insert("fileSize".into(), json!(row.size_bytes));
    doc.insert("blobCreated".into(), json!(timestamp(&row.created_at)));
    doc.insert("blobUpdated".into(), json!(timestamp(&row.updated_at)));
    doc.insert("blobStoreName".into(), json!(repo.blob_store));
    doc.insert(
        "blobRef".into(),
        json!(format!(
            "{}@{}@{}",
            repo.blob_store,
            row.id,
            row.created_at.format("%Y-%m-%dT%H:%M")
        )),
    );
    doc.insert("lastVerified".into(), Value::Null);
    doc.insert("registryUrl".into(), Value::Null);
    doc.insert(repo.format.clone(), format_attributes(&repo.format, row));
    Value::Object(doc)
}

/// An opaque continuation token for the item offset `offset`.
pub fn token_of(offset: usize) -> String {
    format!("{offset:032x}")
}

/// The offset behind a continuation token; a token this layer never issued
/// is the Siesta `400`.
pub fn offset_of(token: Option<&str>) -> Result<usize, NexusError> {
    match token {
        None | Some("") => Ok(0),
        Some(t) if t.len() == 32 => {
            usize::from_str_radix(t, 16).map_err(|_| NexusError::siesta(StatusCode::BAD_REQUEST))
        }
        Some(_) => Err(NexusError::siesta(StatusCode::BAD_REQUEST)),
    }
}

/// `{"items":[...],"continuationToken":...}` for the page at `offset` of
/// `total` items (`items` already cut to the page).
pub fn page(items: Vec<Value>, offset: usize, total: usize) -> Value {
    let next = offset + items.len();
    json!({
        "items": items,
        "continuationToken": if next < total { Value::String(token_of(next)) } else { Value::Null },
    })
}

/// The asset query, `concat!`ed with its `WHERE` clause (static SQL).
macro_rules! asset_select {
    ($where:literal) => {
        concat!(
            r#"
    SELECT a.id, a.path, a.name, a.version, a.size_bytes, a.checksum_sha256,
           CASE WHEN x.digests_for = a.checksum_sha256 OR a.checksum_md5 IS NOT NULL
                THEN COALESCE(NULLIF(btrim(a.checksum_md5), ''), x.checksum_md5) END AS checksum_md5,
           CASE WHEN x.digests_for = a.checksum_sha256 OR a.checksum_sha1 IS NOT NULL
                THEN COALESCE(NULLIF(btrim(a.checksum_sha1), ''), x.checksum_sha1) END AS checksum_sha1,
           CASE WHEN x.digests_for = a.checksum_sha256 THEN x.checksum_sha512 END AS checksum_sha512,
           a.content_type, a.storage_key, a.created_at, a.updated_at,
           u.username AS uploader, x.uploader_ip,
           (SELECT max(d.downloaded_at) FROM download_statistics d
             WHERE d.artifact_id = a.id) AS last_downloaded
    FROM artifacts a
    LEFT JOIN users u ON u.id = a.uploaded_by
    LEFT JOIN nexus_asset_extra x ON x.artifact_id = a.id
"#,
            $where
        )
    };
}

/// Every live asset of `repository_id`, by path.
pub async fn rows(db: &StorePool, repository_id: Uuid) -> arsenal_store::Result<Vec<AssetRow>> {
    super::proxy::mirror_cached(db, repository_id).await;
    arsenal_store::query_as::<_, AssetRow>(asset_select!(
        "WHERE a.repository_id = $1 AND a.is_deleted = false ORDER BY a.path, a.id"
    ))
    .bind(repository_id)
    .fetch_all(db)
    .await
}

/// The live asset `id` of `repository_id`.
pub async fn row(
    db: &StorePool,
    repository_id: Uuid,
    id: Uuid,
) -> arsenal_store::Result<Option<AssetRow>> {
    super::proxy::mirror_cached(db, repository_id).await;
    arsenal_store::query_as::<_, AssetRow>(asset_select!(
        "WHERE a.repository_id = $1 AND a.id = $2 AND a.is_deleted = false"
    ))
    .bind(repository_id)
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Every live asset of `r` in Nexus form (PyPI paths below `packages/`,
/// with the hosted wheel sidecars).
pub(crate) async fn nexus_rows(
    state: &SharedState,
    r: &handlers::Resolved,
) -> arsenal_store::Result<Vec<AssetRow>> {
    let all = rows(&state.db, r.repo.id).await?;
    Ok(if r.format == "pypi" {
        super::pypi::asset_rows(state, r, all).await
    } else if r.format == "nuget" {
        super::nuget::asset_rows(&state.db, all).await
    } else if super::docker::is_docker(&r.format) {
        super::docker_assets::asset_rows(state, r, all).await?
    } else if r.format == "npm" {
        all.into_iter().map(npm_row).collect()
    } else if r.format == "rubygems" {
        all.into_iter().map(gem_row).collect()
    } else if r.format == "apt" && r.kind == NexusType::Hosted {
        all.into_iter().map(deb_row).collect()
    } else if r.format == "helm" {
        super::helm_hosted::asset_rows(&state.db, all).await
    } else if r.format == "go" && r.kind == NexusType::Hosted {
        super::go_hosted::asset_rows(&state.db, r.repo.id, all).await
    } else if r.format == "yum" && r.kind == NexusType::Hosted {
        super::yum_hosted::asset_rows(&state.db, all).await
    } else {
        all
    })
}

/// The live asset `id` of `r` in Nexus form.
pub(crate) async fn nexus_row(
    state: &SharedState,
    r: &handlers::Resolved,
    id: Uuid,
) -> arsenal_store::Result<Option<AssetRow>> {
    if super::docker::is_docker(&r.format) || (r.format == "go" && r.kind == NexusType::Hosted) {
        // Blobs and by-digest manifests (go: `.info`, `@v/list`, `@latest`)
        // have no native row of their own.
        return Ok(nexus_rows(state, r).await?.into_iter().find(|a| a.id == id));
    }
    let mut found = row(&state.db, r.repo.id, id).await?;
    if r.format == "pypi" {
        if let Some(a) = found.as_mut() {
            a.path = super::pypi::asset_path(&a.path);
        }
    }
    if r.format == "npm" {
        found = found.map(npm_row);
    }
    if r.format == "rubygems" {
        found = found.map(gem_row);
    }
    if r.format == "apt" && r.kind == NexusType::Hosted {
        found = found.map(deb_row);
    }
    if r.format == "helm" {
        if let Some(a) = found.take() {
            found = super::helm_hosted::asset_rows(&state.db, vec![a])
                .await
                .pop();
        }
    }
    if r.format == "nuget" {
        if let Some(a) = found.take() {
            found = super::nuget::asset_rows(&state.db, vec![a]).await.pop();
        }
    }
    if r.format == "yum" && r.kind == NexusType::Hosted {
        if let Some(a) = found.take() {
            found = super::yum_hosted::asset_rows(&state.db, vec![a])
                .await
                .pop();
        }
    }
    Ok(found)
}

/// An npm tarball row at its Nexus path (`<pkg>/-/<file>`).
fn npm_row(mut row: AssetRow) -> AssetRow {
    if let Some(p) = super::npm_doc::asset_path(&row.path) {
        row.path = p;
    }
    row
}

/// A gem row at its Nexus path (`gems/<file>`).
fn gem_row(mut row: AssetRow) -> AssetRow {
    if let Some(p) = super::rubygems_hosted::nexus_path(&row.path) {
        row.path = p;
    }
    row
}

/// A hosted apt package row at its Nexus pool path (`pool/<l>/<name>/<file>`).
fn deb_row(mut row: AssetRow) -> AssetRow {
    if let Some(p) = super::apt_hosted::nexus_path(&row.path) {
        row.path = p;
    }
    row
}

/// The md5, sha1 and sha512 hex digests of a byte stream.
#[derive(Default)]
pub struct Digests {
    md5: md5::Md5,
    sha1: sha1::Sha1,
    sha512: sha2::Sha512,
}

impl Digests {
    pub fn update(&mut self, chunk: &[u8]) {
        use sha2::Digest;
        self.md5.update(chunk);
        self.sha1.update(chunk);
        self.sha512.update(chunk);
    }

    pub fn finish(self) -> (String, String, String) {
        use sha2::Digest;
        (
            hex::encode(self.md5.finalize()),
            hex::encode(self.sha1.finalize()),
            hex::encode(self.sha512.finalize()),
        )
    }
}

/// Fills the digests `rows` lack from their stored blobs and caches them.
/// A blob that cannot be read leaves the digest `null` (logged).
pub(crate) async fn complete(state: &SharedState, r: &handlers::Resolved, rows: &mut [AssetRow]) {
    if !rows.iter().any(AssetRow::digests_missing) {
        return;
    }
    let storage = match state.storage_for_repo(&r.repo.storage_location()) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(repo = %r.repo.key, error = %e, "nexus assets: storage unavailable");
            return;
        }
    };
    for row in rows.iter_mut().filter(|r| r.digests_missing()) {
        if row.content_addressed && cached_digests(&state.db, row).await {
            continue;
        }
        let mut stream = match storage.get_stream(&row.storage_key).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(artifact = %row.id, error = %e, "nexus assets: blob unreadable");
                continue;
            }
        };
        let mut d = Digests::default();
        let mut failed = false;
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(c) => d.update(&c),
                Err(e) => {
                    tracing::warn!(artifact = %row.id, error = %e, "nexus assets: blob read failed");
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            continue;
        }
        let (md5, sha1, sha512) = d.finish();
        let cached = if row.content_addressed {
            arsenal_store::query(
                "INSERT INTO nexus_docker_digests \
                   (sha256, checksum_md5, checksum_sha1, checksum_sha512) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT (sha256) DO NOTHING",
            )
            .bind(row.checksum_sha256.trim())
            .bind(&md5)
            .bind(&sha1)
            .bind(&sha512)
            .execute(&state.db)
            .await
        } else {
            arsenal_store::query(
                "INSERT INTO nexus_asset_extra \
               (artifact_id, digests_for, checksum_md5, checksum_sha1, checksum_sha512) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (artifact_id) DO UPDATE SET digests_for = EXCLUDED.digests_for, \
               checksum_md5 = EXCLUDED.checksum_md5, checksum_sha1 = EXCLUDED.checksum_sha1, \
               checksum_sha512 = EXCLUDED.checksum_sha512, updated_at = NOW()",
            )
            .bind(row.id)
            .bind(row.checksum_sha256.trim())
            .bind(&md5)
            .bind(&sha1)
            .bind(&sha512)
            .execute(&state.db)
            .await
        };
        if let Err(e) = cached {
            tracing::warn!(artifact = %row.id, error = %e, "nexus assets: digest cache write failed");
        }
        let keep = |native: &Option<String>, computed: String| match native.as_deref() {
            Some(s) if !s.trim().is_empty() => native.clone(),
            _ => Some(computed),
        };
        row.checksum_md5 = keep(&row.checksum_md5, md5);
        row.checksum_sha1 = keep(&row.checksum_sha1, sha1);
        row.checksum_sha512 = Some(sha512);
    }
}

/// Fills the digests of the content-addressed `row` from
/// `nexus_docker_digests`; whether they were cached.
async fn cached_digests(db: &StorePool, row: &mut AssetRow) -> bool {
    let hit = arsenal_store::query_as::<_, (String, String, String)>(
        "SELECT checksum_md5, checksum_sha1, checksum_sha512 FROM nexus_docker_digests \
         WHERE sha256 = $1",
    )
    .bind(row.checksum_sha256.trim())
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match hit {
        Some((md5, sha1, sha512)) => {
            row.checksum_md5 = Some(md5);
            row.checksum_sha1 = Some(sha1);
            row.checksum_sha512 = Some(sha512);
            true
        }
        None => false,
    }
}

/// Records the uploading client's address on the asset now at `path` of
/// `repository_id` (called by the dispatcher after a successful `PUT`).
pub async fn record_upload(db: &StorePool, repository_id: Uuid, path: &str, ip: Option<String>) {
    let Some(ip) = ip else { return };
    let bare = path.trim_start_matches('/');
    let done = arsenal_store::query(
        "INSERT INTO nexus_asset_extra (artifact_id, uploader_ip) \
         SELECT id, $3 FROM artifacts \
          WHERE repository_id = $1 AND path IN ($2, '/' || $2) AND is_deleted = false \
         ON CONFLICT (artifact_id) DO UPDATE SET uploader_ip = EXCLUDED.uploader_ip, \
           updated_at = NOW()",
    )
    .bind(repository_id)
    .bind(bare)
    .bind(ip)
    .execute(db)
    .await;
    if let Err(e) = done {
        tracing::warn!(path = %bare, error = %e, "nexus assets: uploader address not recorded");
    }
}

pub(crate) fn db_err(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// The repository named by `?repository=` and the assets of it the caller
/// sees: missing → Siesta `422`, unknown → `404`, neither browsable nor
/// readable → `403` (REQ-NEXUS-SECURITY-023) unless a content-selector
/// privilege grants browse or read, which limits the listing to the assets
/// its selector matches (REQ-NEXUS-SECURITY-024).
pub(crate) async fn listed_repository(
    state: &SharedState,
    user: &NexusUser,
    authz: &Authz,
    q: &ListQuery,
) -> Result<(handlers::Resolved, PathFilter), Response> {
    let Some(name) = q.repository.as_deref().filter(|n| !n.is_empty()) else {
        return Err(NexusError::siesta(StatusCode::UNPROCESSABLE_ENTITY).into_response());
    };
    match browse::resolve_hiding(state, user, authz, name, "browse", StatusCode::FORBIDDEN).await {
        Ok(r) => Ok((r, PathFilter::all())),
        Err(resp) if resp.status() == StatusCode::FORBIDDEN => {
            let Ok(Some(r)) = handlers::find(state, name).await else {
                return Err(resp);
            };
            let perms = authz
                .permissions_of(&NexusPrincipal::User(user.0.clone()))
                .await;
            let sels = selectors::granted(
                &state.db,
                &perms,
                &r.format,
                &r.repo.key,
                &["browse", "read"],
            )
            .await;
            if sels.is_empty() {
                Err(resp)
            } else {
                Ok((r, PathFilter::selected(sels)))
            }
        }
        Err(resp) => Err(resp),
    }
}

/// The repository and native row behind an id path parameter, if the caller
/// may `action` it: undecodable → `422`, unknown / unreadable → `404`.
pub(crate) async fn by_id(
    state: &SharedState,
    user: &NexusUser,
    authz: &Authz,
    token: &str,
    action: &str,
) -> Result<(handlers::Resolved, Uuid), Response> {
    let (name, id) = ids::decode_param(token).map_err(IntoResponse::into_response)?;
    let r = browse::resolve(state, user, authz, &name, action).await?;
    Ok((r, id))
}

/// The webhook view of asset `id` at `path` of `r`.
pub(crate) fn asset_ref(
    r: &handlers::Resolved,
    id: Uuid,
    path: &str,
    storage_key: String,
) -> webhooks::AssetRef {
    webhooks::AssetRef {
        repo: r.repo.key.clone(),
        format: r.format.clone(),
        blob_store: r.blob_store().to_string(),
        id,
        path: format!("/{}", path.trim_start_matches('/')),
        storage_key,
    }
}

/// Soft-deletes the native artifacts `targets` on behalf of `user`; the
/// asset events go out per deleted row (REQ-NEXUS-SYSTEM-045/046).
pub(crate) async fn delete_rows(
    state: &SharedState,
    r: &handlers::Resolved,
    user: &NexusUser,
    targets: &[Uuid],
) -> Result<(), Response> {
    let storage = state
        .storage_for_repo(&r.repo.storage_location())
        .map_err(|e| NexusError::from(e).into_response())?;
    let service = ArtifactService::new(state.db.clone(), storage);
    // The lifecycle guard holds on Nexus deletes too: nothing is deleted
    // when one target was promoted into a release bundle.
    for id in targets {
        if let Ok(Some(a)) = row(&state.db, r.repo.id, *id).await {
            if let Some(e) = crate::compat::lifecycle::guard::refusal(
                &state.db,
                &r.repo.key,
                &a.path,
                &axum::http::Method::DELETE,
            )
            .await
            {
                return Err(NexusError::plain(e.status, e.messages.join("; ")).into_response());
            }
        }
    }
    for id in targets {
        let gone = row(&state.db, r.repo.id, *id)
            .await
            .ok()
            .flatten()
            .map(|a| asset_ref(r, a.id, &a.path, a.storage_key));
        if let Some(a) = &gone {
            webhooks::asset_deleting(a);
        }
        service
            .delete_by(*id, Some(&user.0))
            .await
            .map_err(|e| NexusError::from(e).into_response())?;
        if let Some(a) = gone {
            webhooks::asset_deleted(a);
        }
    }
    Ok(())
}

/// `GET /v1/assets?repository=<name>[&continuationToken=]` (REQ-NEXUS-CONTENT-001).
pub async fn list(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    Query(q): Query<ListQuery>,
) -> Response {
    let (r, filter) = match listed_repository(&state, &user, &authz, &q).await {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    let offset = match offset_of(q.continuation_token.as_deref()) {
        Ok(o) => o,
        Err(e) => return e.into_response(),
    };
    let mut all = match nexus_rows(&state, &r).await {
        Ok(rows) => rows,
        Err(e) => return db_err(e),
    };
    all.retain(|a| filter.keeps(&r.format, &a.nexus_path()));
    let total = all.len();
    let mut slice: Vec<AssetRow> = all.into_iter().skip(offset).take(PAGE).collect();
    complete(&state, &r, &mut slice).await;
    let facts = RepoFacts::of(&r);
    let items = slice.iter().map(|a| render(&base, &facts, a)).collect();
    Json(page(items, offset, total)).into_response()
}

/// `GET /v1/assets/{id}` (REQ-NEXUS-CONTENT-002).
pub async fn get(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    Path(token): Path<String>,
) -> Response {
    let (r, id) = match by_id(&state, &user, &authz, &token, "browse").await {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    let mut found = match nexus_row(&state, &r, id).await {
        Ok(Some(row)) => vec![row],
        Ok(None) => return NexusError::siesta(StatusCode::NOT_FOUND).into_response(),
        Err(e) => return db_err(e),
    };
    complete(&state, &r, &mut found).await;
    Json(render(&base, &RepoFacts::of(&r), &found[0])).into_response()
}

/// `DELETE /v1/assets/{id}` → `204` (REQ-NEXUS-CONTENT-003).
pub async fn delete(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(token): Path<String>,
) -> Response {
    let (r, id) = match by_id(&state, &user, &authz, &token, "delete").await {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    match row(&state.db, r.repo.id, id).await {
        Ok(Some(_)) => {}
        Ok(None) => return NexusError::siesta(StatusCode::NOT_FOUND).into_response(),
        Err(e) => return db_err(e),
    }
    match delete_rows(&state, &r, &user, &[id]).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(resp) => resp,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn row(path: &str) -> AssetRow {
        let at = DateTime::parse_from_rfc3339("2026-11-23T10:11:12.345Z")
            .unwrap()
            .with_timezone(&Utc);
        AssetRow {
            id: Uuid::parse_str("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap(),
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            version: None,
            size_bytes: 4,
            checksum_sha256: "a".repeat(64),
            checksum_md5: Some("b".repeat(32)),
            checksum_sha1: Some("c".repeat(40)),
            checksum_sha512: Some("d".repeat(128)),
            content_type: "text/plain".into(),
            storage_key: "k".into(),
            created_at: at,
            updated_at: at,
            uploader: Some("admin".into()),
            uploader_ip: Some("127.0.0.1".into()),
            last_downloaded: None,
            attributes: None,
            search_attributes: None,
            content_addressed: false,
        }
    }

    pub(crate) fn facts(format: &str) -> RepoFacts {
        RepoFacts {
            name: "r".into(),
            format: format.into(),
            blob_store: "default".into(),
        }
    }

    pub(crate) fn base() -> NexusBaseUrl {
        NexusBaseUrl("http://h:1".into())
    }

    #[test]
    fn a_raw_asset_has_exactly_the_nineteen_keys() {
        let doc = render(&base(), &facts("raw"), &row("dir/one.txt"));
        let mut keys: Vec<_> = doc.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "blobCreated",
                "blobRef",
                "blobStoreName",
                "blobUpdated",
                "checksum",
                "contentType",
                "downloadUrl",
                "fileSize",
                "format",
                "id",
                "lastDownloaded",
                "lastModified",
                "lastVerified",
                "path",
                "raw",
                "registryUrl",
                "repository",
                "uploader",
                "uploaderIp"
            ]
        );
        assert_eq!(doc["path"], "/dir/one.txt");
        assert_eq!(doc["downloadUrl"], "http://h:1/repository/r/dir/one.txt");
        assert_eq!(doc["raw"], json!({}));
        assert_eq!(doc["checksum"]["sha512"], "d".repeat(128));
        assert_eq!(doc["lastModified"], "2026-11-23T10:11:12.345+00:00");
        assert!(doc["blobRef"]
            .as_str()
            .unwrap()
            .starts_with("default@0f8fad5b-d9cb-469f-a165-70867728950e@2026-"));
        assert_eq!(
            ids::decode(doc["id"].as_str().unwrap()).unwrap(),
            ("r".to_string(), row("x").id)
        );
    }

    #[test]
    fn a_leading_slash_is_not_doubled_and_missing_digests_are_null() {
        let mut a = row("/a.txt");
        a.checksum_md5 = Some("  ".into());
        a.uploader_ip = None;
        let doc = render(&base(), &facts("raw"), &a);
        assert_eq!(doc["path"], "/a.txt");
        assert_eq!(doc["checksum"]["md5"], Value::Null);
        assert_eq!(doc["uploaderIp"], "");
        assert!(a.digests_missing());
        assert!(!row("a").digests_missing());
    }

    #[test]
    fn maven_assets_carry_their_coordinates() {
        let doc = render(
            &base(),
            &facts("maven2"),
            &row("org/ex/lib/1.0/lib-1.0-sources.jar"),
        );
        assert_eq!(doc["maven2"]["groupId"], "org.ex");
        assert_eq!(doc["maven2"]["artifactId"], "lib");
        assert_eq!(doc["maven2"]["classifier"], "sources");
        assert_eq!(doc["maven2"]["extension"], "jar");
        let plain = render(
            &base(),
            &facts("maven2"),
            &row("org/ex/lib/1.0/lib-1.0.jar"),
        );
        assert!(plain["maven2"].get("classifier").is_none());
        let pom = render(
            &base(),
            &facts("maven2"),
            &row("org/ex/lib/1.0/lib-1.0.pom"),
        );
        assert_eq!(pom["contentType"], "application/xml");
    }

    #[test]
    fn continuation_tokens_round_trip_and_garbage_is_a_400() {
        assert_eq!(offset_of(None).unwrap(), 0);
        assert_eq!(offset_of(Some(&token_of(20))).unwrap(), 20);
        for bad in ["x", "zz", &"g".repeat(32)] {
            assert_eq!(
                offset_of(Some(bad)).unwrap_err().status(),
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn a_single_page_has_a_null_token() {
        let p = page(vec![json!(1), json!(2)], 0, 2);
        assert_eq!(p["continuationToken"], Value::Null);
        let p = page(vec![json!(1); PAGE], 0, PAGE + 1);
        assert_eq!(p["continuationToken"], token_of(PAGE));
    }

    #[test]
    fn digests_match_the_reference_tools() {
        let mut d = Digests::default();
        d.update(b"one\n");
        let (md5, sha1, sha512) = d.finish();
        assert_eq!(md5, "5bbf5a52328e7439ae6e719dfe712200");
        assert_eq!(sha1, "c7059bb19433cc3cabaa6236c83d56668a843dd2");
        assert!(sha512.starts_with("07e41ccb166d21a5"));
        assert_eq!(sha512.len(), 128);
    }
}
