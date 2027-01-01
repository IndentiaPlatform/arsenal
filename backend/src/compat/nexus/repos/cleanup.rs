//! Cleanup policies (N2.4, REQ-NEXUS-REPOS-017):
//! `/service/rest/internal/cleanup-policies[/{name}]` and the
//! `cleanup.policyNames` references of repositories.
//!
//! A Nexus cleanup policy is a native `lifecycle_policies` row assigned to
//! its repositories through `lifecycle_policy_repositories`, so the native
//! lifecycle executor runs it. The Nexus-only fields (name rules, format,
//! criteria as sent, notes) live in `nexus_cleanup_policies` (migration
//! 603), keyed by the native policy id. `criteriaAssetRegex` becomes
//! `config.match.name_pattern` — a filter, exactly as Nexus treats it (it
//! narrows the date criterion, it does not delete on its own). Criteria the
//! native executor still cannot express exactly (release type, `retain`) leave
//! the native policy disabled: dropping a criterion would widen the delete.

use std::collections::{BTreeSet, HashMap};

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json as nexus_json;
use crate::error::AppError;
use crate::models::repository::DELETING_PREFIX;

use super::{cleanup_select, handlers, validate};

pub const CLEANUP_POLICIES: &str = "/service/rest/internal/cleanup-policies";

/// The format a policy may carry to apply to every format.
pub const ALL_FORMATS: &str = "ALL_FORMATS";

/// Prefix of the native lifecycle policy name (the native API lists it).
const NATIVE_NAME_PREFIX: &str = "nexus-cleanup:";

/// Days of the placeholder config of a disabled native policy.
const DISABLED_DAYS: i64 = 36_500;

const CRITERIA_KEYS: &[&str] = &[
    "criteriaLastBlobUpdated",
    "criteriaLastDownloaded",
    "retain",
    "sortBy",
    "criteriaReleaseType",
    "criteriaAssetRegex",
];

/// The longest `notes` the oracle stores (a longer one is a database error
/// there, a 400 here).
const NOTES_MAX: usize = 400;

pub(super) fn db_err(e: arsenal_store::Error) -> NexusError {
    AppError::Database(e.to_string()).into()
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(CLEANUP_POLICIES, get(list).post(create))
        .route(
            &format!("{CLEANUP_POLICIES}/{{name}}"),
            get(get_one).put(update).delete(delete),
        )
        .route(
            &format!("{CLEANUP_POLICIES}/{{name}}/repositories"),
            get(list_repositories).put(set_repositories),
        )
        .route(
            &format!("{CLEANUP_POLICIES}/criteria/formats"),
            get(cleanup_select::formats_handler),
        )
        .route(
            &format!("{CLEANUP_POLICIES}/preview/components"),
            post(cleanup_select::preview),
        )
        .route(
            &format!("{CLEANUP_POLICIES}/preview/components/csv"),
            get(cleanup_select::preview_csv_handler),
        )
}

/// A validated create/update request.
#[derive(Debug, Clone, PartialEq)]
pub struct PolicyRequest {
    pub name: String,
    pub format: String,
    pub notes: Option<String>,
    /// The criteria as sent (only [`CRITERIA_KEYS`], non-null).
    pub criteria: Map<String, Value>,
}

/// The native lifecycle policy a set of criteria becomes:
/// `(policy_type, config, enabled)`.
pub fn native_policy(criteria: &Map<String, Value>) -> (&'static str, Value, bool) {
    let days = |k: &str| criteria.get(k).and_then(Value::as_i64).filter(|d| *d > 0);
    // `criteriaAssetRegex` is a FILTER, not a condition: Nexus combines it with
    // the date criteria, so a policy that sets only a regex still deletes
    // nothing. It therefore does not make the policy inexact; it becomes
    // `config.match.name_pattern` below.
    let exact = !["criteriaReleaseType", "retain"]
        .iter()
        .any(|k| criteria.get(*k).is_some_and(|v| !v.is_null()));
    let disabled = ("max_age_days", json!({ "days": DISABLED_DAYS }), false);
    if !exact {
        return disabled;
    }
    let name_pattern = criteria
        .get("criteriaAssetRegex")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty());
    // The `match` block a regex criterion adds. Absent is no scope at all,
    // exactly the policy a regex-less criterion produced before.
    let scope = |mut config: Value| -> Value {
        if let Some(pattern) = name_pattern {
            config["match"] = json!({ "name_pattern": pattern });
        }
        config
    };
    match (
        days("criteriaLastBlobUpdated"),
        days("criteriaLastDownloaded"),
    ) {
        (Some(age), None) => ("max_age_days", scope(json!({ "days": age })), true),
        (None, Some(idle)) => ("no_downloads_days", scope(json!({ "days": idle })), true),
        (Some(age), Some(idle)) => (
            "composite",
            scope(json!({ "conditions": [
                { "type": "max_age_days", "value": age },
                { "type": "no_downloads_days", "value": idle },
            ] })),
            true,
        ),
        (None, None) => disabled,
    }
}

/// Validate the criteria of a policy or preview body into `v`. A release
/// type outside the enum fails at once with Jackson's text (deserialisation
/// comes before bean validation).
pub fn parse_criteria(
    body: &Map<String, Value>,
    v: &mut nexus_json::Violations,
) -> NexusResult<Map<String, Value>> {
    if let Some(rt) = body.get("criteriaReleaseType").filter(|r| !r.is_null()) {
        let text = rt
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| rt.to_string());
        if !cleanup_select::RELEASE_TYPES.contains(&text.as_str()) {
            return Err(NexusError::validation([(
                "criteriaReleaseType",
                nexus_json::enum_error(
                    cleanup_select::RELEASE_TYPE_CLASS,
                    cleanup_select::RELEASE_TYPES,
                    &text,
                ),
            )]));
        }
    }
    let mut criteria = Map::new();
    for key in CRITERIA_KEYS {
        let Some(val) = body.get(*key).filter(|x| !x.is_null()) else {
            continue;
        };
        let problem = match *key {
            "criteriaReleaseType" => None,
            "criteriaAssetRegex" => match val.as_str() {
                Some(p) => cleanup_select::compile(p)
                    .err()
                    .map(|e| format!("Invalid regular expression pattern: {e}")),
                None => Some("Invalid value".to_string()),
            },
            "retain" => match val.as_i64() {
                Some(r) if r > 0 => None,
                Some(_) => Some("retain must be > 0".to_string()),
                None => Some("Invalid value".to_string()),
            },
            "sortBy" => match val.as_str() {
                Some("date" | "version") => None,
                _ => Some("sortBy must be one of the following : [date,version]".to_string()),
            },
            _ => val.as_i64().is_none().then(|| "Invalid value".to_string()),
        };
        match problem {
            Some(m) => {
                v.add(key, m);
            }
            None => {
                criteria.insert((*key).to_string(), val.clone());
            }
        }
    }
    Ok(criteria)
}

/// Validate a policy body: bean validation under `<op>.cleanupPolicyXO`
/// (`taken`: the exact name already exists), then the format, then the
/// criteria the format offers (a bare Siesta 400).
pub fn parse_request(
    body: &Map<String, Value>,
    op: &str,
    taken: bool,
) -> NexusResult<PolicyRequest> {
    let mut v = nexus_json::Violations::new(format!("{op}.cleanupPolicyXO"));
    let name = body.get("name").and_then(Value::as_str);
    let format = body.get("format").and_then(Value::as_str);
    let notes = body.get("notes").and_then(Value::as_str);
    v.not_empty("name", name);
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        if !validate::valid_name(n) {
            v.add("name", "{org.sonatype.nexus.validation.constraint.name}");
        } else if taken {
            v.add(
                "name",
                "Name is already used, must be unique (ignoring case)",
            );
        }
    }
    v.not_empty("format", format);
    if notes.is_some_and(|n| n.chars().count() > NOTES_MAX) {
        v.add("notes", format!("size must be between 0 and {NOTES_MAX}"));
    }
    let criteria = parse_criteria(body, &mut v)?;
    v.finish()?;
    let format = format.unwrap_or_default();
    if cleanup_select::available_criteria(format).is_none() {
        return Err(NexusError::validation([(
            "format",
            format!("specified format {format} is not valid."),
        )]));
    }
    if !cleanup_select::offered(format, &criteria) {
        return Err(NexusError::siesta(StatusCode::BAD_REQUEST));
    }
    Ok(PolicyRequest {
        name: name.unwrap_or_default().to_string(),
        format: format.to_string(),
        notes: notes.map(str::to_string),
        criteria,
    })
}

/// One stored policy.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct StoredPolicy {
    pub lifecycle_policy_id: Uuid,
    pub name: String,
    pub format: String,
    pub notes: Option<String>,
    pub criteria: Value,
}

impl StoredPolicy {
    fn render(&self, repositories: &[String]) -> Value {
        let mut out = Map::new();
        out.insert("name".into(), json!(self.name));
        out.insert("notes".into(), json!(self.notes));
        out.insert("format".into(), json!(self.format));
        for key in CRITERIA_KEYS {
            out.insert(
                (*key).to_string(),
                self.criteria.get(*key).cloned().unwrap_or(Value::Null),
            );
        }
        out.insert("inUseCount".into(), json!(repositories.len()));
        out.insert("repositories".into(), json!(repositories));
        Value::Object(out)
    }
}

pub async fn load_all(db: &StorePool) -> Result<Vec<StoredPolicy>, arsenal_store::Error> {
    arsenal_store::query_as::<_, StoredPolicy>(
        "SELECT lifecycle_policy_id, name, format, notes, criteria \
         FROM nexus_cleanup_policies ORDER BY name",
    )
    .fetch_all(db)
    .await
}

pub async fn load(
    db: &StorePool,
    name: &str,
) -> Result<Option<StoredPolicy>, arsenal_store::Error> {
    arsenal_store::query_as::<_, StoredPolicy>(
        "SELECT lifecycle_policy_id, name, format, notes, criteria \
         FROM nexus_cleanup_policies WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(db)
    .await
}

/// The live repositories assigned to each policy, sorted by name.
async fn users(db: &StorePool) -> Result<HashMap<Uuid, Vec<String>>, arsenal_store::Error> {
    let rows: Vec<(Uuid, String)> = arsenal_store::query_as(
        "SELECT a.policy_id, r.key FROM lifecycle_policy_repositories a \
         JOIN nexus_cleanup_policies p ON p.lifecycle_policy_id = a.policy_id \
         JOIN repositories r ON r.id = a.repository_id \
         WHERE NOT starts_with(r.key, $1) ORDER BY r.key",
    )
    .bind(DELETING_PREFIX)
    .fetch_all(db)
    .await?;
    let mut out: HashMap<Uuid, Vec<String>> = HashMap::new();
    for (id, key) in rows {
        out.entry(id).or_default().push(key);
    }
    Ok(out)
}

fn render_with(p: &StoredPolicy, users: &HashMap<Uuid, Vec<String>>) -> Value {
    p.render(
        users
            .get(&p.lifecycle_policy_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
    )
}

async fn insert(db: &StorePool, req: &PolicyRequest) -> Result<(), arsenal_store::Error> {
    let (policy_type, config, enabled) = native_policy(&req.criteria);
    let mut tx = db.begin().await?;
    let id: Uuid = arsenal_store::query_scalar(
        "INSERT INTO lifecycle_policies \
             (name, description, enabled, policy_type, config, applies_to_all) \
         VALUES ($1, $2, $3, $4, $5, false) RETURNING id",
    )
    .bind(format!("{NATIVE_NAME_PREFIX}{}", req.name))
    .bind(&req.notes)
    .bind(enabled)
    .bind(policy_type)
    .bind(config)
    .fetch_one(&mut *tx)
    .await?;
    arsenal_store::query(
        "INSERT INTO nexus_cleanup_policies \
             (lifecycle_policy_id, name, name_lower, format, notes, criteria) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(&req.name)
    .bind(req.name.to_lowercase())
    .bind(&req.format)
    .bind(&req.notes)
    .bind(Value::Object(req.criteria.clone()))
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

async fn replace(
    db: &StorePool,
    id: Uuid,
    req: &PolicyRequest,
) -> Result<(), arsenal_store::Error> {
    let (policy_type, config, enabled) = native_policy(&req.criteria);
    let mut tx = db.begin().await?;
    arsenal_store::query(
        "UPDATE lifecycle_policies SET description = $2, enabled = $3, policy_type = $4, \
             config = $5, updated_at = NOW() WHERE id = $1",
    )
    .bind(id)
    .bind(&req.notes)
    .bind(enabled)
    .bind(policy_type)
    .bind(config)
    .execute(&mut *tx)
    .await?;
    arsenal_store::query(
        "UPDATE nexus_cleanup_policies SET notes = $2, criteria = $3, format = $4, \
             updated_at = NOW() WHERE lifecycle_policy_id = $1",
    )
    .bind(id)
    .bind(&req.notes)
    .bind(Value::Object(req.criteria.clone()))
    .bind(&req.format)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Delete a policy: repositories that reference it read back
/// `cleanup: null`; the native policy and its
/// assignments go with it.
async fn remove(db: &StorePool, policy: &StoredPolicy) -> Result<(), arsenal_store::Error> {
    let mut tx = db.begin().await?;
    arsenal_store::query(
        "UPDATE nexus_repo_config SET document = jsonb_set(document, '{cleanup}', 'null'::jsonb), \
             updated_at = NOW() \
         WHERE jsonb_typeof(document->'cleanup'->'policyNames') = 'array' \
           AND document->'cleanup'->'policyNames' ? $1",
    )
    .bind(&policy.name)
    .execute(&mut *tx)
    .await?;
    arsenal_store::query("DELETE FROM lifecycle_policies WHERE id = $1")
        .bind(policy.lifecycle_policy_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// The `cleanup.policyNames` of a repository document, if any.
pub fn policy_names(doc: &Map<String, Value>) -> Option<Vec<String>> {
    doc.get("cleanup")?.get("policyNames")?.as_array().map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    })
}

/// Store `cleanup.policyNames` as a set: de-duplicated and sorted (the
/// oracle does not keep the order given).
pub fn normalize(doc: &mut Map<String, Value>) {
    if let Some(names) = policy_names(doc) {
        let set: BTreeSet<String> = names.into_iter().collect();
        if let Some(Value::Object(c)) = doc.get_mut("cleanup") {
            c.insert(
                "policyNames".into(),
                json!(set.into_iter().collect::<Vec<_>>()),
            );
        }
    }
}

/// A policy format that applies to every repository format.
fn matches_any(format: &str) -> bool {
    format == ALL_FORMATS || format == cleanup_select::ANY_FORMAT
}

/// The first reference error of `names` for repository `repo` of Nexus
/// format `format`, given the existing policies `(name, format)`.
pub fn reference_error(
    names: &[String],
    existing: &HashMap<String, String>,
    repo: &str,
    format: &str,
) -> Option<String> {
    for n in names {
        match existing.get(n) {
            None => return Some(format!("Cleanup Policy '{n}' does not exist.")),
            Some(f) if f != format && !matches_any(f) => {
                return Some(format!(
                    "Repository {repo} is of format type {format}, unable to assign cleanup \
                     policy {n} of format type {f}"
                ))
            }
            Some(_) => {}
        }
    }
    None
}

/// Check the `cleanup.policyNames` of a create/update body
/// (REQ-NEXUS-REPOS-017): 400 with an id ending `cleanup`.
pub async fn check_references(
    db: &StorePool,
    body: &Map<String, Value>,
    repo: &str,
    format: &str,
    arg: &str,
) -> NexusResult<()> {
    let Some(names) = policy_names(body).filter(|n| !n.is_empty()) else {
        return Ok(());
    };
    let existing: HashMap<String, String> = load_all(db)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|p| (p.name, p.format))
        .collect();
    match reference_error(&names, &existing, repo, format) {
        Some(msg) => Err(NexusError::validation([(format!("{arg}.cleanup"), msg)])),
        None => Ok(()),
    }
}

/// Make the native assignments of `repository_id` match the policies its
/// document names (other native lifecycle assignments are left alone).
pub async fn sync_assignments(
    db: &StorePool,
    repository_id: Uuid,
    doc: &Map<String, Value>,
) -> Result<(), arsenal_store::Error> {
    let names = policy_names(doc).unwrap_or_default();
    let mut tx = db.begin().await?;
    arsenal_store::query(
        "DELETE FROM lifecycle_policy_repositories WHERE repository_id = $1 \
           AND policy_id IN (SELECT lifecycle_policy_id FROM nexus_cleanup_policies)",
    )
    .bind(repository_id)
    .execute(&mut *tx)
    .await?;
    if !names.is_empty() {
        arsenal_store::query(
            "INSERT INTO lifecycle_policy_repositories (policy_id, repository_id) \
             SELECT lifecycle_policy_id, $1 FROM nexus_cleanup_policies WHERE name = ANY($2) \
             ON CONFLICT DO NOTHING",
        )
        .bind(repository_id)
        .bind(&names)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

pub(super) async fn require(
    authz: &Authz,
    user: &NexusUser,
    action: &str,
    uri: &Uri,
) -> Result<(), Response> {
    authz
        .require(
            &NexusPrincipal::User(user.0.clone()),
            &format!("nexus:cleanup:{action}"),
            uri.path(),
        )
        .await
}

fn not_found() -> Response {
    NexusError::siesta(StatusCode::NOT_FOUND).into_response()
}

#[derive(serde::Deserialize)]
struct ListQuery {
    format: Option<String>,
}

async fn list(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Query(q): Query<ListQuery>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "read", &uri).await {
        return r;
    }
    let run = async {
        let users = users(&state.db).await?;
        let all = load_all(&state.db).await?;
        Ok::<_, arsenal_store::Error>(
            all.iter()
                .filter(|p| q.format.as_deref().is_none_or(|f| p.format == f))
                .map(|p| render_with(p, &users))
                .collect::<Vec<_>>(),
        )
    };
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => db_err(e).into_response(),
    }
}

/// The stored policy rendered with its repositories.
async fn rendered(db: &StorePool, name: &str) -> NexusResult<Option<Value>> {
    let Some(p) = load(db, name).await.map_err(db_err)? else {
        return Ok(None);
    };
    let users = users(db).await.map_err(db_err)?;
    Ok(Some(render_with(&p, &users)))
}

async fn get_one(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "read", &uri).await {
        return r;
    }
    match rendered(&state.db, &name).await {
        Ok(Some(v)) => Json(v).into_response(),
        Ok(None) => not_found(),
        Err(e) => e.into_response(),
    }
}

/// The exact name is taken (a twin differing in case is accepted, as on
/// the oracle).
async fn name_taken(db: &StorePool, name: &str) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM nexus_cleanup_policies WHERE name = $1)",
    )
    .bind(name)
    .fetch_one(db)
    .await
}

async fn create(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(r) = require(&authz, &user, "create", &uri).await {
        return r;
    }
    let run = async {
        let body: Map<String, Value> = nexus_json::parse(&body)?;
        let taken = match body.get("name").and_then(Value::as_str) {
            Some(n) if !n.is_empty() => name_taken(&state.db, n).await.map_err(db_err)?,
            _ => false,
        };
        let req = parse_request(&body, "create", taken)?;
        insert(&state.db, &req).await.map_err(db_err)?;
        rendered(&state.db, &req.name)
            .await?
            .ok_or_else(|| NexusError::server_text("cleanup policy vanished"))
    };
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// The error of a PUT that changes the format of a policy in use.
pub fn format_change_error(current: &str, requested: &str, in_use: usize) -> Option<NexusError> {
    (current != requested && in_use > 0).then(|| {
        NexusError::validation([(
            "format",
            "You cannot change the format of a policy that is in use.",
        )])
    })
}

async fn update(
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
    let run = async {
        let Some(p) = load(&state.db, &name).await.map_err(db_err)? else {
            return Ok(None);
        };
        let mut body: Map<String, Value> = nexus_json::parse(&body)?;
        // the path names the policy; a different body name does not rename
        body.insert("name".into(), json!(p.name));
        let req = parse_request(&body, "update", false)?;
        let users = users(&state.db).await.map_err(db_err)?;
        let in_use = users.get(&p.lifecycle_policy_id).map_or(0, Vec::len);
        if let Some(e) = format_change_error(&p.format, &req.format, in_use) {
            return Err(e);
        }
        replace(&state.db, p.lifecycle_policy_id, &req)
            .await
            .map_err(db_err)?;
        rendered(&state.db, &name).await
    };
    match run.await {
        Ok(Some(v)) => Json(v).into_response(),
        Ok(None) => not_found(),
        Err(e) => e.into_response(),
    }
}

async fn delete(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "delete", &uri).await {
        return r;
    }
    let run = async {
        let Some(p) = load(&state.db, &name).await? else {
            return Ok(false);
        };
        remove(&state.db, &p).await?;
        Ok::<_, arsenal_store::Error>(true)
    };
    match run.await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found(),
        Err(e) => db_err(e).into_response(),
    }
}

/// `(key, nexus format, nexus type, native format, native type)`.
type UserRow = (String, Option<String>, Option<String>, String, String);

/// `GET /internal/cleanup-policies/{name}/repositories` (REQ-NEXUS-REPOS-142):
/// `[{name, format, type}]` of the repositories using the policy.
async fn list_repositories(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, "read", &uri).await {
        return r;
    }
    let run = async {
        let Some(p) = load(&state.db, &name).await? else {
            return Ok(None);
        };
        let rows: Vec<UserRow> = arsenal_store::query_as(
            "SELECT r.key, c.nexus_format, c.nexus_type, r.format::text, r.repo_type::text \
             FROM lifecycle_policy_repositories a \
             JOIN repositories r ON r.id = a.repository_id \
             LEFT JOIN nexus_repo_config c ON c.repository_id = r.id \
             WHERE a.policy_id = $1 AND NOT starts_with(r.key, $2) ORDER BY r.key",
        )
        .bind(p.lifecycle_policy_id)
        .bind(DELETING_PREFIX)
        .fetch_all(&state.db)
        .await?;
        Ok::<_, arsenal_store::Error>(Some(
            rows.into_iter()
                .map(|(key, fmt, kind, native_fmt, native_kind)| {
                    json!({
                        "name": key,
                        "format": fmt.unwrap_or(native_fmt),
                        "type": kind.unwrap_or(native_kind),
                    })
                })
                .collect::<Vec<_>>(),
        ))
    };
    match run.await {
        Ok(Some(v)) => Json(v).into_response(),
        Ok(None) => not_found(),
        Err(e) => db_err(e).into_response(),
    }
}

/// The repository names of a `PUT .../repositories` body.
pub fn repositories_body(body: &[u8]) -> NexusResult<Vec<String>> {
    let body: Map<String, Value> = nexus_json::parse(body)?;
    match body.get("repositories") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) if a.iter().all(Value::is_string) => Ok(a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()),
        Some(_) => Err(NexusError::validation([("repositories", "Invalid value")])),
    }
}

/// `names` with `policy` added (`add`) or removed, as a sorted set.
pub fn with_policy(names: Vec<String>, policy: &str, add: bool) -> Vec<String> {
    let mut set: BTreeSet<String> = names.into_iter().collect();
    if add {
        set.insert(policy.to_string());
    } else {
        set.remove(policy);
    }
    set.into_iter().collect()
}

/// Make `targets` exactly the repositories using `policy`: the documents'
/// `cleanup.policyNames` and the native assignments follow.
async fn assign(
    db: &StorePool,
    policy: &StoredPolicy,
    targets: &[Uuid],
) -> arsenal_store::Result<()> {
    let mut tx = db.begin().await?;
    let rows: Vec<(Uuid, Value)> = arsenal_store::query_as(
        "SELECT repository_id, document FROM nexus_repo_config \
         WHERE repository_id = ANY($1) \
            OR (jsonb_typeof(document->'cleanup'->'policyNames') = 'array' \
                AND document->'cleanup'->'policyNames' ? $2)",
    )
    .bind(targets)
    .bind(&policy.name)
    .fetch_all(&mut *tx)
    .await?;
    for (id, doc) in rows {
        let mut doc = doc.as_object().cloned().unwrap_or_default();
        let names = with_policy(
            policy_names(&doc).unwrap_or_default(),
            &policy.name,
            targets.contains(&id),
        );
        doc.insert("cleanup".into(), json!({ "policyNames": names }));
        arsenal_store::query(
            "UPDATE nexus_repo_config SET document = $2, updated_at = NOW() \
             WHERE repository_id = $1",
        )
        .bind(id)
        .bind(Value::Object(doc))
        .execute(&mut *tx)
        .await?;
    }
    arsenal_store::query(
        "DELETE FROM lifecycle_policy_repositories \
         WHERE policy_id = $1 AND NOT (repository_id = ANY($2))",
    )
    .bind(policy.lifecycle_policy_id)
    .bind(targets)
    .execute(&mut *tx)
    .await?;
    arsenal_store::query(
        "INSERT INTO lifecycle_policy_repositories (policy_id, repository_id) \
         SELECT $1, unnest($2::uuid[]) ON CONFLICT DO NOTHING",
    )
    .bind(policy.lifecycle_policy_id)
    .bind(targets)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// `PUT /internal/cleanup-policies/{name}/repositories` (REQ-NEXUS-REPOS-142):
/// replaces the set of repositories using the policy; 204.
async fn set_repositories(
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
    let run = async {
        let Some(p) = load(&state.db, &name).await.map_err(db_err)? else {
            return Err(NexusError::siesta(StatusCode::NOT_FOUND));
        };
        let names = repositories_body(&body)?;
        let mut targets = Vec::with_capacity(names.len());
        for n in &names {
            let Some(r) = handlers::find(&state, n).await? else {
                return Err(NexusError::siesta(StatusCode::NOT_FOUND));
            };
            if r.format != p.format && !matches_any(&p.format) {
                return Err(NexusError::validation([(
                    "repository",
                    format!(
                        "Repository '{}' format does not match policy format '{}'.",
                        r.repo.key, p.format
                    ),
                )]));
            }
            targets.push(r.repo.id);
        }
        assign(&state.db, &p, &targets).await.map_err(db_err)
    };
    match run.await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn criteria_map_onto_native_policies() {
        let (t, c, on) = native_policy(&obj(json!({"criteriaLastDownloaded": 60})));
        assert_eq!((t, c, on), ("no_downloads_days", json!({"days": 60}), true));
        let (t, c, on) = native_policy(&obj(json!({"criteriaLastBlobUpdated": 30})));
        assert_eq!((t, c, on), ("max_age_days", json!({"days": 30}), true));
        let (t, c, on) = native_policy(&obj(
            json!({"criteriaLastBlobUpdated": 30, "criteriaLastDownloaded": 7}),
        ));
        assert_eq!(t, "composite");
        assert!(on);
        assert_eq!(c["conditions"].as_array().unwrap().len(), 2);
    }

    /// `criteriaAssetRegex` is a filter, not a condition: it lands in
    /// `match.name_pattern` and leaves the date criterion as the deletion
    /// condition. This is what lets a docker/oci policy target a family of
    /// images (Buildah `*-build-cache`) inside the one shared repository that
    /// holds them all — a per-repository assignment cannot express that.
    #[test]
    fn asset_regex_becomes_a_name_pattern_scope() {
        let (t, c, on) = native_policy(&obj(
            json!({"criteriaLastBlobUpdated": 7, "criteriaAssetRegex": ".*-build-cache:.*"}),
        ));
        assert_eq!(t, "max_age_days");
        assert!(on, "a regex must not disable the policy");
        assert_eq!(c["days"], json!(7));
        assert_eq!(c["match"], json!({"name_pattern": ".*-build-cache:.*"}));

        // Alone it deletes nothing, exactly as in Nexus.
        let (_, _, on) = native_policy(&obj(json!({"criteriaAssetRegex": ".*"})));
        assert!(!on, "a regex without a date criterion is still a no-op");
    }

    #[test]
    fn inexpressible_criteria_disable_the_native_policy() {
        for crit in [
            json!({"criteriaLastDownloaded": 60, "criteriaReleaseType": "PRERELEASES"}),
            json!({"criteriaLastDownloaded": 60, "retain": 3}),
            json!({}),
            json!({"criteriaLastDownloaded": 0}),
        ] {
            let (_, _, on) = native_policy(&obj(crit.clone()));
            assert!(!on, "{crit}");
        }
    }

    async fn body_of(e: NexusError) -> Value {
        let r = e.into_response();
        #[allow(clippy::disallowed_methods)] // a bounded, in-memory test body
        let b = to_bytes(r.into_body(), 64 * 1024).await.unwrap();
        serde_json::from_slice(&b).unwrap()
    }

    #[test]
    fn requests_are_validated() {
        let r = parse_request(
            &obj(json!({
                "name": "p-1", "notes": "", "format": "raw", "criteriaLastDownloaded": 60,
                "criteriaAssetRegex": null, "criteriaLastBlobUpdated": -1
            })),
            "create",
            false,
        )
        .unwrap();
        assert_eq!(r.name, "p-1");
        assert_eq!(r.format, "raw");
        assert_eq!(
            r.criteria,
            obj(json!({"criteriaLastDownloaded": 60, "criteriaLastBlobUpdated": -1}))
        );
        for bad in [
            json!({"format": "raw"}),
            json!({"name": "p", "format": ""}),
            json!({"name": "bad name", "format": "raw"}),
            json!({"name": "p", "format": "raw", "criteriaLastDownloaded": "x"}),
            json!({"name": "p", "format": "raw", "notes": "x".repeat(401)}),
            json!({"name": "p", "format": "npm", "retain": 0}),
            json!({"name": "p", "format": "npm", "retain": 2, "sortBy": "bogus"}),
            json!({"name": "p", "format": "raw", "retain": 3}),
            json!({"name": "p", "format": "*", "criteriaAssetRegex": "x"}),
            json!({"name": "p", "format": "nope"}),
        ] {
            assert!(
                parse_request(&obj(bad.clone()), "create", false).is_err(),
                "{bad}"
            );
        }
        assert!(
            parse_request(&obj(json!({"name": "p", "format": "raw"})), "create", true).is_err()
        );
        let ok = parse_request(
            &obj(json!({"name": "p", "format": "npm", "retain": 24856, "sortBy": "version"})),
            "create",
            false,
        )
        .unwrap();
        assert_eq!(ok.criteria["retain"], json!(24856));
    }

    #[tokio::test]
    async fn validation_texts_match_nexus() {
        let e = parse_request(&obj(json!({})), "create", false).unwrap_err();
        assert_eq!(
            body_of(e).await,
            json!([
                {"id": "create.cleanupPolicyXO.name", "message": "must not be empty"},
                {"id": "create.cleanupPolicyXO.format", "message": "must not be empty"},
            ])
        );
        let e = parse_request(
            &obj(json!({"name": "p", "format": "nope"})),
            "create",
            false,
        )
        .unwrap_err();
        assert_eq!(
            body_of(e).await,
            json!([{"id": "format", "message": "specified format nope is not valid."}])
        );
        let e = parse_request(
            &obj(json!({"name": "p", "format": "maven2", "criteriaReleaseType": "BOGUS"})),
            "create",
            false,
        )
        .unwrap_err();
        assert_eq!(
            body_of(e).await[0]["message"],
            "Cannot deserialize value of type `org.sonatype.nexus.cleanup.storage.CleanupPolicyReleaseType` \
             from String \"BOGUS\": not one of the values accepted for Enum class: [RELEASES, PRERELEASES]"
        );
        let e = parse_request(
            &obj(json!({"name": "p", "format": "raw", "criteriaAssetRegex": "(["})),
            "create",
            false,
        )
        .unwrap_err();
        assert_eq!(
            body_of(e).await,
            json!([{
                "id": "create.cleanupPolicyXO.criteriaAssetRegex",
                "message": "Invalid regular expression pattern: Unclosed character class near index 1\n([\n ^"
            }])
        );
        let e = parse_request(
            &obj(json!({"name": "p", "format": "raw", "retain": 3})),
            "create",
            false,
        )
        .unwrap_err();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_of(e).await["status-message"], "BAD_REQUEST");
    }

    #[tokio::test]
    async fn format_of_a_used_policy_is_fixed() {
        assert!(format_change_error("raw", "raw", 3).is_none());
        assert!(format_change_error("raw", "npm", 0).is_none());
        let e = format_change_error("raw", "npm", 1).unwrap();
        assert_eq!(
            body_of(e).await,
            json!([{"id": "format", "message": "You cannot change the format of a policy that is in use."}])
        );
    }

    #[test]
    fn rendered_policies_have_eleven_keys() {
        let p = StoredPolicy {
            lifecycle_policy_id: Uuid::new_v4(),
            name: "p".into(),
            format: "raw".into(),
            notes: Some("n".into()),
            criteria: json!({"criteriaLastBlobUpdated": 30}),
        };
        let v = p.render(&["b".to_string()]);
        assert_eq!(v.as_object().unwrap().len(), 11);
        assert_eq!(v["inUseCount"], 1);
        assert_eq!(v["repositories"], json!(["b"]));
        assert_eq!(v["sortBy"], Value::Null);
        assert_eq!(v["criteriaLastBlobUpdated"], 30);
    }

    #[test]
    fn repository_sets() {
        assert_eq!(
            repositories_body(br#"{"repositories":["a","b"]}"#).unwrap(),
            ["a", "b"]
        );
        assert!(repositories_body(br#"{"repositories":[]}"#)
            .unwrap()
            .is_empty());
        assert!(repositories_body(br#"["a"]"#).is_err());
        assert!(repositories_body(br#"{"repositories":"a"}"#).is_err());
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(with_policy(names(&["z", "a"]), "m", true), ["a", "m", "z"]);
        assert_eq!(with_policy(names(&["m", "a"]), "m", false), ["a"]);
        assert_eq!(with_policy(names(&["m"]), "m", true), ["m"]);
    }

    #[test]
    fn policy_names_are_a_sorted_set() {
        let mut doc = obj(json!({"cleanup": {"policyNames": ["m", "z", "b", "z"]}}));
        normalize(&mut doc);
        assert_eq!(doc["cleanup"], json!({"policyNames": ["b", "m", "z"]}));
        let mut none = obj(json!({"cleanup": null}));
        normalize(&mut none);
        assert_eq!(none["cleanup"], Value::Null);
        assert_eq!(policy_names(&none), None);
    }

    #[test]
    fn references_name_existing_policies_of_the_format() {
        let existing: HashMap<String, String> = [
            ("p".to_string(), "raw".to_string()),
            ("all".to_string(), ALL_FORMATS.to_string()),
            ("star".to_string(), "*".to_string()),
        ]
        .into();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            reference_error(&names(&["p", "all", "star"]), &existing, "r", "raw"),
            None
        );
        assert_eq!(
            reference_error(&names(&["nope"]), &existing, "r", "raw").unwrap(),
            "Cleanup Policy 'nope' does not exist."
        );
        assert_eq!(
            reference_error(&names(&["p"]), &existing, "m", "maven2").unwrap(),
            "Repository m is of format type maven2, unable to assign cleanup policy p of \
             format type raw"
        );
    }
}
