-- Nexus routing rules (wave nexus, N2.5, REQ-NEXUS-REPOS-024..028).
--
-- The fork has no routing rules. A rule is referenced by name from the
-- `routingRuleName` of a proxy's nexus_repo_config document; a rename
-- rewrites those references in the same transaction. Names are unique
-- case-sensitively, as on Nexus.
CREATE TABLE IF NOT EXISTS nexus_routing_rules (
    name        TEXT PRIMARY KEY,
    description TEXT NOT NULL DEFAULT '',
    mode        TEXT NOT NULL CHECK (mode IN ('ALLOW', 'BLOCK')),
    matchers    TEXT[] NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
