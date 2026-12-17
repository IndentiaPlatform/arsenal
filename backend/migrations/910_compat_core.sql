-- Compat wave "core" shared tables (compat/PLAN-core.md task 1.1).
-- Wave migrations are numbered 900-999 so they never collide with the MVP
-- compat migrations (4xx) or upstream ones.

-- Checksums a client sent with a deploy (`X-Checksum-Md5` / `X-Checksum-Sha1`,
-- or a `PUT <file>.sha1` sidecar). Artifactory keeps them next to the ones it
-- computed: AQL `original_md5` / `original_sha1` and the storage API
-- `originalChecksums` (REQ-AF-SEARCH-006, 030; REQ-AF-STORAGE-008).
CREATE TABLE IF NOT EXISTS compat_client_checksums (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    path          TEXT NOT NULL,
    md5           TEXT,
    sha1          TEXT,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (repository_id, path)
);

-- A build number can carry several runs (one per `started`), as on the
-- original (REQ-AF-BUILDS-003, 004): the key becomes (name, number, started).
-- Existing rows keep their key, which is unique under the wider one too.
ALTER TABLE compat_build_info DROP CONSTRAINT IF EXISTS compat_build_info_pkey;
ALTER TABLE compat_build_info ADD CONSTRAINT compat_build_info_pkey
    PRIMARY KEY (name, number, started);

-- The build-info repository a run is stored in (the original's
-- `artifactory-build-info`, or a project's own build repository).
ALTER TABLE compat_build_info
    ADD COLUMN IF NOT EXISTS repo TEXT NOT NULL DEFAULT 'artifactory-build-info';

CREATE INDEX IF NOT EXISTS idx_compat_build_info_number
    ON compat_build_info (name, number, started DESC);
