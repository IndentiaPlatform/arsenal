-- Build runs in a project (wave `rest`, compat/PLAN-rest.md task 4.13,
-- REQ-LATER-MISC-046, REQ-JF-CLI-LATER-040): a run published with
-- `?project=<k>` belongs to that project's partition only; its JSON is also
-- kept at `path` in the repository `<k>-build-info`.
CREATE TABLE IF NOT EXISTS compat_lt_project_builds (
    project    TEXT NOT NULL,
    name       TEXT NOT NULL,
    number     TEXT NOT NULL,
    started    TIMESTAMPTZ NOT NULL,
    body       JSONB NOT NULL,
    path       TEXT NOT NULL,
    created_by UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (project, name, number)
);
