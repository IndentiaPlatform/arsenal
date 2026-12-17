-- Artifactory-compatible repository configuration (compat layer, PLAN 1.3).
--
-- Holds the Artifactory fields of a repository that the fork has no column
-- for (`includesPattern`, `blackedOut`, `checksumPolicyType`, the remote
-- cache periods, `defaultDeploymentRepo`, ...), plus the Artifactory
-- `rclass` / `packageType` the repository was created with: several
-- Artifactory package types share one fork format (`docker` and `oci` are
-- both served by the OCI handler), so the original name cannot be derived
-- back from `repositories.format`.
--
-- Core fields (key, description, upstream url, upstream credentials, virtual
-- members) stay in the fork's own tables. A repository created through the
-- fork's native API has no row here; the compat layer then derives
-- `rclass` / `packageType` from the repository and serves the defaults.
CREATE TABLE IF NOT EXISTS compat_repo_config (
    repository_id UUID PRIMARY KEY REFERENCES repositories(id) ON DELETE CASCADE,
    rclass        TEXT NOT NULL CHECK (rclass IN ('local', 'remote', 'virtual')),
    package_type  TEXT NOT NULL,
    config        JSONB NOT NULL DEFAULT '{}'::jsonb,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
