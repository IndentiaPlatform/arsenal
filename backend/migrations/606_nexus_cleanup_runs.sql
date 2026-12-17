-- Nexus "run cleanup now" records (wave nexus, N2.4, REQ-NEXUS-REPOS-145).
--
-- One row per POST /service/rest/v1/cleanup/run, read back by
-- GET /service/rest/v1/cleanup/run/{id}. `repository` and `policy` are the
-- names as sent (a run outlives a rename or delete of either).
CREATE TABLE IF NOT EXISTS nexus_cleanup_runs (
    id                 UUID PRIMARY KEY,
    repository         TEXT NOT NULL,
    policy             TEXT,
    status             TEXT NOT NULL,
    components_deleted BIGINT,
    component_count    BIGINT,
    duration_ms        BIGINT,
    error              TEXT,
    dry_run            BOOLEAN NOT NULL DEFAULT false,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS nexus_cleanup_runs_created_at_idx
    ON nexus_cleanup_runs (created_at);
