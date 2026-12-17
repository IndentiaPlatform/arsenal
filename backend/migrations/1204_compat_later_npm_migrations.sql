-- npm strict-layout conversion jobs (wave `rest`, compat/PLAN-rest.md task 3.12,
-- REQ-LATER-MISC-018): one job per repository, `status` one of ACCEPTED,
-- IN_PROGRESS, COMPLETED, CANCELED, FAILED. Removed with the repository.
CREATE TABLE IF NOT EXISTS compat_lt_npm_migrations (
    repository_id UUID PRIMARY KEY REFERENCES repositories(id) ON DELETE CASCADE,
    job_id        TEXT NOT NULL,
    status        TEXT NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
