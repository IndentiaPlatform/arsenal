-- Artifactory v2 permission targets (compat layer, PLAN 1.6,
-- REQ-SECURITY-017..025).
--
-- A permission target is stored as its normalised Artifactory document
-- (`repo`, `build`, `releaseBundle` sections with defaults filled in). The
-- `build` and `releaseBundle` sections are kept verbatim and not enforced.
--
-- The `repo` section is enforced by materialising it into the fork's own
-- `permissions` rows (one per principal and repository, the union of every
-- target's actions), so the existing read/write gates decide access. The
-- rows the compat layer wrote are listed in `compat_permission_grants`; they
-- are recomputed from all targets after every change, and a row the fork's
-- native API owns is never touched.
CREATE TABLE IF NOT EXISTS compat_permission_targets (
    name       TEXT PRIMARY KEY,
    document   JSONB NOT NULL CHECK (jsonb_typeof(document) = 'object'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS compat_permission_grants (
    permission_id UUID PRIMARY KEY REFERENCES permissions(id) ON DELETE CASCADE
);
