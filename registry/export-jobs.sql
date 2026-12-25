-- Stop enqueueing and drain all live workers before exporting. A running
-- lease cannot be safely transferred to a different queue.
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
DO $$ BEGIN
  IF EXISTS (SELECT 1 FROM scan_queue WHERE state = 'running') THEN
    RAISE EXCEPTION 'Running scans must finish or be requeued before export';
  END IF;
END $$;
SELECT json_build_object('type','header','count',count(*)) FROM scan_queue;
SELECT json_build_object(
    'id',q.id,'kind',q.kind,'state',q.state,'attempts',q.attempts,'maxAttempts',q.max_attempts,
    'createdAt',floor(extract(epoch FROM q.created_at)*1000)::bigint,
    'nextAttemptAt',ceil(extract(epoch FROM q.next_attempt_at)*1000)::bigint,
    'priority',q.priority,'repository',r.key,'path',a.path,'artifactId',q.artifact_id,
    'cachePath',q.cache_path,'digest',coalesce(q.digest,btrim(a.checksum_sha256)),
    'size',coalesce(q.size_bytes,a.size_bytes),
    'ecosystem',q.expected_ecosystem,'name',q.expected_name,'version',q.expected_version,
    'requeue',q.requeue,'bypassDedup',q.bypass_dedup,
    'prepared',q.prepared IS NOT NULL
) FROM scan_queue q
LEFT JOIN artifacts a ON a.id=q.artifact_id AND NOT a.is_deleted
LEFT JOIN repositories r ON r.id=coalesce(a.repository_id,q.repository_id)
ORDER BY q.id;
SELECT json_build_object('type','complete','count',count(*)) FROM scan_queue;
COMMIT;
