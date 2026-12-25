-- Status history only. Exclude destinations, commands, handles, URIs,
-- credentials, error messages, leases and serialized job payloads.
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
WITH history(queue, id, state, created) AS (
  SELECT 'sync_tasks', id::text, status::text, created_at FROM sync_tasks
  UNION ALL SELECT 'backup_jobs', id::text, status::text, created_at FROM backup_jobs
  UNION ALL SELECT 'restore_jobs', id::text, status::text, created_at FROM restore_jobs
  UNION ALL SELECT 'migration_jobs', id::text, status::text, created_at FROM migration_jobs
  UNION ALL SELECT 'bundle_jobs', id::text, status::text, created_at FROM bundle_jobs
  UNION ALL SELECT 'repository_delete_jobs', id::text, status::text, created_at FROM repository_delete_jobs
  UNION ALL SELECT 'mcp_resolve_jobs', artifact_id::text,
    CASE WHEN claim_token IS NULL THEN 'pending' ELSE 'claimed' END, created_at FROM mcp_resolve_jobs
  UNION ALL SELECT 'mcp_introspection_jobs', id::text, status::text, created_at FROM mcp_introspection_jobs
  UNION ALL SELECT 'proxy_cache_seed_jobs', id::text, status::text, created_at FROM proxy_cache_seed_jobs
  UNION ALL SELECT 'mcp_remote_seed_jobs', id::text, status::text, created_at FROM mcp_remote_seed_jobs
  UNION ALL SELECT 'nexus_tasks', id::text, state::text, created_at FROM nexus_tasks
  UNION ALL SELECT 'compat_migration_jobs', job_id, status::text, created_at FROM compat_migration_jobs
  UNION ALL SELECT 'distribution_jobs', id::text, status::text, created_at FROM distribution_jobs
), lines AS (
  SELECT 0 AS part, '' AS sortkey, json_build_object('type','header','count',count(*)) AS body FROM history
  UNION ALL
  SELECT 1, queue || '/' || id, json_build_object('queue',queue,'id',id,'state',state,
           'createdAt',floor(extract(epoch FROM created)*1000)::bigint) FROM history
  UNION ALL
  SELECT 2,'',json_build_object('type','complete','count',count(*)) FROM history
)
SELECT body FROM lines ORDER BY part, sortkey;
COMMIT;
