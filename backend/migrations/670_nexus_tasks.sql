-- Nexus scheduled tasks (wave nexus, N5.2, REQ-NEXUS-SYSTEM-004..008, 034..039).
--
-- The fork runs its maintenance on fixed loops (scheduler_service.rs) and has
-- no task table, so `/service/rest/v1/tasks` stores its tasks here. A task's
-- `frequency` is the schedule the client sent (`schedule`, `startDate` in
-- epoch milliseconds rounded to the minute, `recurringDays`,
-- `cronExpression`); `next_run` is computed from it on every write and after
-- every run. The Nexus scheduler loop claims due rows with
-- `FOR UPDATE SKIP LOCKED`, so replicas never run one task twice.
CREATE TABLE IF NOT EXISTS nexus_tasks (
    id                     UUID PRIMARY KEY,
    type                   TEXT NOT NULL,
    name                   TEXT NOT NULL,
    enabled                BOOLEAN NOT NULL DEFAULT TRUE,
    alert_email            TEXT,
    notification_condition TEXT NOT NULL DEFAULT 'FAILURE',
    properties             JSONB NOT NULL DEFAULT '{}'::jsonb,
    frequency              JSONB NOT NULL DEFAULT '{"schedule":"manual"}'::jsonb,
    next_run               TIMESTAMPTZ,
    last_run               TIMESTAMPTZ,
    last_result            TEXT,
    state                  TEXT NOT NULL DEFAULT 'WAITING',
    message                TEXT,
    created_at             TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at             TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_nexus_tasks_type ON nexus_tasks (type);
CREATE INDEX IF NOT EXISTS idx_nexus_tasks_due ON nexus_tasks (next_run)
    WHERE enabled AND next_run IS NOT NULL;
