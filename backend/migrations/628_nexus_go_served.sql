-- Go GOPROXY answers served by a Nexus hosted repository (PLAN-nexus N6.5,
-- REQ-NEXUS-FMT-A-071).
--
-- Nexus keeps a module's `@v/list` and `@latest` as assets (without a
-- component) once a client has asked for them. They have no native file:
-- the Nexus layer renders them from the module's zips, and records here
-- which of them have been served so the asset listing shows them.
CREATE TABLE IF NOT EXISTS nexus_go_served (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    module        TEXT NOT NULL, -- the !-escaped module path
    file          TEXT NOT NULL, -- '@v/list' or '@latest'
    served_at     TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, module, file)
);
