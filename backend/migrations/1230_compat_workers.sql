-- Worker service of the compat layer (PLAN-rest 5.1, wave rest). Served only
-- while the `workers.enabled` setting (compat_lt_settings) is on.

-- One row per worker. `definition` is the stored worker as the API returns it
-- (without secrets); `secrets` is the AES-GCM ciphertext of a JSON object
-- key -> value, never returned; `state` is the persisted context.state.
CREATE TABLE IF NOT EXISTS compat_wk_workers (
    key          TEXT PRIMARY KEY,
    project_key  TEXT,
    action       TEXT NOT NULL,
    enabled      BOOLEAN NOT NULL DEFAULT false,
    definition   JSONB NOT NULL,
    secrets      BYTEA,
    secret_keys  JSONB NOT NULL DEFAULT '[]'::jsonb,
    state        JSONB NOT NULL DEFAULT '{}'::jsonb,
    version      BIGINT NOT NULL DEFAULT 1,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS compat_wk_workers_action ON compat_wk_workers (action);

-- Execution history: one record per recorded run (failures always, successes
-- with debug or forceRecord).
CREATE TABLE IF NOT EXISTS compat_wk_executions (
    id          UUID PRIMARY KEY,
    worker_key  TEXT NOT NULL,
    start_ms    BIGINT NOT NULL,
    record      JSONB NOT NULL
);
CREATE INDEX IF NOT EXISTS compat_wk_executions_worker ON compat_wk_executions (worker_key, start_ms DESC);

-- Alerts keyed by worker.
CREATE TABLE IF NOT EXISTS compat_wk_alerts (
    worker_key  TEXT NOT NULL,
    id          TEXT NOT NULL,
    record      JSONB NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (worker_key, id)
);
