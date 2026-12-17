-- Format index state (compat formats wave, PLAN-formats F0.4).
--
-- One row per repository and index scope (`""` = the whole repository, or a
-- format-specific scope such as a Debian distribution). A deploy or delete
-- sets `dirty_at`; the debounced index worker sets `built_at` when it has
-- rewritten the scope's generated files. A scope whose `dirty_at` is later
-- than its `built_at` (or never built) is rebuilt at startup, so a restart
-- between a deploy and its indexing loses nothing.
CREATE TABLE IF NOT EXISTS compat_fmt_index_state (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    scope         TEXT NOT NULL DEFAULT '',
    dirty_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    built_at      TIMESTAMPTZ,
    PRIMARY KEY (repository_id, scope)
);
