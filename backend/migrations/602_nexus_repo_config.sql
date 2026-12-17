-- Nexus-only repository settings (wave nexus, N2.1).
--
-- One row per native repository created or updated through the Nexus API.
-- The repository itself (key, format, type, upstream URL, credentials,
-- group members) stays in the native tables; `document` holds the Nexus
-- fields the fork has no column for (writePolicy, strict content type,
-- format blocks, negativeCache, ...). Secrets never go in here.
-- A native repository without a row is rendered with Nexus defaults.
CREATE TABLE IF NOT EXISTS nexus_repo_config (
    repository_id UUID PRIMARY KEY REFERENCES repositories(id) ON DELETE CASCADE,
    nexus_format  TEXT NOT NULL,
    nexus_type    TEXT NOT NULL,
    name_lower    TEXT NOT NULL UNIQUE,
    document      JSONB NOT NULL DEFAULT '{}'::jsonb,
    blob_store    TEXT NOT NULL DEFAULT 'default',
    routing_rule  TEXT NULL,
    http_port     INT NULL UNIQUE,
    https_port    INT NULL UNIQUE,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
