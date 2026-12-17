-- Nexus docker/OCI blob ETag (PLAN-nexus N6.1, REQ-NEXUS-FMT-A-024).
--
-- Nexus answers a blob GET/HEAD with `ETag: "<sha1 of the blob>"`. The native
-- registry stores blobs by their sha256 only, so the sha1 is computed once
-- (on the first read through the Nexus layer) and kept here. A blob is
-- content-addressed, so the sha1 is a function of the digest alone and the
-- row is valid for every repository holding that digest.
CREATE TABLE IF NOT EXISTS nexus_docker_blob_sha1 (
    digest TEXT PRIMARY KEY,
    sha1 TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
