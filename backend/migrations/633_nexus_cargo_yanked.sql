-- cargo hosted repositories as Nexus serves them (PLAN-nexus N7.1,
-- REQ-NEXUS-FMT-B-003).
--
-- nexus_cargo_yanked: the crate versions yanked through
-- `DELETE <b>/api/v1/crates/<n>/<v>/yank` (a row) and unyanked again through
-- `PUT .../unyank` (the row deleted). The sparse index line the Nexus layer
-- renders carries `"yanked": true` while the row exists. `name` is the
-- lower-cased crate name, as the native rows store it.
CREATE TABLE IF NOT EXISTS nexus_cargo_yanked (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    version       TEXT NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, name, version)
);
