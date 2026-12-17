-- Nexus docker/OCI asset digests (PLAN-nexus N6.1, REQ-NEXUS-FMT-A-034).
--
-- `/v1/assets` of a docker/oci repository lists every blob (`/v2/-/blobs/<digest>`)
-- and every manifest a second time under its digest. Those assets have no
-- native `artifacts` row (blobs live in `oci_blobs`), so the md5/sha1/sha512
-- an asset document reports cannot be cached in `nexus_asset_extra`. They are
-- content-addressed: the digests are a function of the sha256 alone and one
-- row serves every repository holding the same bytes.
CREATE TABLE IF NOT EXISTS nexus_docker_digests (
    sha256          CHAR(64) PRIMARY KEY,
    checksum_md5    CHAR(32) NOT NULL,
    checksum_sha1   CHAR(40) NOT NULL,
    checksum_sha512 CHAR(128) NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
