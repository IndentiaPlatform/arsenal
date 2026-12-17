-- Plan 11.1 (REQ-FEDERATION-005): the single push-replication target of a
-- local repository, kept until the core wave's replication store owns
-- `api/replications`. Converting the repository to federated deletes it.
CREATE TABLE IF NOT EXISTS compat_fd_replications (
    repository_id   UUID PRIMARY KEY REFERENCES repositories(id) ON DELETE CASCADE,
    url             TEXT NOT NULL,
    username        TEXT NOT NULL DEFAULT '',
    password        BYTEA,
    replication_key TEXT NOT NULL,
    config          JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
