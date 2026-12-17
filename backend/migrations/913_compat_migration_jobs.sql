-- Repository migration jobs (compat/PLAN-core.md task 3.15, REQ-AF-STORAGE-025).
--
-- `$AF/api/v1/migrations` runs. Every repository here is already in the
-- fork's native layout, so a run has nothing to move and finishes as soon as
-- it is accepted (`DRYRUN_COMPLETED` / `COMPLETED`). The rows are the run
-- history the status, report and list endpoints answer from; they keep the
-- repository's key and type rather than a foreign key, so they outlive the
-- repository.
CREATE TABLE IF NOT EXISTS compat_migration_jobs (
    job_id         TEXT PRIMARY KEY,
    package_type   TEXT NOT NULL,
    repo_key       TEXT NOT NULL,
    repo_type      TEXT NOT NULL,
    migration_type TEXT NOT NULL,
    dry_run        BOOLEAN NOT NULL,
    status         TEXT NOT NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at    TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS compat_migration_jobs_repo
    ON compat_migration_jobs (package_type, repo_key, created_at DESC);
