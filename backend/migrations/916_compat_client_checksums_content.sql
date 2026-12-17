-- A client checksum (`X-Checksum-Sha1/-Md5`, a `PUT <file>.sha1` sidecar)
-- belongs to the content it was sent for, not to the path: after a delete
-- and a re-upload of other content the old value must no longer be served
-- as the file's `.sha1` or `originalSha1` (M7 of the wave-core review).
-- Readers only use a row whose `sha256` is the live artifact's.
ALTER TABLE compat_client_checksums ADD COLUMN IF NOT EXISTS sha256 TEXT;

-- Existing rows belong to the content stored at their path now, if any.
UPDATE compat_client_checksums c SET sha256 = btrim(a.checksum_sha256::text)
  FROM artifacts a
 WHERE a.repository_id = c.repository_id
   AND btrim(a.path, '/') = btrim(c.path, '/')
   AND a.is_deleted = false
   AND c.sha256 IS NULL;
DELETE FROM compat_client_checksums WHERE sha256 IS NULL;
