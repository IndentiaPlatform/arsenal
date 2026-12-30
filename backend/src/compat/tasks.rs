//! Background-task registry of the compat layer (REQ-AF-STORAGE-018).
//!
//! An in-memory list of the jobs the compat layer starts in the background
//! (replication runs, storage-summary recalculation, garbage collection,
//! build rename, backfills). It is a view, not a scheduler: the caller runs
//! its job however it likes and holds a [`TaskHandle`] for its duration.
//! Dropping the handle marks the task `stopped` (or `failed` when
//! [`TaskHandle::fail`] was called first), so a job that panics or returns
//! early is never shown as running forever.
//!
//! `GET /artifactory/api/tasks` (instance-wide admin) lists them as
//! `{"tasks":[{id, type, state, description, started}]}`. Finished tasks are
//! kept up to [`MAX_FINISHED`] so a caller can see that a job it started has
//! ended; the registry is per process and starts empty.

use std::sync::{Arc, Mutex, OnceLock};

use axum::{routing::get, Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;

use super::auth::{unscoped_admin_refusal, CompatUser};
use super::error::ArtifactoryError;

/// How many finished tasks the registry keeps (oldest dropped first).
pub const MAX_FINISHED: usize = 100;

/// Lifecycle of a registered task, rendered as the original's lower-case
/// state names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Stopped,
    Failed,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Running => "running",
            TaskState::Stopped => "stopped",
            TaskState::Failed => "failed",
        }
    }
}

/// One registered task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskEntry {
    pub id: String,
    pub kind: String,
    pub state: TaskState,
    pub description: String,
    pub started: DateTime<Utc>,
}

impl TaskEntry {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "type": self.kind,
            "state": self.state.as_str(),
            "description": self.description,
            "started": self.started.to_rfc3339_opts(SecondsFormat::Millis, true),
        })
    }
}

/// The registry. One process-wide instance lives behind [`registry`]; tests
/// build their own.
#[derive(Debug, Default)]
pub struct TaskRegistry {
    entries: Mutex<Vec<TaskEntry>>,
}

impl TaskRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a running task and return the handle that ends it.
    pub fn start(
        self: &Arc<Self>,
        kind: impl Into<String>,
        description: impl Into<String>,
    ) -> TaskHandle {
        let id = Uuid::new_v4().simple().to_string();
        let entry = TaskEntry {
            id: id.clone(),
            kind: kind.into(),
            state: TaskState::Running,
            description: description.into(),
            started: Utc::now(),
        };
        let mut entries = self.lock();
        entries.push(entry);
        prune(&mut entries);
        TaskHandle {
            registry: Arc::clone(self),
            id,
            failed: false,
        }
    }

    /// Every task, oldest first.
    pub fn list(&self) -> Vec<TaskEntry> {
        self.lock().clone()
    }

    /// Whether a task of `kind` is running (lets a job refuse a second
    /// concurrent run of itself).
    pub fn is_running(&self, kind: &str) -> bool {
        self.lock()
            .iter()
            .any(|e| e.kind == kind && e.state == TaskState::Running)
    }

    fn set_state(&self, id: &str, state: TaskState) {
        let mut entries = self.lock();
        if let Some(e) = entries.iter_mut().find(|e| e.id == id) {
            e.state = state;
        }
        prune(&mut entries);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<TaskEntry>> {
        // A panic while holding the lock leaves plain data behind; keep going.
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Drop the oldest finished tasks beyond [`MAX_FINISHED`]; running tasks are
/// never dropped.
fn prune(entries: &mut Vec<TaskEntry>) {
    let finished = entries
        .iter()
        .filter(|e| e.state != TaskState::Running)
        .count();
    let mut excess = finished.saturating_sub(MAX_FINISHED);
    if excess == 0 {
        return;
    }
    entries.retain(|e| {
        if excess > 0 && e.state != TaskState::Running {
            excess -= 1;
            false
        } else {
            true
        }
    });
}

/// Ownership of one running task. Dropping it ends the task.
#[derive(Debug)]
pub struct TaskHandle {
    registry: Arc<TaskRegistry>,
    id: String,
    failed: bool,
}

impl TaskHandle {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Mark the task failed; it ends when the handle is dropped.
    pub fn fail(&mut self) {
        self.failed = true;
    }
}

impl Drop for TaskHandle {
    fn drop(&mut self) {
        let state = if self.failed {
            TaskState::Failed
        } else {
            TaskState::Stopped
        };
        self.registry.set_state(&self.id, state);
    }
}

/// The process-wide registry.
pub fn registry() -> &'static Arc<TaskRegistry> {
    static REGISTRY: OnceLock<Arc<TaskRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Arc::new(TaskRegistry::new()))
}

/// Register a task in the process-wide registry.
pub fn start(kind: impl Into<String>, description: impl Into<String>) -> TaskHandle {
    registry().start(kind, description)
}

/// `GET /artifactory/api/tasks`, mounted by [`super::router`].
pub fn routes() -> Router<SharedState> {
    Router::new().route("/artifactory/api/tasks", get(list_tasks))
}

async fn list_tasks(CompatUser(user): CompatUser) -> Result<Json<Value>, ArtifactoryError> {
    if let Some(msg) = unscoped_admin_refusal(&user) {
        return Err(ArtifactoryError::forbidden(msg));
    }
    Ok(Json(tasks_body(&registry().list())))
}

fn tasks_body(entries: &[TaskEntry]) -> Value {
    json!({ "tasks": entries.iter().map(TaskEntry::to_json).collect::<Vec<_>>() })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_drop_stops_and_fail_marks_failed() {
        let reg = Arc::new(TaskRegistry::new());
        let ok = reg.start("gc", "Garbage collection");
        let mut bad = reg.start("replication", "Push a -> b");
        assert!(reg.is_running("gc"));
        let ok_id = ok.id().to_string();
        drop(ok);
        bad.fail();
        drop(bad);
        let list = reg.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, ok_id);
        assert_eq!(list[0].state, TaskState::Stopped);
        assert_eq!(list[1].state, TaskState::Failed);
        assert!(!reg.is_running("gc"));
    }

    #[test]
    fn prune_keeps_running_and_newest_finished() {
        let reg = Arc::new(TaskRegistry::new());
        let running = reg.start("long", "still going");
        for i in 0..(MAX_FINISHED + 5) {
            drop(reg.start("short", format!("job {i}")));
        }
        let list = reg.list();
        assert_eq!(list.len(), MAX_FINISHED + 1);
        assert_eq!(list[0].id, running.id());
        assert_eq!(list[1].description, "job 5");
        assert_eq!(
            list.last().unwrap().description,
            format!("job {}", MAX_FINISHED + 4)
        );
    }

    #[test]
    fn body_shape_matches_api_tasks() {
        let reg = Arc::new(TaskRegistry::new());
        let _h = reg.start("storage-summary", "Recalculate storage summary");
        let body = tasks_body(&reg.list());
        let t = &body["tasks"][0];
        assert_eq!(t["type"], "storage-summary");
        assert_eq!(t["state"], "running");
        assert_eq!(t["description"], "Recalculate storage summary");
        assert!(t["id"].as_str().is_some_and(|s| s.len() == 32));
        assert!(t["started"].as_str().is_some_and(|s| s.ends_with('Z')));
        assert_eq!(tasks_body(&[])["tasks"], json!([]));
    }

    #[test]
    fn state_names() {
        assert_eq!(TaskState::Running.as_str(), "running");
        assert_eq!(TaskState::Stopped.as_str(), "stopped");
        assert_eq!(TaskState::Failed.as_str(), "failed");
    }
}
