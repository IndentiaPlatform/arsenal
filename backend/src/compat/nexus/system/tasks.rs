//! `/v1/tasks` (REQ-NEXUS-SYSTEM-004..008, 034..039): scheduled tasks.
//!
//! The fork has no task table (its maintenance runs on fixed loops), so
//! Nexus tasks are rows of `nexus_tasks` (migration 670). A run calls the
//! native service behind the type where there is one (`blobstore.compact`
//! → the storage garbage collector, as `/admin/storage-gc` does); the other
//! types are recorded runs that end `OK`. Due tasks are started by
//! [`spawn_scheduler`], which claims rows with `FOR UPDATE SKIP LOCKED` so
//! replicas never start one task twice.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration as StdDuration;

use arsenal_store::StorePool;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::schedule::{iso, FrequencyIn, Schedule};
use super::task_catalog::{self, Kind, Ordered};
use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{self, NexusJson, Violations};
use crate::compat::nexus::security::users::is_well_formed_email;
use crate::storage::StorageRegistry;

pub const TASKS: &str = "/service/rest/v1/tasks";
pub const TASK: &str = "/service/rest/v1/tasks/{id}";
pub const RUN: &str = "/service/rest/v1/tasks/{id}/run";
pub const STOP: &str = "/service/rest/v1/tasks/{id}/stop";
pub const TEMPLATES: &str = "/service/rest/v1/tasks/templates";
pub const TEMPLATE: &str = "/service/rest/v1/tasks/templates/{type}";

const CREATE_PREFIX: &str = "TaskTemplateXO.createTask.arg0";
const UPDATE_PREFIX: &str = "TaskTemplateXO.updateTask.arg1";
/// How often the scheduler looks for due tasks.
const TICK: StdDuration = StdDuration::from_secs(10);

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(TASKS, get(list).post(create))
        .route(TEMPLATES, get(list_templates))
        .route(TEMPLATE, get(get_template))
        .route(TASK, get(get_one).put(update).delete(delete))
        .route(RUN, post(run))
        .route(STOP, post(stop))
}

// -------------------------------------------------------------------- model

crate::nexus_enum! {
    pub enum NotificationCondition: "org.sonatype.nexus.scheduling.TaskNotificationCondition" {
        Failure = "FAILURE",
        SuccessFailure = "SUCCESS_FAILURE",
    }
}

/// The create / update body (`TaskTemplateXO`).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskIn {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub alert_email: Option<String>,
    pub notification_condition: Option<NotificationCondition>,
    pub frequency: Option<FrequencyIn>,
    pub properties: Option<Map<String, Value>>,
}

/// `TaskXO`, in Nexus's key order.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskXo {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub type_name: Option<String>,
    pub message: Option<String>,
    pub current_state: String,
    pub last_run_result: Option<String>,
    pub next_run: Option<String>,
    pub last_run: Option<String>,
    pub schedule: &'static str,
    pub properties: Ordered<String>,
    pub enabled: bool,
    pub alert_email: Option<String>,
    pub notification_condition: String,
    pub start_date: Option<String>,
    pub recurring_days: Option<Vec<i64>>,
    pub cron_expression: Option<String>,
    pub time_zone_offset: Option<String>,
}

#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct TaskRow {
    pub id: Uuid,
    #[store(rename = "type")]
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    pub alert_email: Option<String>,
    pub notification_condition: String,
    pub properties: Value,
    pub frequency: Value,
    pub next_run: Option<DateTime<Utc>>,
    pub last_run: Option<DateTime<Utc>>,
    pub last_result: Option<String>,
    pub state: String,
    pub message: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl TaskRow {
    pub fn to_xo(&self) -> TaskXo {
        let kind = task_catalog::lookup(&self.kind);
        let rb = Schedule::from_value(&self.frequency).read_back(self.created_at);
        TaskXo {
            id: self.id.to_string(),
            name: self.name.clone(),
            kind: self.kind.clone(),
            type_name: kind.type_name().map(str::to_string),
            message: self.message.clone(),
            current_state: self.state.clone(),
            last_run_result: self.last_result.clone(),
            next_run: self.next_run.map(iso),
            last_run: self.last_run.map(iso),
            schedule: rb.schedule,
            properties: ordered_properties(&kind, &self.properties),
            enabled: self.enabled,
            alert_email: self.alert_email.clone(),
            notification_condition: self.notification_condition.clone(),
            start_date: rb.start_date,
            recurring_days: rb.recurring_days,
            cron_expression: rb.cron_expression,
            time_zone_offset: rb.time_zone_offset,
        }
    }

    fn property(&self, key: &str) -> Option<&str> {
        self.properties.get(key).and_then(Value::as_str)
    }
}

/// Stored properties in the type's form order, then any others by name.
fn ordered_properties(kind: &Kind, props: &Value) -> Ordered<String> {
    let Some(map) = props.as_object() else {
        return Ordered::default();
    };
    let order = kind.accepted();
    let mut out: Vec<(String, String)> = order
        .iter()
        .filter_map(|k| {
            map.get(*k)
                .and_then(Value::as_str)
                .map(|v| (k.to_string(), v.to_string()))
        })
        .collect();
    for (k, v) in map {
        if !order.contains(&k.as_str()) {
            if let Some(v) = v.as_str() {
                out.push((k.clone(), v.to_string()));
            }
        }
    }
    Ordered(out)
}

// --------------------------------------------------------------- validation

/// A property value as a string (Jackson coerces scalars into the string map).
fn property_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        Value::Number(_) | Value::Bool(_) => Some(v.to_string()),
        other => Some(other.to_string()),
    }
}

/// Bean validation of the body (`create` also requires `type`; `update`
/// requires it absent).
pub fn bean_violations(body: &TaskIn, create: bool) -> NexusResult<()> {
    let mut v = Violations::new(if create { CREATE_PREFIX } else { UPDATE_PREFIX });
    if create {
        if body.kind.as_deref().is_none_or(|t| t.trim().is_empty()) {
            v.add("type", "must not be blank");
        }
    } else if body.kind.is_some() {
        v.add("type", "must be null");
    }
    v.not_null("enabled", &body.enabled);
    if body.name.as_deref().is_none_or(|n| n.trim().is_empty()) {
        v.add("name", "must not be blank");
    }
    v.not_null("notificationCondition", &body.notification_condition);
    v.not_null("frequency", &body.frequency);
    if let Some(e) = body.alert_email.as_deref().filter(|e| !e.is_empty()) {
        if !is_well_formed_email(e) {
            v.add("alertEmail", "must be a well-formed email address");
        }
    }
    v.finish()
}

fn star(msg: impl Into<String>) -> NexusError {
    NexusError::validation([("*", msg.into())])
}

/// The type's property rules: required ones present and non-empty, no
/// property the type does not define. Returns the properties to store.
pub fn check_properties(
    kind: &Kind,
    props: Option<&Map<String, Value>>,
) -> NexusResult<Map<String, Value>> {
    let mut out = Map::new();
    if let Some(props) = props {
        for (k, v) in props {
            if let Some(s) = property_string(v) {
                out.insert(k.clone(), Value::String(s));
            }
        }
    }
    for r in kind.required() {
        if out.get(r).and_then(Value::as_str).is_none_or(str::is_empty) {
            return Err(star(format!("Property '{r}' not found")));
        }
    }
    let accepted = kind.accepted();
    if let Some(bad) = out.keys().find(|k| !accepted.contains(&k.as_str())) {
        return Err(star(format!("Invalid property '{bad}'")));
    }
    Ok(out)
}

/// A create body checked in Nexus's order; the parts to store.
pub struct Validated {
    pub kind_id: String,
    pub schedule: Schedule,
    pub properties: Map<String, Value>,
}

pub fn validate_create(body: &TaskIn) -> NexusResult<Validated> {
    bean_violations(body, true)?;
    let kind_id = body.kind.clone().unwrap_or_default();
    let kind = task_catalog::lookup(&kind_id);
    if matches!(kind, Kind::Unknown) {
        return Err(star("Invalid task type"));
    }
    let schedule = Schedule::parse(body.frequency.as_ref().unwrap_or(&FrequencyIn::default()))?;
    let properties = check_properties(&kind, body.properties.as_ref())?;
    if matches!(kind, Kind::Internal { .. }) {
        return Err(star("This task is not allowed to be created"));
    }
    Ok(Validated {
        kind_id,
        schedule,
        properties,
    })
}

fn alert_email(body: &TaskIn) -> Option<String> {
    body.alert_email.clone().filter(|e| !e.is_empty())
}

fn condition(body: &TaskIn) -> &'static str {
    use crate::compat::nexus::json::NexusEnum;
    body.notification_condition
        .map(|c| c.as_constant())
        .unwrap_or("FAILURE")
}

// ------------------------------------------------------------------ storage

/// The `nexus_tasks` columns of a [`TaskRow`] (a macro so the SQL stays static).
macro_rules! columns {
    () => {
        "id, type, name, enabled, alert_email, notification_condition, properties, \
         frequency, next_run, last_run, last_result, state, message, created_at"
    };
}

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

pub async fn load(db: &StorePool, id: Uuid) -> Result<Option<TaskRow>, arsenal_store::Error> {
    arsenal_store::query_as::<_, TaskRow>(concat!(
        "SELECT ",
        columns!(),
        " FROM nexus_tasks WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await
}

async fn load_param(db: &StorePool, id: &str) -> NexusResult<Option<TaskRow>> {
    match Uuid::parse_str(id) {
        Ok(id) => load(db, id).await.map_err(db_err),
        Err(_) => Ok(None),
    }
}

pub async fn load_all(
    db: &StorePool,
    kind: Option<&str>,
) -> Result<Vec<TaskRow>, arsenal_store::Error> {
    arsenal_store::query_as::<_, TaskRow>(concat!(
        "SELECT ",
        columns!(),
        " FROM nexus_tasks WHERE ($1::text IS NULL OR type = $1) ORDER BY created_at, id"
    ))
    .bind(kind)
    .fetch_all(db)
    .await
}

fn task_not_found(id: &str) -> NexusError {
    NexusError::star_raw(StatusCode::NOT_FOUND, format!("Task '{id}' not found"))
}

// ----------------------------------------------------------------- handlers

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(rename = "type")]
    kind: Option<String>,
}

async fn list(
    State(state): State<SharedState>,
    Query(q): Query<ListQuery>,
) -> NexusResult<Response> {
    let kind = q.kind.filter(|t| !t.is_empty());
    let items: Vec<TaskXo> = load_all(&state.db, kind.as_deref())
        .await
        .map_err(db_err)?
        .iter()
        .map(TaskRow::to_xo)
        .collect();
    Ok(json::pretty(&serde_json::json!({
        "items": items,
        "continuationToken": null,
    })))
}

async fn list_templates() -> Response {
    json::pretty(task_catalog::templates())
}

async fn get_template(Path(kind): Path<String>) -> NexusResult<Response> {
    match task_catalog::lookup(&kind) {
        Kind::Offered(t) => Ok(json::pretty(t)),
        Kind::Internal { .. } => Ok(StatusCode::NO_CONTENT.into_response()),
        Kind::Unknown => Err(NexusError::star_raw(
            StatusCode::NOT_FOUND,
            format!("No task template found for type '{kind}'"),
        )),
    }
}

async fn get_one(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> NexusResult<Response> {
    match load_param(&state.db, &id).await? {
        Some(t) => Ok(json::pretty(&t.to_xo())),
        None => Err(NexusError::siesta(StatusCode::NOT_FOUND)),
    }
}

async fn create(
    State(state): State<SharedState>,
    NexusJson(body): NexusJson<TaskIn>,
) -> NexusResult<Response> {
    let v = validate_create(&body)?;
    let name = body.name.clone().unwrap_or_default();
    let db = &state.db;
    let name_taken: bool =
        arsenal_store::query_scalar("SELECT EXISTS (SELECT 1 FROM nexus_tasks WHERE name = $1)")
            .bind(&name)
            .fetch_one(db)
            .await
            .map_err(db_err)?;
    if name_taken {
        return Err(NexusError::star_raw(
            StatusCode::CONFLICT,
            format!("Task with name '{name}' already exists"),
        ));
    }
    let frequency = v.schedule.to_value();
    let properties = Value::Object(v.properties);
    let duplicate: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM nexus_tasks WHERE type = $1 AND properties = $2 \
         AND frequency = $3 AND last_run IS NULL)",
    )
    .bind(&v.kind_id)
    .bind(&properties)
    .bind(&frequency)
    .fetch_one(db)
    .await
    .map_err(db_err)?;
    if duplicate {
        return Err(NexusError::star_raw(
            StatusCode::CONFLICT,
            format!(
                "A task of type '{}' with identical configuration and schedule already exists",
                v.kind_id
            ),
        ));
    }
    let now = Utc::now();
    let row = arsenal_store::query_as::<_, TaskRow>(concat!(
        "INSERT INTO nexus_tasks (id, type, name, enabled, alert_email, notification_condition, \
         properties, frequency, next_run, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING ",
        columns!()
    ))
    .bind(Uuid::new_v4())
    .bind(&v.kind_id)
    .bind(&name)
    .bind(body.enabled.unwrap_or(true))
    .bind(alert_email(&body))
    .bind(condition(&body))
    .bind(&properties)
    .bind(&frequency)
    .bind(v.schedule.next_run(now))
    .bind(now)
    .fetch_one(db)
    .await
    .map_err(db_err)?;
    let mut resp = json::pretty(&row.to_xo());
    *resp.status_mut() = StatusCode::CREATED;
    Ok(resp)
}

async fn update(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    NexusJson(body): NexusJson<TaskIn>,
) -> NexusResult<Response> {
    bean_violations(&body, false)?;
    let task = load_param(&state.db, &id)
        .await?
        .ok_or_else(|| task_not_found(&id))?;
    let kind = task_catalog::lookup(&task.kind);
    let schedule = Schedule::parse(body.frequency.as_ref().unwrap_or(&FrequencyIn::default()))?;
    let properties = check_properties(&kind, body.properties.as_ref())?;
    arsenal_store::query(
        "UPDATE nexus_tasks SET name = $2, enabled = $3, alert_email = $4, \
         notification_condition = $5, properties = $6, frequency = $7, next_run = $8, \
         updated_at = NOW() WHERE id = $1",
    )
    .bind(task.id)
    .bind(body.name.clone().unwrap_or_default())
    .bind(body.enabled.unwrap_or(true))
    .bind(alert_email(&body))
    .bind(condition(&body))
    .bind(Value::Object(properties))
    .bind(schedule.to_value())
    .bind(schedule.next_run(Utc::now()))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete(State(state): State<SharedState>, Path(id): Path<String>) -> NexusResult<Response> {
    let task = load_param(&state.db, &id)
        .await?
        .ok_or_else(|| task_not_found(&id))?;
    cancel(task.id);
    arsenal_store::query("DELETE FROM nexus_tasks WHERE id = $1")
        .bind(task.id)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn run(State(state): State<SharedState>, Path(id): Path<String>) -> NexusResult<Response> {
    let task = load_param(&state.db, &id)
        .await?
        .ok_or_else(|| NexusError::siesta(StatusCode::NOT_FOUND))?;
    if !task.enabled {
        return Err(NexusError::siesta(StatusCode::METHOD_NOT_ALLOWED));
    }
    let claimed = arsenal_store::query_as::<_, TaskRow>(concat!(
        "UPDATE nexus_tasks SET state = 'RUNNING', updated_at = NOW() \
         WHERE id = $1 AND enabled AND state <> 'RUNNING' RETURNING ",
        columns!()
    ))
    .bind(task.id)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?;
    if let Some(task) = claimed {
        start(state.db.clone(), task);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn stop(State(state): State<SharedState>, Path(id): Path<String>) -> NexusResult<Response> {
    let task = load_param(&state.db, &id)
        .await?
        .ok_or_else(|| NexusError::siesta(StatusCode::NOT_FOUND))?;
    if task.state != "RUNNING" || !cancel(task.id) {
        return Err(NexusError::siesta(StatusCode::CONFLICT));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ------------------------------------------------------------------- runner

/// The native services a run may call (set once the router is built).
static STORAGE: OnceLock<Arc<StorageRegistry>> = OnceLock::new();

/// Runs in progress on this replica, by task id.
fn running() -> &'static Mutex<HashMap<Uuid, CancellationToken>> {
    static R: OnceLock<Mutex<HashMap<Uuid, CancellationToken>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Hands the runner the services behind the task types.
pub fn install(state: &SharedState) {
    let _ = STORAGE.set(state.storage_registry.clone());
}

/// Cancels a run of `id` on this replica; `false` when none is running.
fn cancel(id: Uuid) -> bool {
    match running().lock().ok().and_then(|mut r| r.remove(&id)) {
        Some(token) => {
            token.cancel();
            true
        }
        None => false,
    }
}

/// The outcome of one run: `(result, message)`.
type Outcome = (&'static str, Option<String>);

/// What a run of `task` does.
async fn execute(db: &StorePool, task: &TaskRow) -> Outcome {
    match task.kind.as_str() {
        "blobstore.compact" => {
            let store = task.property("blobstoreName").unwrap_or("default");
            let message = Some(format!("Compacting [{store}]"));
            let Some(storage) = STORAGE.get() else {
                return ("OK", message);
            };
            let gc = crate::services::storage_gc_service::StorageGcService::new(
                db.clone(),
                storage.clone(),
            );
            match gc.run_gc(false).await {
                Ok(_) => ("OK", message),
                Err(e) => {
                    tracing::warn!(task = %task.id, error = %e, "nexus task blobstore.compact failed");
                    ("FAILED", message)
                }
            }
        }
        _ => ("OK", task.message.clone()),
    }
}

/// Runs a task that is already marked `RUNNING`, in the background.
fn start(db: StorePool, task: TaskRow) {
    let token = CancellationToken::new();
    if let Ok(mut r) = running().lock() {
        r.insert(task.id, token.clone());
    }
    tokio::spawn(async move {
        let started = Utc::now();
        let (result, message) = tokio::select! {
            outcome = execute(&db, &task) => outcome,
            _ = token.cancelled() => ("CANCELED", task.message.clone()),
        };
        if let Ok(mut r) = running().lock() {
            r.remove(&task.id);
        }
        let next = Schedule::from_value(&task.frequency).next_run(Utc::now());
        let done = arsenal_store::query(
            "UPDATE nexus_tasks SET state = 'WAITING', last_run = $2, last_result = $3, \
             message = $4, next_run = $5, updated_at = NOW() WHERE id = $1",
        )
        .bind(task.id)
        .bind(started)
        .bind(result)
        .bind(message)
        .bind(next)
        .execute(&db)
        .await;
        if let Err(e) = done {
            tracing::warn!(task = %task.id, error = %e, "recording a nexus task run failed");
        }
    });
}

/// Claims the due tasks (one replica each) and starts them.
async fn tick(db: &StorePool) -> Result<(), arsenal_store::Error> {
    let mut tx = db.begin().await?;
    let due = arsenal_store::query_as::<_, TaskRow>(concat!(
        "SELECT ",
        columns!(),
        " FROM nexus_tasks WHERE enabled AND next_run <= NOW() \
         AND state <> 'RUNNING' FOR UPDATE SKIP LOCKED"
    ))
    .fetch_all(&mut *tx)
    .await?;
    for task in &due {
        arsenal_store::query(
            "UPDATE nexus_tasks SET state = 'RUNNING', updated_at = NOW() WHERE id = $1",
        )
        .bind(task.id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    for task in due {
        start(db.clone(), task);
    }
    Ok(())
}

/// The scheduler loop for scheduled (non-manual) tasks.
pub fn spawn_scheduler(db: StorePool, shutdown: CancellationToken) {
    tokio::spawn(async move {
        loop {
            if let Err(e) = tick(&db).await {
                tracing::debug!(error = %e, "nexus task scheduler tick failed");
            }
            tokio::select! {
                _ = tokio::time::sleep(TICK) => {}
                _ = shutdown.cancelled() => break,
            }
        }
    });
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: Value) -> TaskIn {
        json::parse(v.to_string().as_bytes()).unwrap()
    }

    fn base() -> Value {
        serde_json::json!({"type":"blobstore.compact","name":"n","enabled":true,
            "notificationCondition":"FAILURE","frequency":{"schedule":"manual"},
            "properties":{"blobstoreName":"default"}})
    }

    fn create_err(v: Value) -> String {
        match validate_create(&body(v)) {
            Ok(_) => "ok".into(),
            Err(e) => format!("{e:?}"),
        }
    }

    #[test]
    fn bean_validation_ids_and_messages() {
        for (field, msg) in [
            ("type", "must not be blank"),
            ("name", "must not be blank"),
            ("enabled", "must not be null"),
            ("notificationCondition", "must not be null"),
            ("frequency", "must not be null"),
        ] {
            let mut v = base();
            v.as_object_mut().unwrap().remove(field);
            let e = create_err(v);
            assert!(
                e.contains(&format!("TaskTemplateXO.createTask.arg0.{field}")),
                "{e}"
            );
            assert!(e.contains(msg), "{e}");
        }
        let mut v = base();
        v["alertEmail"] = "notanemail".into();
        assert!(create_err(v).contains("must be a well-formed email address"));
        let mut v = base();
        v["alertEmail"] = "".into();
        assert_eq!(create_err(v), "ok");
        let upd = body(serde_json::json!({"type":"x","name":"n","enabled":true,
            "notificationCondition":"FAILURE","frequency":{"schedule":"manual"}}));
        let e = format!("{:?}", bean_violations(&upd, false).unwrap_err());
        assert!(e.contains("TaskTemplateXO.updateTask.arg1.type") && e.contains("must be null"));
    }

    #[test]
    fn rule_order_follows_the_oracle() {
        let mut v = base();
        v["type"] = "no.such".into();
        v["frequency"] = serde_json::json!({});
        assert!(create_err(v).contains("Invalid task type"));
        let mut v = base();
        v["frequency"] = serde_json::json!({});
        v["properties"] = serde_json::json!({});
        assert!(create_err(v).contains("Invalid schedule type 'null'"));
        let mut v = base();
        v["properties"] = serde_json::json!({"bogus":"1"});
        assert!(create_err(v).contains("Property 'blobstoreName' not found"));
        let mut v = base();
        v["properties"] = serde_json::json!({"blobstoreName":""});
        assert!(create_err(v).contains("Property 'blobstoreName' not found"));
        let mut v = base();
        v["properties"] = serde_json::json!({"blobstoreName":"default","bogus":"1"});
        assert!(create_err(v).contains("Invalid property 'bogus'"));
        let mut v = base();
        v["type"] = "repository.npm.reindex".into();
        v["properties"] = serde_json::json!({});
        assert!(create_err(v).contains("Property 'repositoryName' not found"));
        // internal: properties first, then refused
        let mut v = base();
        v["type"] = "script".into();
        v["properties"] = serde_json::json!({});
        assert!(create_err(v.clone()).contains("Property 'language' not found"));
        v["properties"] = serde_json::json!({"language":"groovy","source":"1"});
        assert!(create_err(v).contains("This task is not allowed to be created"));
        let mut v = base();
        v["type"] = "repository.cleanup".into();
        v["properties"] = serde_json::json!({"bogus":"1"});
        assert!(create_err(v).contains("Invalid property 'bogus'"));
    }

    #[test]
    fn scalar_properties_become_strings() {
        let mut v = base();
        v["properties"] = serde_json::json!({"blobstoreName":"default","blobsOlderThan":5});
        let ok = validate_create(&body(v)).unwrap();
        assert_eq!(ok.properties["blobsOlderThan"], "5");
    }

    #[test]
    fn unknown_condition_is_a_jackson_enum_error() {
        let mut v = base();
        v["notificationCondition"] = "NEVER".into();
        let e = json::parse::<TaskIn>(v.to_string().as_bytes()).unwrap_err();
        let e = format!("{e:?}");
        assert!(
            e.contains("notificationCondition") && e.contains("[FAILURE, SUCCESS_FAILURE]"),
            "{e}"
        );
    }

    #[test]
    fn task_xo_shape() {
        let now = Utc::now();
        let row = TaskRow {
            id: Uuid::nil(),
            kind: "blobstore.compact".into(),
            name: "n".into(),
            enabled: true,
            alert_email: None,
            notification_condition: "FAILURE".into(),
            properties: serde_json::json!({"blobsOlderThan":"5","blobstoreName":"default"}),
            frequency: Schedule::Manual.to_value(),
            next_run: None,
            last_run: None,
            last_result: None,
            state: "WAITING".into(),
            message: None,
            created_at: now,
        };
        let s = serde_json::to_string(&row.to_xo()).unwrap();
        assert_eq!(
            s,
            "{\"id\":\"00000000-0000-0000-0000-000000000000\",\"name\":\"n\",\
             \"type\":\"blobstore.compact\",\"typeName\":\"Admin - Compact blob store\",\
             \"message\":null,\"currentState\":\"WAITING\",\"lastRunResult\":null,\
             \"nextRun\":null,\"lastRun\":null,\"schedule\":\"manual\",\
             \"properties\":{\"blobstoreName\":\"default\",\"blobsOlderThan\":\"5\"},\
             \"enabled\":true,\"alertEmail\":null,\"notificationCondition\":\"FAILURE\",\
             \"startDate\":null,\"recurringDays\":null,\"cronExpression\":null,\
             \"timeZoneOffset\":null}"
        );
    }

    #[test]
    fn cancel_without_a_run_is_false() {
        assert!(!cancel(Uuid::new_v4()));
        let id = Uuid::new_v4();
        let t = CancellationToken::new();
        running().lock().unwrap().insert(id, t.clone());
        assert!(cancel(id));
        assert!(t.is_cancelled());
    }

    #[tokio::test]
    async fn templates_by_type() {
        let r = get_template(Path("blobstore.compact".into()))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let r = get_template(Path("repository.cleanup".into()))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        let e = get_template(Path("repository.export".into()))
            .await
            .unwrap_err();
        assert_eq!(e.status(), StatusCode::NOT_FOUND);
        assert_eq!(list_templates().await.status(), StatusCode::OK);
    }
}
