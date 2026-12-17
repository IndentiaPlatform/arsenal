-- Paths a Nexus proxy remembers as missing upstream (wave nexus, N3.3,
-- REQ-NEXUS-CONTENT-023).
--
-- The native proxy service writes its negative-cache entry as a storage
-- sidecar only; nothing lists those entries per repository. For a repository
-- configured through the Nexus API, with `negativeCache.enabled`, the path is
-- recorded here when the entry is written so
-- `POST /v1/repositories/{name}/invalidate-cache` can drop every one of them.
-- A row outliving its entry is harmless: invalidating a gone entry is a no-op.
CREATE TABLE IF NOT EXISTS nexus_negative_cache (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    path          TEXT NOT NULL,
    cached_at     TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, path)
);
