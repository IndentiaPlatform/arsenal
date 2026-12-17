-- Nexus npm package roots (PLAN-nexus N6.3, REQ-NEXUS-FMT-A-045..055).
--
-- Nexus keeps an npm package document ("package root") per hosted package:
-- the publish documents merged (versions verbatim, dist-tags, readme,
-- time), a revision counter (`_rev` "1", "2", ...) and a document a
-- `PUT /<pkg>/-rev/<rev>` replaces without touching the tarballs. The
-- native handler builds its packument from the artifact rows, so it cannot
-- carry any of that. Tarball URLs are stored as the bare file name and
-- rendered below `/repository/<r>/` on the way out. `tarball_meta` keeps the
-- description and keywords of each version's tarball `package.json`, which
-- `/-/v1/search` shows and matches (not the publish document's).
CREATE TABLE IF NOT EXISTS nexus_npm_packages (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    doc           JSONB NOT NULL,
    rev           BIGINT NOT NULL DEFAULT 1,
    tarball_meta  JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    modified_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, name)
);
