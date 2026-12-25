-- Read-only migration input. Run against a consistent, quiescent source.
-- Use psql -X -qAt -v ON_ERROR_STOP=1. Never export credentials or auth rows.
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SELECT json_build_object('type','header', 'count', count(*))
FROM artifacts WHERE NOT is_deleted;
SELECT json_build_object(
  'id', a.id, 'repositoryId', r.id, 'repository', r.key, 'path', a.path,
  'name', a.name, 'version', a.version, 'format', r.format, 'visibility', r.visibility,
  'size', a.size_bytes, 'sha256', btrim(a.checksum_sha256), 'key', a.storage_key,
  'backend', r.storage_backend, 'contentType', a.content_type,
  'createdAt', a.created_at,
  'sourceUnheld', (a.quarantine_status IS NULL AND a.quarantine_until IS NULL AND a.quarantine_source IS NULL
                    AND r.repo_type = 'local' AND r.format = 'generic'), 'quarantine', COALESCE(a.quarantine_status,'unknown')
)
FROM artifacts a JOIN repositories r ON r.id = a.repository_id
WHERE NOT a.is_deleted ORDER BY a.id;
SELECT json_build_object('type','complete', 'count', count(*))
FROM artifacts WHERE NOT is_deleted;
COMMIT;
