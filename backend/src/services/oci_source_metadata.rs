//! Source metadata preservation for migrated and imported OCI artifacts.
//!
//! Upstream registries and migration sources carry timestamps, labels,
//! annotations and properties that describe *when* an artifact was built or
//! last changed. Copying only the bytes (skopeo, native push) makes Arsenal
//! record the import time instead, which makes retention (the cleanup policy's
//! `criteriaLastBlobUpdated` is compared with `artifacts.created_at`) and
//! audits unreliable. This module:
//!
//! * parses the source timestamps an AQL/Nexus listing already hands the
//!   migration worker;
//! * extracts `created`, `config.Labels` and manifest annotations from OCI
//!   manifests and their config blobs (walking a bounded number of index
//!   children for multi-arch images);
//! * builds the `migration` properties document written to
//!   `artifact_metadata.properties`;
//! * backfills already-imported OCI artifacts from the config blobs stored in
//!   Arsenal, updating `created_at`, the immutable origin (`hosted` ->
//!   `migration`, allowed by the trigger's one-way backfill transition) and
//!   the metadata document.
//!
//! The effective `created_at` for a migrated artifact is the OCI config
//! `created` timestamp when present (the build time), falling back to the
//! source listing's `created`, then `modified`/`lastModified`. For non-OCI
//! artifacts the source listing's timestamps are used. `updated_at` keeps the
//! import time; source timestamps are preserved verbatim in the metadata
//! document as well.

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use chrono::{DateTime, Datelike, NaiveDateTime, Utc};
use futures::StreamExt;
use serde::Serialize;
use serde_json::{json, Map, Value};
use utoipa::ToSchema;
use uuid::Uuid;

use arsenal_store::{StoreConnection, StorePool};

use crate::services::artifact_origin::{normalize_upstream_url, ArtifactOrigin};
use crate::services::source_registry::{
    is_valid_oci_digest, ArtifactByteStream, OciContentKind, SourceRegistry,
};
use crate::storage::{StorageBackend, StorageLocation, StorageRegistry};

/// Key under `artifact_metadata.properties` that holds the source document.
pub const MIGRATION_METADATA_KEY: &str = "migration";

/// Maximum OCI config JSON we will buffer while reading source/stored blobs.
/// Real image configs are a few KiB; the cap keeps a corrupt or hostile blob
/// from exhausting memory.
pub const MAX_OCI_CONFIG_BYTES: usize = 4 * 1024 * 1024;

/// Maximum number of child manifests followed for a multi-arch index.
pub const MAX_OCI_CHILD_MANIFESTS: usize = 16;

/// Timestamps a migration source reports for one artifact item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceTimes {
    pub created: Option<DateTime<Utc>>,
    pub modified: Option<DateTime<Utc>>,
}

impl SourceTimes {
    /// Parse the source listing's `created` and `modified`/`lastModified`
    /// fields. Unparseable or implausible values are discarded rather than
    /// failing the transfer.
    pub fn parse(created: Option<&str>, modified: Option<&str>) -> Self {
        Self {
            created: created.and_then(parse_timestamp),
            modified: modified.and_then(parse_timestamp),
        }
    }
}

/// What an OCI manifest body tells us about its referenced content.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OciManifestInfo {
    pub config_digest: Option<String>,
    pub child_digests: Vec<String>,
    pub annotations: Option<Value>,
}

/// The source-side metadata extracted from an OCI image config blob.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OciConfigInfo {
    pub created: Option<DateTime<Utc>>,
    pub labels: Option<Value>,
}

/// Metadata resolved from an OCI manifest and, for an index, its children.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResolvedOciMetadata {
    pub config_created: Option<DateTime<Utc>>,
    pub labels: Option<Value>,
    pub annotations: Option<Value>,
}

impl ResolvedOciMetadata {
    pub fn merge_config(&mut self, config: OciConfigInfo) {
        if let Some(created) = config.created {
            self.config_created = Some(match self.config_created {
                Some(prev) if prev > created => prev,
                _ => created,
            });
        }
        if self.labels.is_none() {
            self.labels = config.labels;
        }
    }
}

/// Parse an RFC 3339 timestamp from a source listing or OCI config. A bare
/// `YYYY-MM-DDTHH:MM:SS` without zone is treated as UTC. Values before 2000 or
/// more than a day in the future are rejected so a bogus source field cannot
/// backdate or postdate retention.
pub fn parse_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let parsed = DateTime::parse_from_rfc3339(text)
        .map(|dt| dt.with_timezone(&Utc))
        .or_else(|_| {
            NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S")
                .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S"))
                .map(|naive| naive.and_utc())
        })
        .ok()?;
    let now = Utc::now();
    if parsed.year() < 2000 || parsed > now + chrono::Duration::days(1) {
        return None;
    }
    Some(parsed)
}

fn non_empty_object(value: Option<&Value>) -> Option<Value> {
    value
        .filter(|v| v.as_object().is_some_and(|map| !map.is_empty()))
        .cloned()
}

/// Extract the config descriptor, child manifests and annotations from an OCI
/// image manifest or image index. Returns `None` when the body is not JSON.
pub fn parse_oci_manifest(body: &[u8]) -> Option<OciManifestInfo> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let config_digest = value
        .pointer("/config/digest")
        .and_then(Value::as_str)
        .map(str::to_string);
    let child_digests = value
        .get("manifests")
        .and_then(Value::as_array)
        .map(|children| {
            children
                .iter()
                .filter_map(|child| child.get("digest").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let annotations = non_empty_object(value.get("annotations"));
    Some(OciManifestInfo {
        config_digest,
        child_digests,
        annotations,
    })
}

/// Extract `created` and `config.Labels` from an OCI image config blob.
pub fn parse_oci_config(body: &[u8]) -> Option<OciConfigInfo> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let created = value
        .get("created")
        .and_then(Value::as_str)
        .and_then(parse_timestamp);
    let labels = non_empty_object(value.pointer("/config/Labels"));
    Some(OciConfigInfo { created, labels })
}

async fn collect_stream_capped(mut stream: ArtifactByteStream, cap: usize) -> Option<Bytes> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if out.len().saturating_add(chunk.len()) > cap {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    Some(Bytes::from(out))
}

/// Resolve OCI metadata from the migration source. Config blobs are fetched by
/// digest from the source registry; a multi-arch index follows up to
/// [`MAX_OCI_CHILD_MANIFESTS`] child manifests. Any fetch/parse failure
/// degrades to no metadata rather than failing the artifact transfer.
pub async fn resolve_source_oci_metadata(
    client: &dyn SourceRegistry,
    repo_key: &str,
    image: &str,
    manifest_body: &[u8],
) -> ResolvedOciMetadata {
    let Some(info) = parse_oci_manifest(manifest_body) else {
        return ResolvedOciMetadata::default();
    };
    let mut resolved = ResolvedOciMetadata {
        annotations: info.annotations.clone(),
        ..ResolvedOciMetadata::default()
    };
    if let Some(config_digest) = info.config_digest {
        if is_valid_oci_digest(&config_digest) {
            if let Ok(stream) = client
                .download_oci_content_stream(repo_key, image, &config_digest, OciContentKind::Blob)
                .await
            {
                if let Some(body) = collect_stream_capped(stream, MAX_OCI_CONFIG_BYTES).await {
                    if let Some(config) = parse_oci_config(&body) {
                        resolved.merge_config(config);
                    }
                }
            }
        }
        return resolved;
    }
    for child in info
        .child_digests
        .iter()
        .take(MAX_OCI_CHILD_MANIFESTS)
        .filter(|digest| is_valid_oci_digest(digest))
    {
        let Ok(stream) = client
            .download_oci_content_stream(repo_key, image, child, OciContentKind::Manifest)
            .await
        else {
            continue;
        };
        let Some(child_body) = collect_stream_capped(
            stream,
            crate::services::oci_manifest_refs_backfill::MAX_INDEX_MANIFEST_BYTES,
        )
        .await
        else {
            continue;
        };
        let Some(child_info) = parse_oci_manifest(&child_body) else {
            continue;
        };
        if let Some(config_digest) = child_info.config_digest {
            if is_valid_oci_digest(&config_digest) {
                if let Ok(stream) = client
                    .download_oci_content_stream(
                        repo_key,
                        image,
                        &config_digest,
                        OciContentKind::Blob,
                    )
                    .await
                {
                    if let Some(body) = collect_stream_capped(stream, MAX_OCI_CONFIG_BYTES).await {
                        if let Some(config) = parse_oci_config(&body) {
                            resolved.merge_config(config);
                        }
                    }
                }
            }
        }
    }
    resolved
}

/// Input for the `migration` document stored in
/// `artifact_metadata.properties`.
#[derive(Debug, Clone, Default)]
pub struct MigrationMetadataInput {
    pub system: Option<String>,
    pub source_url: Option<String>,
    pub source_path: Option<String>,
    pub source_created_at: Option<DateTime<Utc>>,
    pub source_modified_at: Option<DateTime<Utc>>,
    pub oci_config_created: Option<DateTime<Utc>>,
    pub labels: Option<Value>,
    pub annotations: Option<Value>,
    pub properties: Option<Value>,
}

/// Build the JSON document stored under
/// `artifact_metadata.properties["migration"]`. Empty/None fields are omitted.
pub fn build_migration_metadata(input: &MigrationMetadataInput) -> Value {
    let mut map = Map::new();
    if let Some(system) = input
        .system
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("system".to_string(), json!(system));
    }
    if let Some(url) = input
        .source_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("source_url".to_string(), json!(normalize_upstream_url(url)));
    }
    if let Some(path) = input.source_path.as_deref().filter(|s| !s.is_empty()) {
        map.insert("source_path".to_string(), json!(path));
    }
    let insert_time = |map: &mut Map<String, Value>, key: &str, value: Option<DateTime<Utc>>| {
        if let Some(value) = value {
            map.insert(key.to_string(), json!(value.to_rfc3339()));
        }
    };
    insert_time(&mut map, "source_created_at", input.source_created_at);
    insert_time(&mut map, "source_modified_at", input.source_modified_at);
    insert_time(&mut map, "oci_config_created", input.oci_config_created);
    if let Some(labels) = non_empty_object(input.labels.as_ref()) {
        map.insert("labels".to_string(), labels);
    }
    if let Some(annotations) = non_empty_object(input.annotations.as_ref()) {
        map.insert("annotations".to_string(), annotations);
    }
    if let Some(properties) = non_empty_object(input.properties.as_ref()) {
        map.insert("properties".to_string(), properties);
    }
    Value::Object(map)
}

/// Whether the caller should use the OCI config `created` (build time) or the
/// source listing timestamps as the artifact's effective creation time.
pub fn effective_source_created_at(
    is_oci: bool,
    source: SourceTimes,
    oci_config_created: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    if is_oci {
        oci_config_created.or(source.created).or(source.modified)
    } else {
        source.created.or(source.modified)
    }
}

/// Merge `document` under `artifact_metadata.properties["migration"]`,
/// preserving any existing property keys. `existing` is the current
/// `properties` value (`None` when there is no metadata row yet).
pub fn merge_migration_properties(existing: Option<Value>, document: &Value) -> Value {
    let mut properties = match existing {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    properties.insert(MIGRATION_METADATA_KEY.to_string(), document.clone());
    Value::Object(properties)
}

/// Merge `document` under `artifact_metadata.properties["migration"]`.
/// `existing` is `Some` when the artifact already has an `artifact_metadata`
/// row; only its `properties` column is rewritten so format-specific
/// `metadata` is preserved.
pub async fn record_migration_metadata_with_existing(
    conn: &mut StoreConnection,
    artifact_id: Uuid,
    format: &str,
    document: &Value,
    existing: Option<Value>,
) -> arsenal_store::Result<()> {
    match existing {
        Some(existing) => {
            let properties = merge_migration_properties(Some(existing), document);
            arsenal_store::query(
                "UPDATE artifact_metadata SET properties = $2 WHERE artifact_id = $1",
            )
            .bind(artifact_id)
            .bind(properties)
            .execute(&mut *conn)
            .await?;
        }
        None => {
            let properties = merge_migration_properties(None, document);
            arsenal_store::query(
                "INSERT INTO artifact_metadata (artifact_id, format, metadata, properties) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(artifact_id)
            .bind(format)
            .bind(Value::Object(Map::new()))
            .bind(properties)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

/// Read the existing `artifact_metadata.properties` and merge `document` under
/// the `migration` key.
pub async fn record_migration_metadata(
    conn: &mut StoreConnection,
    artifact_id: Uuid,
    format: &str,
    document: &Value,
) -> arsenal_store::Result<()> {
    let existing: Option<Value> = arsenal_store::query_scalar(
        "SELECT properties FROM artifact_metadata WHERE artifact_id = $1",
    )
    .bind(artifact_id)
    .fetch_optional(&mut *conn)
    .await?;
    record_migration_metadata_with_existing(conn, artifact_id, format, document, existing).await
}

/// Options for the existing-artifact backfill.
#[derive(Debug, Clone, Default)]
pub struct BackfillOptions {
    /// Restrict to one repository key (optional).
    pub repository_key: Option<String>,
    /// Source system name recorded in the metadata document (e.g. `quay`).
    pub source_type: Option<String>,
    /// Source registry URL recorded in `origin.upstream_url` and metadata.
    pub source_url: Option<String>,
    /// Count candidates without writing anything.
    pub dry_run: bool,
    /// Number of concurrent storage reads.
    pub concurrency: usize,
    /// Number of artifact rows per DB transaction.
    pub batch_size: usize,
    /// Stop after this many candidate artifact rows (optional, for staging).
    pub limit: Option<usize>,
}

impl BackfillOptions {
    pub fn normalized(mut self) -> Self {
        self.concurrency = self.concurrency.clamp(1, 64);
        self.batch_size = self.batch_size.clamp(1, 1000);
        if self.source_url.is_some() {
            self.source_url = self
                .source_url
                .take()
                .filter(|url| !url.trim().is_empty())
                .map(|url| normalize_upstream_url(&url));
        }
        self
    }
}

/// Result of a backfill pass.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct BackfillReport {
    pub repositories_scanned: i64,
    pub artifacts_scanned: i64,
    pub artifacts_updated: i64,
    pub artifacts_with_created_at: i64,
    pub artifacts_skipped_already_metadata: i64,
    pub artifacts_skipped_no_metadata: i64,
    pub artifacts_skipped_origin: i64,
    pub artifacts_failed: i64,
    pub manifests_read: i64,
    pub configs_read: i64,
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
struct StoredOciMetadata {
    resolved: ResolvedOciMetadata,
    manifests_read: i64,
    configs_read: i64,
}

async fn read_stored_object(
    backend: &Arc<dyn StorageBackend>,
    key: &str,
    cap: usize,
) -> Option<Bytes> {
    match backend.get(key).await {
        Ok(body) if body.len() <= cap => Some(body),
        _ => None,
    }
}

async fn read_stored_config(
    blob_keys: &HashMap<String, String>,
    backend: &Arc<dyn StorageBackend>,
    digest: &str,
) -> Option<Bytes> {
    let storage_key = blob_keys.get(digest).cloned();
    let canonical = crate::api::handlers::oci_v2::blob_storage_key(digest);
    for key in [storage_key, Some(canonical)].into_iter().flatten() {
        if let Some(body) = read_stored_object(backend, &key, MAX_OCI_CONFIG_BYTES).await {
            return Some(body);
        }
    }
    None
}

async fn read_stored_manifest(
    manifest_keys: &HashMap<String, String>,
    backend: &Arc<dyn StorageBackend>,
    digest: &str,
) -> Option<Bytes> {
    let hex = digest.strip_prefix("sha256:").unwrap_or(digest);
    let mapped = manifest_keys.get(hex).cloned();
    let canonical = crate::api::handlers::oci_v2::manifest_storage_key(digest);
    for key in [mapped, Some(canonical)].into_iter().flatten() {
        if let Some(body) = read_stored_object(
            backend,
            &key,
            crate::services::oci_manifest_refs_backfill::MAX_INDEX_MANIFEST_BYTES,
        )
        .await
        {
            return Some(body);
        }
    }
    None
}

/// Resolve `created`, labels and annotations for an OCI manifest body already
/// stored in this repository. Config blobs are looked up via `oci_blobs` first
/// (migrated content may live under a non-canonical CAS key), then the
/// canonical digest key.
async fn resolve_stored_oci_metadata(
    blob_keys: &HashMap<String, String>,
    manifest_keys: &HashMap<String, String>,
    backend: &Arc<dyn StorageBackend>,
    manifest_body: &[u8],
) -> StoredOciMetadata {
    let Some(info) = parse_oci_manifest(manifest_body) else {
        return StoredOciMetadata {
            resolved: ResolvedOciMetadata::default(),
            manifests_read: 1,
            configs_read: 0,
        };
    };
    let mut resolved = ResolvedOciMetadata {
        annotations: info.annotations.clone(),
        ..ResolvedOciMetadata::default()
    };
    let mut manifests_read = 1i64;
    let mut configs_read = 0i64;

    if let Some(config_digest) = info.config_digest {
        if let Some(config_body) = read_stored_config(blob_keys, backend, &config_digest).await {
            configs_read += 1;
            if let Some(config) = parse_oci_config(&config_body) {
                resolved.merge_config(config);
            }
        }
    } else {
        for child in info
            .child_digests
            .iter()
            .take(MAX_OCI_CHILD_MANIFESTS)
            .filter(|digest| is_valid_oci_digest(digest))
        {
            let Some(child_body) = read_stored_manifest(manifest_keys, backend, child).await else {
                continue;
            };
            manifests_read += 1;
            let Some(child_info) = parse_oci_manifest(&child_body) else {
                continue;
            };
            if let Some(config_digest) = child_info.config_digest {
                if let Some(config_body) =
                    read_stored_config(blob_keys, backend, &config_digest).await
                {
                    configs_read += 1;
                    if let Some(config) = parse_oci_config(&config_body) {
                        resolved.merge_config(config);
                    }
                }
            }
        }
    }
    StoredOciMetadata {
        resolved,
        manifests_read,
        configs_read,
    }
}

fn properties_has_migration(properties: Option<&Value>) -> bool {
    properties
        .and_then(Value::as_object)
        .is_some_and(|map| map.contains_key(MIGRATION_METADATA_KEY))
}

fn origin_kind(origin: Option<&Value>) -> Option<&str> {
    origin
        .and_then(Value::as_object)
        .and_then(|map| map.get("kind"))
        .and_then(Value::as_str)
}

struct CandidateRow {
    id: Uuid,
    path: String,
    checksum: String,
    storage_key: String,
    origin: Option<Value>,
    properties: Option<Value>,
}

/// One manifest artifact as read from the store: id, path, sha256, storage
/// key, origin and metadata properties.
type CandidateTuple = (Uuid, String, String, String, Option<Value>, Option<Value>);

async fn rows_for_repository(
    db: &StorePool,
    repository_id: Uuid,
) -> arsenal_store::Result<Vec<CandidateRow>> {
    let rows: Vec<CandidateTuple> = arsenal_store::query_as(
        "SELECT a.id, a.path, a.checksum_sha256, a.storage_key, a.origin, am.properties \
         FROM artifacts a \
         LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false \
           AND (a.path LIKE 'v2/%/manifests/%' OR a.path LIKE '%/manifest.json' \
                OR a.path LIKE '%/list.manifest.json') \
         ORDER BY a.path",
    )
    .bind(repository_id)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, path, checksum, storage_key, origin, properties)| CandidateRow {
                id,
                path,
                checksum,
                storage_key,
                origin,
                properties,
            },
        )
        .collect())
}

/// Backfill source metadata onto already-imported OCI artifacts.
///
/// For every live manifest artifact in a local docker/oci repository whose
/// metadata does not yet carry a `migration` document, reads the stored
/// manifest and config blob, derives `config.created` / labels / annotations,
/// sets `artifacts.created_at` to the source timestamp, records the migration
/// metadata document, and stamps a hosted origin as `migration`. A readable
/// manifest whose config carries no source metadata (cosign `.sig`/`.att`,
/// scratch/epoch images) still gets the migration document and origin stamp,
/// so it is not rescanned on every run. Idempotent once a row carries the
/// metadata document. Never deletes content.
pub async fn run_oci_metadata_backfill(
    db: &StorePool,
    registry: Arc<StorageRegistry>,
    options: &BackfillOptions,
) -> arsenal_store::Result<BackfillReport> {
    let options = options.clone().normalized();
    let concurrency = options.concurrency;
    let batch_size = options.batch_size;
    let mut report = BackfillReport {
        dry_run: options.dry_run,
        ..BackfillReport::default()
    };

    let repos: Vec<(Uuid, String, String, String, String, String)> = arsenal_store::query_as(
        "SELECT id, key, format::text, repo_type::text, storage_backend, storage_path \
         FROM repositories WHERE key NOT LIKE '~deleting~%' ORDER BY key",
    )
    .fetch_all(db)
    .await?;

    for (repository_id, repo_key, format, repo_type, storage_backend, storage_path) in repos {
        if !repo_type.eq_ignore_ascii_case("local") {
            continue;
        }
        let format = format.to_ascii_lowercase();
        if format != "docker" && format != "oci" {
            continue;
        }
        if let Some(wanted) = options.repository_key.as_deref() {
            if wanted != repo_key {
                continue;
            }
        }
        let backend = match registry.backend_for(&StorageLocation {
            backend: storage_backend,
            path: storage_path,
        }) {
            Ok(backend) => backend,
            Err(e) => {
                tracing::warn!(
                    repo = %repo_key,
                    error = %e,
                    "oci metadata backfill: could not resolve storage backend"
                );
                continue;
            }
        };
        report.repositories_scanned += 1;
        let candidates = rows_for_repository(db, repository_id).await?;
        let manifest_keys: HashMap<String, String> = candidates
            .iter()
            .map(|row| (row.checksum.clone(), row.storage_key.clone()))
            .collect();

        let mut pending: Vec<CandidateRow> = Vec::new();
        for row in candidates {
            if properties_has_migration(row.properties.as_ref()) {
                report.artifacts_skipped_already_metadata += 1;
                continue;
            }
            match origin_kind(row.origin.as_ref()) {
                Some("hosted") | Some("migration") | None => {}
                Some(_) => {
                    report.artifacts_skipped_origin += 1;
                    continue;
                }
            }
            pending.push(row);
        }
        if let Some(limit) = options.limit {
            pending.truncate(limit);
        }
        report.artifacts_scanned += pending.len() as i64;

        // Config blobs are looked up by digest; loading the repository's
        // digest -> storage_key map once avoids one DB round-trip per artifact.
        let blob_rows: Vec<(String, String)> = arsenal_store::query_as(
            "SELECT digest, storage_key FROM oci_blobs WHERE repository_id = $1",
        )
        .bind(repository_id)
        .fetch_all(db)
        .await?;
        let blob_keys: HashMap<String, String> = blob_rows.into_iter().collect();

        let mut cache: HashMap<(String, String), Result<StoredOciMetadata, String>> =
            HashMap::new();

        for chunk in pending.chunks(batch_size) {
            let mut missing: Vec<(String, String)> = Vec::new();
            for row in chunk {
                let key = (row.checksum.clone(), row.storage_key.clone());
                if !cache.contains_key(&key) && !missing.contains(&key) {
                    missing.push(key);
                }
            }
            if !missing.is_empty() {
                let backend_ref = &backend;
                let blob_keys_ref = &blob_keys;
                let manifest_keys_ref = &manifest_keys;
                let fetched: Vec<((String, String), Result<StoredOciMetadata, String>)> =
                    futures::stream::iter(missing)
                        .map(|key| {
                            let backend_ref = backend_ref.clone();
                            async move {
                                let (_checksum, storage_key) = &key;
                                let Some(body) =
                                    read_stored_object(
                                        &backend_ref,
                                        storage_key,
                                        crate::services::oci_manifest_refs_backfill::MAX_INDEX_MANIFEST_BYTES,
                                    )
                                    .await
                                else {
                                    return (
                                        key,
                                        Err("manifest body missing from storage".to_string()),
                                    );
                                };
                                if parse_oci_manifest(&body).is_none() {
                                    return (
                                        key,
                                        Err("stored manifest is not valid OCI JSON".to_string()),
                                    );
                                }
                                // A readable manifest with an empty config (cosign
                                // `.sig`/`.att`, scratch images with an epoch
                                // `created`, ...) still has migration metadata to
                                // preserve: system, source URL and source path. Write
                                // the document so the row is marked processed and a
                                // later run does not rescan it forever.
                                let resolved = resolve_stored_oci_metadata(
                                    blob_keys_ref,
                                    manifest_keys_ref,
                                    &backend_ref,
                                    &body,
                                )
                                .await;
                                (key, Ok(resolved))
                            }
                        })
                        .buffer_unordered(concurrency)
                        .collect()
                        .await;
                for (key, result) in fetched {
                    cache.insert(key, result);
                }
            }

            let mut updates = Vec::new();
            for row in chunk {
                let key = (row.checksum.clone(), row.storage_key.clone());
                match cache.get(&key) {
                    Some(Ok(meta)) => updates.push((row, meta.clone())),
                    Some(Err(_)) => report.artifacts_skipped_no_metadata += 1,
                    None => report.artifacts_failed += 1,
                }
            }
            if updates.is_empty() {
                continue;
            }
            report.manifests_read += updates
                .iter()
                .map(|(_, meta)| meta.manifests_read)
                .sum::<i64>();
            report.configs_read += updates
                .iter()
                .map(|(_, meta)| meta.configs_read)
                .sum::<i64>();

            if options.dry_run {
                for (_, meta) in &updates {
                    report.artifacts_updated += 1;
                    if meta.resolved.config_created.is_some() {
                        report.artifacts_with_created_at += 1;
                    }
                }
                continue;
            }

            let mut tx = db.begin().await?;
            let mut batch_failed = false;
            let mut batch_updated = 0i64;
            let mut batch_with_created = 0i64;
            for (row, meta) in updates {
                let doc = build_migration_metadata(&MigrationMetadataInput {
                    system: options
                        .source_type
                        .clone()
                        .or_else(|| Some("registry".to_string())),
                    source_url: options.source_url.clone(),
                    source_path: Some(row.path.clone()),
                    oci_config_created: meta.resolved.config_created,
                    labels: meta.resolved.labels.clone(),
                    annotations: meta.resolved.annotations.clone(),
                    ..MigrationMetadataInput::default()
                });
                let replace_origin =
                    matches!(origin_kind(row.origin.as_ref()), Some("hosted") | None);
                let origin = if replace_origin {
                    ArtifactOrigin::migration(&repo_key, options.source_url.as_deref()).to_json()
                } else {
                    row.origin.clone().unwrap_or(Value::Null)
                };
                let result = async {
                    // One artifacts statement per row: the store engine clones
                    // the full table snapshot for every statement, so folding
                    // the timestamp and origin into a single UPDATE roughly
                    // halves the statement count of a full backfill.
                    if let Some(created) = meta.resolved.config_created {
                        arsenal_store::query(
                            "UPDATE artifacts SET created_at = $2, origin = $3 WHERE id = $1",
                        )
                        .bind(row.id)
                        .bind(created)
                        .bind(origin)
                        .execute(&mut *tx)
                        .await?;
                    } else if replace_origin {
                        arsenal_store::query("UPDATE artifacts SET origin = $2 WHERE id = $1")
                            .bind(row.id)
                            .bind(origin)
                            .execute(&mut *tx)
                            .await?;
                    }
                    record_migration_metadata_with_existing(
                        &mut tx,
                        row.id,
                        &format,
                        &doc,
                        row.properties.clone(),
                    )
                    .await
                }
                .await;
                if let Err(e) = result {
                    tracing::warn!(
                        repo = %repo_key,
                        artifact_id = %row.id,
                        error = %e,
                        "oci metadata backfill: update failed"
                    );
                    report.artifacts_failed += 1;
                    batch_failed = true;
                    break;
                }
                batch_updated += 1;
                if meta.resolved.config_created.is_some() {
                    batch_with_created += 1;
                }
            }
            if batch_failed {
                tx.rollback().await?;
                // The rolled-back rows stay eligible for a later pass.
            } else {
                tx.commit().await?;
                report.artifacts_updated += batch_updated;
                report.artifacts_with_created_at += batch_with_created;
            }
        }
        tracing::info!(
            repo = %repo_key,
            scanned = report.artifacts_scanned,
            updated = report.artifacts_updated,
            failed = report.artifacts_failed,
            "oci metadata backfill: repository complete"
        );
    }

    Ok(report)
}

#[cfg(ak_test_shard = "services-1")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_timestamp_accepts_source_formats_and_rejects_bad_values() {
        assert_eq!(
            parse_timestamp("2024-01-01T00:00:00.000Z")
                .unwrap()
                .to_rfc3339(),
            "2024-01-01T00:00:00+00:00"
        );
        assert!(parse_timestamp("2024-01-01T00:00:00.000+00:00").is_some());
        assert!(parse_timestamp("2024-01-01T00:00:00").is_some());
        assert!(parse_timestamp("not-a-date").is_none());
        assert!(parse_timestamp("1999-12-31T23:59:59Z").is_none());
        assert!(parse_timestamp("2999-01-01T00:00:00Z").is_none());
    }

    #[test]
    fn parse_oci_manifest_reads_config_children_and_annotations() {
        let image = br#"{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","config":{"digest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"annotations":{"a":"b"}}"#;
        let info = parse_oci_manifest(image).unwrap();
        assert_eq!(
            info.config_digest.as_deref(),
            Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert!(info.child_digests.is_empty());
        assert_eq!(info.annotations, Some(json!({"a": "b"})));

        let index = br#"{"schemaVersion":2,"manifests":[{"digest":"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},{"digest":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}]}"#;
        let info = parse_oci_manifest(index).unwrap();
        assert_eq!(info.config_digest, None);
        assert_eq!(info.child_digests.len(), 2);
        assert_eq!(info.annotations, None);
        assert!(parse_oci_manifest(b"not json").is_none());
    }

    #[test]
    fn parse_oci_config_reads_created_and_labels() {
        let body = br#"{"created":"2026-01-19T09:29:46.621291838Z","config":{"Labels":{"org.opencontainers.image.title":"x"}}}"#;
        let cfg = parse_oci_config(body).unwrap();
        assert!(cfg.created.is_some());
        assert_eq!(
            cfg.labels,
            Some(json!({"org.opencontainers.image.title": "x"}))
        );
        assert!(parse_oci_config(b"{}").unwrap().created.is_none());
    }

    #[test]
    fn effective_created_prefers_oci_config_then_source_times() {
        let source = SourceTimes::parse(Some("2025-01-02T00:00:00Z"), Some("2025-01-03T00:00:00Z"));
        let oci = parse_timestamp("2025-01-01T00:00:00Z");
        assert_eq!(effective_source_created_at(true, source, oci), oci);
        assert_eq!(
            effective_source_created_at(true, source, None),
            source.created
        );
        assert_eq!(
            effective_source_created_at(false, source, oci),
            source.created
        );
        let only_modified = SourceTimes::parse(None, Some("2025-01-03T00:00:00Z"));
        assert_eq!(
            effective_source_created_at(false, only_modified, None),
            only_modified.modified
        );
    }

    #[test]
    fn migration_document_keeps_source_fields_and_omits_empty() {
        let doc = build_migration_metadata(&MigrationMetadataInput {
            system: Some("quay".into()),
            source_url: Some("HTTPS://Quay.LVM.LOCAL/".into()),
            source_path: Some("v2/app/manifests/v1".into()),
            source_created_at: parse_timestamp("2025-01-01T00:00:00Z"),
            source_modified_at: parse_timestamp("2025-01-02T00:00:00Z"),
            oci_config_created: parse_timestamp("2025-01-01T12:00:00Z"),
            labels: Some(json!({"a": "b"})),
            annotations: Some(json!({"x": "y"})),
            properties: Some(json!({"p": ["v"]})),
        });
        assert_eq!(doc["system"], "quay");
        assert_eq!(doc["source_url"], "https://quay.lvm.local");
        assert_eq!(doc["labels"], json!({"a": "b"}));
        assert_eq!(doc["annotations"], json!({"x": "y"}));
        assert_eq!(doc["properties"], json!({"p": ["v"]}));
        assert!(doc.get("source_created_at").is_some());
        let empty = build_migration_metadata(&MigrationMetadataInput::default());
        assert_eq!(empty, json!({}));
    }

    #[test]
    fn merge_migration_properties_preserves_existing_keys_and_replaces_source() {
        let doc = json!({"system": "quay"});
        let merged = merge_migration_properties(
            Some(json!({"source": "peer", "migration": {"system": "old"}})),
            &doc,
        );
        assert_eq!(merged["source"], "peer");
        assert_eq!(merged["migration"], doc);
        let inserted = merge_migration_properties(None, &doc);
        assert_eq!(inserted, json!({"migration": doc}));
    }

    #[tokio::test]
    async fn backfill_sets_created_at_origin_and_metadata_from_stored_oci_manifest() {
        use crate::api::handlers::oci_digest::compute_sha256;
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
            return;
        };
        let backend = fx
            .state
            .storage_registry
            .backend_for(&StorageLocation {
                backend: "filesystem".to_string(),
                path: fx.storage_dir.to_string_lossy().into_owned(),
            })
            .expect("filesystem backend");
        let config_body = br#"{"created":"2026-01-19T09:29:46.621291838Z","config":{"Labels":{"org.opencontainers.image.title":"demo"}}}"#;
        let config_digest = compute_sha256(config_body);
        let manifest_body = format!(
            r#"{{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","config":{{"mediaType":"application/vnd.oci.image.config.v1+json","digest":"{}","size":{}}},"layers":[],"annotations":{{"org.opencontainers.image.source":"https://gitlab.lvm.local/x"}}}}"#,
            config_digest,
            config_body.len()
        );
        let manifest_digest = compute_sha256(manifest_body.as_bytes());
        let manifest_key = crate::api::handlers::oci_v2::manifest_storage_key(&manifest_digest);
        backend
            .put(
                &crate::api::handlers::oci_v2::blob_storage_key(&config_digest),
                Bytes::from_static(config_body),
            )
            .await
            .expect("store config");
        backend
            .put(
                &manifest_key,
                Bytes::from(manifest_body.clone().into_bytes()),
            )
            .await
            .expect("store manifest");
        let checksum = manifest_digest.strip_prefix("sha256:").unwrap();
        let artifact_id: Uuid = arsenal_store::query_scalar(
            "INSERT INTO artifacts (repository_id, path, name, size_bytes, checksum_sha256, \
             content_type, storage_key) VALUES ($1, $2, 'demo:v1', $3, $4, \
             'application/vnd.oci.image.manifest.v1+json', $5) RETURNING id",
        )
        .bind(fx.repo_id)
        .bind("v2/demo/manifests/v1")
        .bind(manifest_body.len() as i64)
        .bind(checksum)
        .bind(&manifest_key)
        .fetch_one(&fx.pool)
        .await
        .expect("insert artifact");

        // A cosign-style manifest whose config is `{}` has no timestamp or
        // labels, but it must still be stamped and marked processed.
        let empty_config = br#"{}"#;
        let empty_config_digest = compute_sha256(empty_config);
        let empty_manifest_body = format!(
            r#"{{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","config":{{"mediaType":"application/vnd.oci.image.config.v1+json","digest":"{}","size":{}}},"layers":[]}}"#,
            empty_config_digest,
            empty_config.len()
        );
        let empty_manifest_digest = compute_sha256(empty_manifest_body.as_bytes());
        let empty_manifest_key =
            crate::api::handlers::oci_v2::manifest_storage_key(&empty_manifest_digest);
        backend
            .put(
                &crate::api::handlers::oci_v2::blob_storage_key(&empty_config_digest),
                Bytes::from_static(empty_config),
            )
            .await
            .expect("store empty config");
        backend
            .put(
                &empty_manifest_key,
                Bytes::from(empty_manifest_body.clone().into_bytes()),
            )
            .await
            .expect("store empty manifest");
        let empty_checksum = empty_manifest_digest.strip_prefix("sha256:").unwrap();
        let empty_id: Uuid = arsenal_store::query_scalar(
            "INSERT INTO artifacts (repository_id, path, name, size_bytes, checksum_sha256, \
             content_type, storage_key) VALUES ($1, $2, 'demo:sig', $3, $4, \
             'application/vnd.oci.image.manifest.v1+json', $5) RETURNING id",
        )
        .bind(fx.repo_id)
        .bind("v2/demo/manifests/sig")
        .bind(empty_manifest_body.len() as i64)
        .bind(empty_checksum)
        .bind(&empty_manifest_key)
        .fetch_one(&fx.pool)
        .await
        .expect("insert empty-config artifact");
        let empty_created_before: chrono::DateTime<Utc> =
            arsenal_store::query_scalar("SELECT created_at FROM artifacts WHERE id = $1")
                .bind(empty_id)
                .fetch_one(&fx.pool)
                .await
                .expect("read empty artifact created_at");

        let options = BackfillOptions {
            repository_key: Some(fx.repo_key.clone()),
            source_url: Some("HTTPS://Quay.LVM.LOCAL/".to_string()),
            source_type: Some("quay".to_string()),
            dry_run: false,
            concurrency: 2,
            batch_size: 4,
            limit: None,
        };
        let report =
            run_oci_metadata_backfill(&fx.pool, fx.state.storage_registry.clone(), &options)
                .await
                .expect("backfill");
        assert_eq!(report.artifacts_updated, 2);
        assert_eq!(report.artifacts_with_created_at, 1);

        let (created_at, origin, properties): (chrono::DateTime<Utc>, Value, Value) =
            arsenal_store::query_as(
                "SELECT a.created_at, a.origin, am.properties FROM artifacts a \
             JOIN artifact_metadata am ON am.artifact_id = a.id WHERE a.id = $1",
            )
            .bind(artifact_id)
            .fetch_one(&fx.pool)
            .await
            .expect("read backfilled artifact");
        assert_eq!(created_at.format("%Y-%m-%d").to_string(), "2026-01-19");
        assert_eq!(origin["kind"], "migration");
        assert_eq!(origin["upstream_url"], "https://quay.lvm.local");
        let doc = &properties["migration"];
        assert_eq!(doc["system"], "quay");
        assert!(doc["oci_config_created"]
            .as_str()
            .unwrap_or_default()
            .starts_with("2026-01-19"));
        assert_eq!(doc["labels"]["org.opencontainers.image.title"], "demo");
        assert_eq!(
            doc["annotations"]["org.opencontainers.image.source"],
            "https://gitlab.lvm.local/x"
        );

        let (empty_created_at, empty_origin, empty_properties): (
            chrono::DateTime<Utc>,
            Value,
            Value,
        ) = arsenal_store::query_as(
            "SELECT a.created_at, a.origin, am.properties FROM artifacts a \
             JOIN artifact_metadata am ON am.artifact_id = a.id WHERE a.id = $1",
        )
        .bind(empty_id)
        .fetch_one(&fx.pool)
        .await
        .expect("read empty-config artifact");
        assert_eq!(empty_created_at, empty_created_before);
        assert_eq!(empty_origin["kind"], "migration");
        assert_eq!(empty_origin["upstream_url"], "https://quay.lvm.local");
        assert_eq!(empty_properties["migration"]["system"], "quay");
        assert_eq!(
            empty_properties["migration"]["source_path"],
            "v2/demo/manifests/sig"
        );
        assert!(empty_properties["migration"]
            .get("oci_config_created")
            .is_none());

        let again =
            run_oci_metadata_backfill(&fx.pool, fx.state.storage_registry.clone(), &options)
                .await
                .expect("second backfill");
        assert_eq!(again.artifacts_updated, 0);
        assert_eq!(again.artifacts_skipped_already_metadata, 2);

        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(fx.repo_id)
            .execute(&fx.pool)
            .await
            .expect("cleanup repository");
        let _ = std::fs::remove_dir_all(&fx.storage_dir);
    }
}
