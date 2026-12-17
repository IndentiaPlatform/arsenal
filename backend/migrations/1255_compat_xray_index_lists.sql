-- Wave scan, phase 2 (compat/PLAN-scan.md task 2.3): the build and release-bundle v2
-- indexing lists, their include/exclude patterns, and the per-repository Xray
-- configuration (`repos_config`, retention).
--
-- Build names are plain text: a deleted build keeps its entry (REQ-XRAY-DATA-010).
-- Bundle entries are pruned when their bundle is gone (REQ-XRAY-DATA-011). No native
-- or other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_index_builds (
    name     TEXT PRIMARY KEY,
    added_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS compat_xr_index_rbv2 (
    repository_key TEXT NOT NULL,
    name           TEXT NOT NULL,
    added_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (repository_key, name)
);

-- One row per indexing kind (`builds`, `release_bundles_v2`).
CREATE TABLE IF NOT EXISTS compat_xr_index_patterns (
    kind             TEXT PRIMARY KEY,
    include_patterns JSONB NOT NULL DEFAULT '[]'::jsonb,
    exclude_patterns JSONB NOT NULL DEFAULT '[]'::jsonb,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS compat_xr_repos_config (
    repository_id UUID PRIMARY KEY REFERENCES repositories(id) ON DELETE CASCADE,
    config        JSONB NOT NULL,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
