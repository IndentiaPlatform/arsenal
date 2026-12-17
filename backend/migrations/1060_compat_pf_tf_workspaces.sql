-- Terraform backend workspaces (compat/PLAN-access.md task 12.6,
-- REQ-ACCESS-107): the tfe v2 workspaces of a `terraformbackend` local
-- repository, as created under /artifactory/api/terraform/remote/v2. A
-- workspace belongs to its repository and goes with it.
CREATE TABLE IF NOT EXISTS compat_pf_tf_workspaces (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    locked        BOOLEAN NOT NULL DEFAULT false,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (repository_id, name)
);
