-- Federation full-sync info files (compat/PLAN-core.md task 2.1.2,
-- REQ-AF-REPOS-035): `POST /artifactory/api/federation/fullsync/repo/<file>`
-- stores the body under `jfrog-full-sync-info/<file>`; GET returns it,
-- DELETE removes it.
CREATE TABLE IF NOT EXISTS compat_federation_files (
    name       TEXT PRIMARY KEY,
    body       BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
