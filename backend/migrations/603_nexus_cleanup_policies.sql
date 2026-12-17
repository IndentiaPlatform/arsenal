-- Nexus cleanup policies (wave nexus, N2.4).
--
-- A Nexus cleanup policy is a native lifecycle policy (lifecycle_policies),
-- assigned to its repositories through lifecycle_policy_repositories, so the
-- native lifecycle executor runs it. This row keeps what the fork has no
-- column for: the Nexus name rules, the format and the criteria as sent.
-- Criteria the native executor cannot express exactly (release type, asset
-- regex) leave the native policy disabled rather than widen the delete.
CREATE TABLE IF NOT EXISTS nexus_cleanup_policies (
    lifecycle_policy_id UUID PRIMARY KEY REFERENCES lifecycle_policies(id) ON DELETE CASCADE,
    name        TEXT NOT NULL UNIQUE,
    name_lower  TEXT NOT NULL UNIQUE,
    format      TEXT NOT NULL,
    notes       TEXT NULL,
    criteria    JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
