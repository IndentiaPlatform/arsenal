-- Per-item download statistics of the Artifactory storage API `?stats`
-- (smart remotes, REQ-AF-FORMATS-JVM-023): local downloads counted on the
-- content read path, remote downloads pushed by smart remotes downstream.
CREATE TABLE IF NOT EXISTS compat_download_stats (
    repository_id             UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    path                      TEXT NOT NULL,
    download_count            BIGINT NOT NULL DEFAULT 0,
    last_downloaded           BIGINT NOT NULL DEFAULT 0,
    last_downloaded_by        TEXT,
    remote_download_count     BIGINT NOT NULL DEFAULT 0,
    remote_last_downloaded    BIGINT NOT NULL DEFAULT 0,
    remote_last_downloaded_by TEXT,
    PRIMARY KEY (repository_id, path)
);
