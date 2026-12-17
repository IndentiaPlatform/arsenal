-- Artifactory-compatible replication configurations (compat/PLAN-core.md
-- task 2.6.1; REQ-AF-REPOS-018..023, 036).
--
-- One row per replication target. A local repository can push to several
-- targets (`api/replications/multiple/<key>`); a remote repository pulls
-- from its own upstream, which is stored as `url IS NULL`.
--
-- `password_enc` holds the target password encrypted with
-- `services::encryption::encrypt_credentials` (the same helper the fork uses
-- for stored credentials); it is never rendered back in clear text.
CREATE TABLE IF NOT EXISTS compat_replications (
    id                          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    repository_id               UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    url                         TEXT,
    username                    TEXT,
    password_enc                BYTEA,
    enabled                     BOOLEAN NOT NULL DEFAULT TRUE,
    cron_exp                    TEXT,
    sync_deletes                BOOLEAN NOT NULL DEFAULT FALSE,
    sync_properties             BOOLEAN NOT NULL DEFAULT TRUE,
    sync_statistics             BOOLEAN NOT NULL DEFAULT FALSE,
    socket_timeout_millis       INTEGER NOT NULL DEFAULT 15000,
    replication_key             TEXT NOT NULL,
    enable_event_replication    BOOLEAN NOT NULL DEFAULT FALSE,
    path_prefix                 TEXT,
    include_path_prefix_pattern TEXT,
    exclude_path_prefix_pattern TEXT,
    disable_proxy               BOOLEAN NOT NULL DEFAULT FALSE,
    check_binary_existence      BOOLEAN NOT NULL DEFAULT FALSE,
    last_status                 TEXT NOT NULL DEFAULT 'never_run',
    last_completed              TIMESTAMPTZ,
    target_status               JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at                  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at                  TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- At most one target per (repository, url); a pull replication (url NULL)
-- is at most one per repository.
CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_replications_target
    ON compat_replications (repository_id, url) WHERE url IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_replications_pull
    ON compat_replications (repository_id) WHERE url IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_replications_key
    ON compat_replications (replication_key);
