-- Terraform backend workspaces and state versions (compat formats wave,
-- PLAN-formats C3, REQ-AF-FORMATS-CLOUD-015).
--
-- A `terraformbackend` repository is a tfe v2 "organization"; its
-- workspaces carry the lock, every state version points at the repository
-- file holding the state (encrypted when the repository's `encryptStates`
-- is on). Ids are the tfe ones (`ws-...`, `sv-...`).
CREATE TABLE IF NOT EXISTS compat_fmt_tf_workspaces (
    id            TEXT PRIMARY KEY,
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    locked        BOOLEAN NOT NULL DEFAULT false,
    lock_reason   TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (repository_id, name)
);

CREATE TABLE IF NOT EXISTS compat_fmt_tf_state_versions (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES compat_fmt_tf_workspaces(id) ON DELETE CASCADE,
    serial       BIGINT NOT NULL,
    lineage      TEXT,
    md5          TEXT,
    path         TEXT NOT NULL,
    encrypted    BOOLEAN NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS compat_fmt_tf_state_versions_ws
    ON compat_fmt_tf_state_versions (workspace_id, created_at DESC);
