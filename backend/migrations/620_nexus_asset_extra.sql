-- Nexus asset attributes the native artifacts table does not keep (wave nexus,
-- N3.1, REQ-NEXUS-CONTENT-001).
--
-- `/v1/assets` reports md5/sha1/sha256/sha512 of every asset, the uploading
-- client's address and a blob reference. The native row carries sha256 (and
-- usually md5/sha1); the missing digests are computed lazily from the stored
-- blob and cached here, tagged with the sha256 they were computed for, so a
-- replaced blob (ALLOW re-deploy keeps the row) is re-hashed. The uploader
-- address is recorded by the Nexus content dispatcher after a successful PUT.
CREATE TABLE IF NOT EXISTS nexus_asset_extra (
    artifact_id     UUID PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    digests_for     CHAR(64),
    checksum_md5    CHAR(32),
    checksum_sha1   CHAR(40),
    checksum_sha512 CHAR(128),
    uploader_ip     VARCHAR(64),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
