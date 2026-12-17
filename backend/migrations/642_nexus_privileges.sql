-- Nexus privileges created through the REST API (wave nexus, N4.3).
--
-- Only the privileges a client creates are stored. The built-ins (`nx-all`,
-- `nx-users-read`, `nx-script-*-browse`, `nx-repository-view-*-*-read`, ...)
-- and the per-repository generated privileges
-- (`nx-repository-{view,admin}-<fmt>-<repo>-<action>`) are computed from
-- their name and from the repositories, so creating or deleting a
-- repository through any API adds or removes them without a write here.
--
-- `attrs` holds the type fields as the REST API spells them:
-- `domain`, `pattern`, `format`, `repository`, `contentSelector`,
-- `scriptName` and `actions` (upper-case, in the order given).
CREATE TABLE IF NOT EXISTS nexus_privileges (
    name        TEXT PRIMARY KEY,
    type        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    read_only   BOOLEAN NOT NULL DEFAULT false,
    attrs       JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
