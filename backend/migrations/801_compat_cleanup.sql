-- Cleanup / retention (Artifactory-compatible `/artifactory/api/cleanup`,
-- `/artifactory/api/retention`, `api/replications`; compat/PLAN-lifecycle.md
-- task 0.5).
--
-- Policies span repositories and projects, AND their conditions and keep a run
-- history with reports, which the fork's per-repository `lifecycle_policies`
-- cannot express; deletion itself goes through native `artifacts` and the
-- trash. Every table is prefixed `compat_cu_`.

-- Cleanup policies. The full client document (searchCriteria, cronExp, ...) is
-- kept as sent plus derived fields; `enabled` and the run state are columns so
-- the scheduler and the views can filter without parsing JSON.
CREATE TABLE IF NOT EXISTS compat_cu_policies (
    policy_key  TEXT PRIMARY KEY,
    item_type   TEXT NOT NULL
        CHECK (item_type IN ('package', 'artifact', 'build', 'releaseBundle')),
    enabled     BOOLEAN NOT NULL DEFAULT false,
    project_key TEXT,
    document    JSONB NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_compat_cu_policies_item_type
    ON compat_cu_policies (item_type);

-- Policy runs. `trigger_id` is the client-visible run id. Runs keep the policy
-- key as text without a foreign key: a deleted policy keeps its runs in the
-- retention impact view (REQ-AF-CLEANUP-020).
CREATE TABLE IF NOT EXISTS compat_cu_runs (
    trigger_id      BIGSERIAL PRIMARY KEY,
    policy_key      TEXT NOT NULL,
    item_type       TEXT NOT NULL,
    dry_run         BOOLEAN NOT NULL DEFAULT false,
    manual          BOOLEAN NOT NULL DEFAULT true,
    status          TEXT NOT NULL DEFAULT 'RUNNING'
        CHECK (status IN ('RUNNING', 'COMPLETED', 'FAILED', 'STOPPED')),
    stop_requested  BOOLEAN NOT NULL DEFAULT false,
    total_items     BIGINT NOT NULL DEFAULT 0,
    cleaned_items   BIGINT NOT NULL DEFAULT 0,
    failed_items    BIGINT NOT NULL DEFAULT 0,
    bytes_processed BIGINT NOT NULL DEFAULT 0,
    candidates      JSONB NOT NULL DEFAULT '[]'::jsonb,
    report_path     TEXT,
    started_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at     TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_compat_cu_runs_policy
    ON compat_cu_runs (policy_key, trigger_id DESC);
CREATE INDEX IF NOT EXISTS idx_compat_cu_runs_started
    ON compat_cu_runs (started_at);

-- Same-host push replications (REQ-AF-CLEANUP-021). The target is a URL whose
-- last path segment names a local repository on this host.
CREATE TABLE IF NOT EXISTS compat_cu_replications (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    repo_key          TEXT NOT NULL,
    url               TEXT NOT NULL,
    target_repo_key   TEXT,
    sync_deletes      BOOLEAN NOT NULL DEFAULT false,
    sync_properties   BOOLEAN NOT NULL DEFAULT true,
    enabled           BOOLEAN NOT NULL DEFAULT true,
    cron_exp          TEXT,
    document          JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_run_at       TIMESTAMPTZ,
    last_run_status   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (repo_key, url)
);
