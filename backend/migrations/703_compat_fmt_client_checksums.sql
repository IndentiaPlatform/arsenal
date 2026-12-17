-- Client checksums of maven-family local repositories (compat formats wave,
-- PLAN-formats J4, REQ-AF-FORMATS-JVM-007).
--
-- Under `checksumPolicyType: "client-checksums"` (the default) a checksum
-- sidecar `<path>.<algo>` is served only when the client supplied that
-- checksum: either as an `X-Checksum-*` header of the deploy (`value` holds
-- the digest) or as a sidecar file of its own (`value` is NULL: the native
-- Maven route serves the stored file). A sidecar nobody supplied answers 404.
CREATE TABLE IF NOT EXISTS compat_fmt_client_checksums (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    path          TEXT NOT NULL,
    algo          TEXT NOT NULL CHECK (algo IN ('sha1', 'md5', 'sha256', 'sha512')),
    value         TEXT,
    PRIMARY KEY (repository_id, path, algo)
);
