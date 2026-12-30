//! Xray database updates (plan task 9.2; REQ-XRAY-DATA-005, 104, best
//! effort 122 and 123).
//!
//! The original syncs a vulnerability database into its own store. We read
//! advisories live from OSV/NVD and cache them on `compat_xr_issues`, so a
//! "sync" here re-queues the cached OSV reads that are older than a day
//! ([`REFRESH_AGE`]): the enrichment worker then reads them again. Nothing is
//! downloaded in the request, so a sync ends at once and the state stays
//! `Normal`; a second start right after the first is another (empty) run,
//! never a second concurrent one.
//!
//! - `GET updates/getStatus` → `{"last_updated","state","sync_mode","status"}`.
//!   `last_updated` is the last sync, else the newest OSV read, else the
//!   time this process started. `sync_mode` is always `online`.
//! - `POST updates/start` and the internal
//!   `POST internal/updates/vulnerability/premium` run a sync and answer the
//!   status.
//! - `GET updates/generateDownloadCommand` → the `jf xr offline-update`
//!   snippet for our licence id and version.
//! - `POST updates/startOfflineSync` → empty `200`. We keep no update
//!   directory, so there is never a package to read and `sync_mode` stays
//!   `online` (REQ-XRAY-DATA-123).
//! - `updates/<source>/{status,startOnline,startOffline,abort}` →
//!   `400 Updater for <source> not found`: we run no per-stream updater.
//!
//! The last sync is kept in `compat_xr_settings` under [`SYNC_KEY`], a name
//! no `configuration/*` route serves; no migration.

use std::sync::OnceLock;

use arsenal_store::StorePool;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::xray::system::XRAY_VERSION;
use crate::compat::xray::wire::{error, XrayAdmin};

/// The `compat_xr_settings` row holding the last sync.
pub const SYNC_KEY: &str = "updates/lastSync";
/// The licence id the download command names.
pub const LICENSE_ID: &str = "arsenal-oss";
/// The state of an idle updater, as the trial reports it.
pub const STATE_NORMAL: &str = "Normal";
/// The `status` after a sync (or before the first one).
pub const STATUS_DONE: &str = "Done";
/// A cached OSV read older than this is re-queued by a sync.
pub const REFRESH_AGE: &str = "1 day";

pub fn routes() -> Router<SharedState> {
    // Fix the fallback `last_updated` when the routes are built.
    started_at();
    Router::new()
        .route("/xray/api/v1/updates/getStatus", get(get_status))
        .route("/xray/api/v1/updates/start", post(start))
        .route(
            "/xray/api/v1/internal/updates/vulnerability/premium",
            post(start),
        )
        .route(
            "/xray/api/v1/updates/generateDownloadCommand",
            get(download_command),
        )
        .route("/xray/api/v1/updates/startOfflineSync", post(offline_sync))
        .route("/xray/api/v1/updates/{source}/status", get(unknown_updater))
        .route(
            "/xray/api/v1/updates/{source}/startOnline",
            post(unknown_updater),
        )
        .route(
            "/xray/api/v1/updates/{source}/startOffline",
            post(unknown_updater),
        )
        .route("/xray/api/v1/updates/{source}/abort", post(unknown_updater))
}

/// When this process started serving: the `last_updated` of an instance
/// that never read an advisory.
fn started_at() -> DateTime<Utc> {
    static STARTED: OnceLock<DateTime<Utc>> = OnceLock::new();
    *STARTED.get_or_init(Utc::now)
}

/// The status document for a last update at `last`.
pub fn status_doc(last: DateTime<Utc>) -> Value {
    json!({
        "last_updated": last.to_rfc3339_opts(SecondsFormat::Millis, true),
        "state": STATE_NORMAL,
        "sync_mode": "online",
        "status": STATUS_DONE,
    })
}

/// The `generateDownloadCommand` answer.
pub fn download_doc() -> Value {
    json!({
        "snippet": format!(
            "jf xr offline-update --license-id={LICENSE_ID} --version={XRAY_VERSION} \
             --stream=public_data --periodic"
        )
    })
}

/// `400 Updater for <source> not found`.
pub fn unknown_updater_error(source: &str) -> Response {
    error(
        StatusCode::BAD_REQUEST,
        format!("Updater for {source} not found"),
    )
}

fn db_error(e: arsenal_store::Error) -> XrayError {
    tracing::warn!(error = %e, "compat xray updates query failed");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

/// The last update: the last sync, else the newest OSV read, else
/// [`started_at`].
pub async fn last_updated(db: &StorePool) -> Result<DateTime<Utc>, XrayError> {
    let at: Option<DateTime<Utc>> = arsenal_store::query_scalar(
        "SELECT COALESCE(
           (SELECT (value->>'last_updated')::timestamptz FROM compat_xr_settings WHERE name = $1),
           (SELECT max(osv_at) FROM compat_xr_issues))",
    )
    .bind(SYNC_KEY)
    .fetch_one(db)
    .await
    .map_err(db_error)?;
    Ok(at.unwrap_or_else(started_at))
}

/// Run a sync: re-queue stale OSV reads and record the run. Returns the time
/// it ran.
pub async fn sync(db: &StorePool) -> Result<DateTime<Utc>, XrayError> {
    let mut tx = db.begin().await.map_err(db_error)?;
    // One sync at a time: a concurrent start waits and then finds the
    // queue already refreshed.
    arsenal_store::query("SELECT registry_tx_lease(hashtext($1))")
        .bind(SYNC_KEY)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    let requeued = arsenal_store::query(
        "UPDATE compat_xr_issues SET osv_at = NULL, osv_tries = 0 \
         WHERE provider <> 'Custom' AND osv_at < now() - $1::interval",
    )
    .bind(REFRESH_AGE)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?
    .rows_affected();
    let now = Utc::now();
    arsenal_store::query(
        "INSERT INTO compat_xr_settings (name, value) VALUES ($1, $2)
         ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(SYNC_KEY)
    .bind(json!({
        "last_updated": now.to_rfc3339_opts(SecondsFormat::Millis, true),
        "requeued": requeued,
    }))
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    Ok(now)
}

async fn get_status(_admin: XrayAdmin, State(state): State<SharedState>) -> Response {
    match last_updated(&state.db).await {
        Ok(at) => Json(status_doc(at)).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn start(_admin: XrayAdmin, State(state): State<SharedState>) -> Response {
    match sync(&state.db).await {
        Ok(at) => Json(status_doc(at)).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn download_command(_admin: XrayAdmin) -> Json<Value> {
    Json(download_doc())
}

async fn offline_sync(_admin: XrayAdmin) -> StatusCode {
    StatusCode::OK
}

async fn unknown_updater(_admin: XrayAdmin, Path(source): Path<String>) -> Response {
    unknown_updater_error(&source)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    async fn body_of(r: Response) -> (StatusCode, Value) {
        let status = r.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let b = axum::body::to_bytes(r.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&b).unwrap())
    }

    #[test]
    fn status_has_the_observed_fields() {
        let at = DateTime::parse_from_rfc3339("2026-12-16T10:11:12.345Z")
            .unwrap()
            .with_timezone(&Utc);
        let s = status_doc(at);
        assert_eq!(s["last_updated"], "2026-12-16T10:11:12.345Z");
        assert_eq!(s["state"], STATE_NORMAL);
        assert_eq!(s["sync_mode"], "online");
        assert!(s["status"].is_string());
    }

    #[test]
    fn download_command_names_our_version() {
        let s = download_doc()["snippet"].as_str().unwrap().to_string();
        assert_eq!(
            s,
            format!(
                "jf xr offline-update --license-id={LICENSE_ID} --version={XRAY_VERSION} \
                 --stream=public_data --periodic"
            )
        );
        assert!(!LICENSE_ID.contains(' '));
    }

    #[tokio::test]
    async fn unknown_updaters_are_refused_with_the_original_text() {
        let (status, body) = body_of(unknown_updater_error("public_data")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({"error": "Updater for public_data not found"}));
    }

    #[test]
    fn the_start_time_is_fixed() {
        assert_eq!(started_at(), started_at());
    }
}
