-- LuaRocks upload ids (compat formats wave, PLAN-formats L12,
-- REQ-AF-FORMATS-LANG-033/039).
--
-- The LuaRocks upload API names a version by a numeric id: `upload` answers
-- it (`version.id`, `module.current_version_id`) and `upload_rock/<id>`
-- attaches a rock to it. One id per (repository, module, version); the
-- module id is the smallest id of its versions. The files themselves are
-- ordinary repository items under `<name>/`.
CREATE TABLE IF NOT EXISTS compat_fmt_luarocks_uploads (
    id            BIGSERIAL PRIMARY KEY,
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    version       TEXT NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (repository_id, name, version)
);
