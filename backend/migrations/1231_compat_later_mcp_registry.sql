-- AI Catalog MCP Registry (wave `rest`, compat/PLAN-rest.md task 5.3): custom MCP
-- servers registered through POST /ml/core/api/v1/mcp-registry/custom-server while
-- the `ai_catalog.enabled` switch (compat_lt_settings) is on. One row per server
-- name; `spec` is the registration as answered (header schemas only, never values).
CREATE TABLE IF NOT EXISTS compat_lt_mcp_servers (
    name        TEXT PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('remote', 'local')),
    project_key TEXT NOT NULL,
    spec        JSONB NOT NULL,
    created_by  TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
