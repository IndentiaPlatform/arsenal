-- Terraform remote state backend workspaces (compat/PLAN-core.md task 6.1,
-- REQ-AF-STORAGE-027).
--
-- A `terraformbackend` repository is the backend's organization; each row is
-- one of its workspaces with its lock. The state itself is an ordinary file of
-- the repository, `workspaces/<name>/state.latest.json`.
CREATE TABLE IF NOT EXISTS compat_terraform_workspaces (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    locked        BOOLEAN NOT NULL DEFAULT false,
    lock_reason   TEXT,
    locked_by     TEXT,
    locked_at     TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (repository_id, name)
);
