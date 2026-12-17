-- Wave scan, phase 5 (compat/PLAN-scan.md task 5.1): graph scans.
--
-- `compat_xr_graph_scans` keeps one `POST /xray/api/v1/scan/graph` for seven
-- days: the dependency tree as sent, the query (watches, repo_path), and once
-- the background job has run, its outcome (components with their impact paths
-- and licences, and the issue hits matched through the `compat_xr_issues`
-- registry). The answer is rendered from the outcome and the live registry on
-- every read, so later enrichment shows up.
--
-- `compat_xr_component_licenses` caches the licences of components no
-- indexed artifact carries, as read from the deps.dev package API. No native
-- or other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_graph_scans (
    id          UUID PRIMARY KEY,
    root        TEXT NOT NULL,
    request     JSONB NOT NULL,
    watches     TEXT[] NOT NULL DEFAULT '{}',
    repo_path   TEXT,
    status      TEXT NOT NULL DEFAULT 'pending',
    outcome     JSONB,
    error       TEXT,
    created_by  TEXT NOT NULL DEFAULT '',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_graph_scans_created
    ON compat_xr_graph_scans (created_at);

CREATE TABLE IF NOT EXISTS compat_xr_component_licenses (
    component_id  TEXT PRIMARY KEY,
    licenses      TEXT[] NOT NULL DEFAULT '{}',
    fetched_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
