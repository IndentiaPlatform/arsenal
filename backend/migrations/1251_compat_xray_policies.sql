-- Wave scan, phase 1 (compat/PLAN-scan.md tasks 1.2 and 1.3): Xray policies and watches.
--
-- `compat_xr_policies` holds one row per policy (v1 and v2 share it). `rules` is the
-- stored rule list (criteria and actions as given, the binary-schema-only keys dropped);
-- the v1 and v2 views are computed by `compat::xray::policy_model`.
-- `compat_xr_watches` / `compat_xr_watch_policies` are the v2 watches and their assigned
-- policies; a policy cannot be deleted while a watch assigns it (REQ-SCAN-033).
-- No native or other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_policies (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name        TEXT NOT NULL UNIQUE,
    project_key TEXT,
    type        TEXT NOT NULL CHECK (type IN ('security', 'license', 'operational_risk')),
    description TEXT,
    rules       JSONB NOT NULL DEFAULT '[]',
    author      TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL,
    modified_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_policies_project
    ON compat_xr_policies (project_key) WHERE project_key IS NOT NULL;

CREATE TABLE IF NOT EXISTS compat_xr_watches (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name        TEXT NOT NULL UNIQUE,
    project_key TEXT,
    description TEXT,
    active      BOOLEAN NOT NULL DEFAULT false,
    resources   JSONB NOT NULL DEFAULT '[]',
    doc         JSONB NOT NULL DEFAULT '{}',
    created_by  TEXT NOT NULL DEFAULT '',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    modified_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS compat_xr_watch_policies (
    watch_id  UUID NOT NULL REFERENCES compat_xr_watches(id) ON DELETE CASCADE,
    policy_id UUID NOT NULL REFERENCES compat_xr_policies(id) ON DELETE RESTRICT,
    position  INT NOT NULL DEFAULT 0,
    PRIMARY KEY (watch_id, policy_id)
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_watch_policies_policy
    ON compat_xr_watch_policies (policy_id);
