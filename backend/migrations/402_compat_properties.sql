-- Artifactory item properties (compat layer, PLAN 1.4/1.5).
--
-- Artifactory properties are multi-valued (`k=a,b` is two values of `k`) and
-- sit on files and folders alike, so they cannot live in `artifact_labels`
-- (one value per key, files only). A row is one value of one key on one
-- path of a repository; `path` is the repository-relative path without a
-- leading slash, as `artifacts.path` stores it. Written by the deploy matrix
-- parameters (`PUT <repo>/<path>;k=v`) and read by the storage API.
CREATE TABLE IF NOT EXISTS compat_properties (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    path          TEXT NOT NULL,
    key           TEXT NOT NULL,
    value         TEXT NOT NULL DEFAULT '',
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (repository_id, path, key, value)
);

CREATE INDEX IF NOT EXISTS idx_compat_properties_key_value
    ON compat_properties (key, value);
