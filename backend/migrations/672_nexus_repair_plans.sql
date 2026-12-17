-- Nexus data repair (reconciliation) plans (wave nexus, N5.9, REQ-NEXUS-SYSTEM-025).
--
-- `POST /service/rest/v1/plan` records one plan per repository of each
-- selected blob store. `configuration` is the `blobstore.planReconciliation`
-- task's configuration with the request's query parameters applied (string
-- values, as Nexus keeps them). The details are the storage scrub findings
-- (migration 249) of that repository inside the plan window, copied when the
-- plan is made so a later scrub does not rewrite an existing plan.
CREATE TABLE IF NOT EXISTS nexus_repair_plans (
    id            SERIAL PRIMARY KEY,
    task_id       UUID NOT NULL,
    repository    TEXT,
    blob_store    TEXT NOT NULL,
    state         TEXT NOT NULL DEFAULT 'PLANNED',
    created       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    started       TIMESTAMPTZ,
    configuration JSONB NOT NULL DEFAULT '{}'::jsonb
);

CREATE TABLE IF NOT EXISTS nexus_repair_plan_details (
    id            SERIAL PRIMARY KEY,
    plan_id       INTEGER NOT NULL REFERENCES nexus_repair_plans (id) ON DELETE CASCADE,
    blob_id       TEXT NOT NULL,
    repository    TEXT,
    date_path_ref TEXT,
    path          TEXT,
    action        TEXT NOT NULL,
    state         TEXT NOT NULL DEFAULT 'PLANNED',
    reason        TEXT,
    asset_name    TEXT
);

CREATE INDEX IF NOT EXISTS idx_nexus_repair_plan_details_plan
    ON nexus_repair_plan_details (plan_id, id);
