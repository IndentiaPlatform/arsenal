-- Nexus content selectors (wave nexus, N4.5).
--
-- A selector is a named CSEL expression (`format == "raw" and path =^ "/a/"`).
-- `repository-content-selector` privileges (nexus_privileges, migration 642)
-- reference it by name in `attrs->>'contentSelector'`; the content
-- dispatcher and the component/asset listings evaluate the expression per
-- asset path on every request, so a change applies at once. The REST API
-- only creates CSEL selectors: the type is not stored.
CREATE TABLE IF NOT EXISTS nexus_content_selectors (
    name        TEXT PRIMARY KEY,
    description TEXT,
    expression  TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
