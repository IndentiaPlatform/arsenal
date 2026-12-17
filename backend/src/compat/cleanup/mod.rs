//! Cleanup and retention (wave `lifecycle`, area `af-cleanup`): cleanup
//! policies, runs and reports and retention views. (Replication is the core
//! wave's `compat::replication`.)
//!
//! The concrete handlers land task by task; paths not yet handled fall
//! through to the compat placeholders (`501`).

pub mod archive_entry;
pub mod crud;
pub mod eligibility;
pub mod internal;
pub mod model;
pub mod policy;
pub mod reports;
pub mod retention;
pub mod run;
pub mod select;
pub mod validate;
pub mod views;

use axum::{
    routing::{get, post, put},
    Router,
};

use crate::api::SharedState;

/// The cleanup routes, mounted inside the authenticated chain of
/// [`super::router`].
pub fn routes() -> Router<SharedState> {
    let runs = format!("{}/policies/runs", model::CU);
    Router::new()
        .merge(model::routes())
        .merge(crud::routes())
        .merge(retention::routes())
        .merge(internal::routes())
        // `api/replications/<key>` and `api/replication/{<key>,execute/<key>}`
        // are served by the core wave's `compat::replication` (same-host and
        // cross-host push, pull, scheduler), reached through `yielded`.
        .route(&eligibility::path(), post(eligibility::validate_packages))
        .route(&views::runs_view_path(), get(views::runs_view))
        .route(&views::policies_view_path(), get(views::policies_view))
        .route(&reports::summary_path(), get(reports::summary_report))
        .route(&reports::download_path(), get(reports::download_report))
        .route(&format!("{runs}/:run_id"), put(run::stop))
        .route(&format!("{runs}/:key/:trigger"), get(views::run_details))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn routes_build() {
        let _ = super::routes();
    }

    /// Task 0.5: the cleanup schema lives in one 8xx migration and every
    /// table carries the `compat_cu_` prefix.
    #[test]
    fn migration_801_creates_the_cleanup_tables() {
        let sql = include_str!("../../../migrations/801_compat_cleanup.sql");
        for table in [
            "compat_cu_policies",
            "compat_cu_runs",
            "compat_cu_replications",
        ] {
            assert!(
                sql.contains(&format!("CREATE TABLE IF NOT EXISTS {table} (")),
                "{table}"
            );
        }
        let created = sql.matches("CREATE TABLE IF NOT EXISTS ").count();
        let prefixed = sql.matches("CREATE TABLE IF NOT EXISTS compat_cu_").count();
        assert_eq!(created, prefixed, "every new table is compat_cu_-prefixed");
        assert!(sql.contains("trigger_id      BIGSERIAL PRIMARY KEY"));
    }

    /// Review finding A6: the same-host replication store of 801 lost its
    /// module in the merge (core's `compat::replication` owns replication),
    /// so migration 1211 drops it, and no code reads or writes it any more.
    #[test]
    fn the_801_replication_table_is_dropped_and_unused() {
        let sql = include_str!("../../../migrations/1211_compat_drop_orphan_tables.sql");
        assert!(sql.contains("DROP TABLE IF EXISTS compat_cu_replications;"));
        let sources = [
            include_str!("archive_entry.rs"),
            include_str!("crud.rs"),
            include_str!("eligibility.rs"),
            include_str!("internal.rs"),
            include_str!("model.rs"),
            include_str!("policy.rs"),
            include_str!("reports.rs"),
            include_str!("retention.rs"),
            include_str!("run.rs"),
            include_str!("select.rs"),
            include_str!("validate.rs"),
            include_str!("views.rs"),
        ];
        let table = ["compat_cu", "_replications"].concat();
        for src in sources {
            assert!(!src.contains(&table));
        }
    }
}
