-- Nexus file blob stores (wave nexus, N2.6, REQ-NEXUS-REPOS-029..036).
--
-- The fork's storage backends come only from the environment. The Nexus
-- `default` store is that native backend and has no row (a row named
-- `default` only carries its soft quota). Every other row is a named
-- filesystem root: a hosted repository created with it stores under
-- `<STORAGE_PATH>/<path>/<repository>` (an absolute path is used as is).
-- Repositories reference a store by name through nexus_repo_config.blob_store.
-- Names are unique ignoring case, as on Nexus.
CREATE TABLE IF NOT EXISTS nexus_blob_stores (
    name        TEXT PRIMARY KEY,
    name_lower  TEXT NOT NULL UNIQUE,
    type        TEXT NOT NULL DEFAULT 'File',
    path        TEXT NOT NULL,
    soft_quota  JSONB NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
