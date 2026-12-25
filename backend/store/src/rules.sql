-- Invariants are applied to a working projection before publication. Replicas
-- replay the complete row changes, without issuing these side effects again.
-- The same guard covers direct, replicated and maintenance writes. A
-- same-digest republish can refresh metadata but never rename a locked tag.
CREATE TRIGGER protect_oci_tag_move BEFORE UPDATE ON oci_tags
WHEN (OLD.manifest_digest <> NEW.manifest_digest OR
      OLD.repository_id <> NEW.repository_id OR
      OLD.name <> NEW.name OR OLD.tag <> NEW.tag)
 AND EXISTS (SELECT 1 FROM system_settings s
   WHERE s.key='registry.policy.'||OLD.repository_id AND registry_locks_tag(s.value,OLD.tag)) BEGIN
  SELECT registry_raise('OCI tag is immutable');
END;
CREATE TRIGGER protect_oci_tag_delete BEFORE DELETE ON oci_tags
WHEN EXISTS (SELECT 1 FROM system_settings s
   WHERE s.key='registry.policy.'||OLD.repository_id AND registry_locks_tag(s.value,OLD.tag)) BEGIN
  SELECT registry_raise('OCI tag is immutable');
END;
CREATE TRIGGER remove_registry_policy AFTER DELETE ON repositories BEGIN
  DELETE FROM system_settings WHERE key='registry.policy.'||OLD.id;
END;
CREATE TRIGGER token_scope AFTER INSERT ON api_token_repositories BEGIN
  UPDATE api_tokens SET repository_restricted=true WHERE id=NEW.token_id;
END;
CREATE TRIGGER token_revocation AFTER UPDATE OF revoked_at ON api_tokens
WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL BEGIN
  SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','api_token_revoked','token_id',NEW.id));
END;
CREATE TRIGGER deactivate_user AFTER UPDATE OF is_active ON users
WHEN OLD.is_active AND NOT NEW.is_active BEGIN
  SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','user_api_tokens_invalidated','user_id',NEW.id));
END;
CREATE TRIGGER change_provider AFTER UPDATE OF auth_provider ON users
WHEN NEW.auth_provider <> 'local' AND OLD.auth_provider='local' BEGIN
  UPDATE api_tokens SET revoked_at=clock_time()
   WHERE user_id=NEW.id AND name='artifactory-encrypted-password' AND revoked_at IS NULL;
END;
CREATE TRIGGER user_removed AFTER DELETE ON users BEGIN
  DELETE FROM permissions WHERE principal_type IN ('user','service_account') AND principal_id=OLD.id;
  SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','user_api_tokens_invalidated','user_id',OLD.id));
END;
CREATE TRIGGER group_removed AFTER DELETE ON groups BEGIN
  DELETE FROM permissions WHERE principal_type='group' AND principal_id=OLD.id;
  SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER project_removed AFTER DELETE ON projects BEGIN
  DELETE FROM compat_lc_lifecycles WHERE project_key=OLD.key;
  DELETE FROM compat_lc_stages WHERE project_key=OLD.key;
  DELETE FROM compat_lc_event_subscriptions WHERE project_key=OLD.key;
END;
-- Notify once, after any legacy is_public write has been normalized. Package
-- activity updates updated_at but does not change repository cache entries.
CREATE TRIGGER repository_changed AFTER UPDATE ON repositories
WHEN NEW.is_public=(NEW.visibility='public') AND (
  (OLD.key IS DISTINCT FROM NEW.key) OR (OLD.format IS DISTINCT FROM NEW.format) OR (OLD.repo_type IS DISTINCT FROM NEW.repo_type)
  OR (OLD.upstream_url IS DISTINCT FROM NEW.upstream_url) OR (OLD.storage_backend IS DISTINCT FROM NEW.storage_backend)
  OR (OLD.storage_path IS DISTINCT FROM NEW.storage_path) OR (OLD.is_public IS DISTINCT FROM NEW.is_public)
  OR (OLD.promotion_only IS DISTINCT FROM NEW.promotion_only) OR (OLD.age_gate_enabled IS DISTINCT FROM NEW.age_gate_enabled)
  OR (OLD.age_gate_min_age_days IS DISTINCT FROM NEW.age_gate_min_age_days) OR (OLD.age_gate_mode IS DISTINCT FROM NEW.age_gate_mode)
  OR (OLD.curation_enabled IS DISTINCT FROM NEW.curation_enabled) OR (OLD.curation_default_action IS DISTINCT FROM NEW.curation_default_action)
  OR (OLD.visibility IS DISTINCT FROM NEW.visibility)
) BEGIN
  SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','repository_changed','old_key',OLD.key,'new_key',NEW.key));
END;
CREATE TRIGGER repository_removed AFTER DELETE ON repositories BEGIN
  SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','repository_deleted','key',OLD.key));
END;
CREATE TRIGGER visibility_insert AFTER INSERT ON repositories
WHEN NEW.is_public IS DISTINCT FROM (NEW.visibility='public') BEGIN
  SELECT CASE WHEN NEW.is_public AND NEW.visibility IS NOT NULL THEN registry_raise('contradictory visibility') END;
  UPDATE repositories SET visibility=COALESCE(NEW.visibility,CASE WHEN NEW.is_public THEN 'public' ELSE 'private' END),
    is_public=COALESCE(NEW.visibility='public',NEW.is_public) WHERE id=NEW.id;
END;
CREATE TRIGGER visibility_update AFTER UPDATE OF visibility,is_public ON repositories
WHEN NEW.is_public IS DISTINCT FROM (NEW.visibility='public') BEGIN
  SELECT CASE WHEN NEW.visibility IS NULL THEN registry_raise('visibility is required') END;
  UPDATE repositories SET
    visibility=CASE WHEN (OLD.visibility IS DISTINCT FROM NEW.visibility) THEN NEW.visibility WHEN NEW.is_public THEN 'public' ELSE 'private' END,
    is_public=CASE WHEN (OLD.visibility IS DISTINCT FROM NEW.visibility) THEN NEW.visibility='public' ELSE NEW.is_public END
    WHERE id=NEW.id;
END;
CREATE TRIGGER artifact_created AFTER INSERT ON artifacts BEGIN
  UPDATE artifacts SET
    origin=CASE WHEN NEW.origin IS NULL OR NEW.origin='{}' THEN
      (SELECT json_patch(json_object('v',1,'kind',CASE repo_type WHEN 'remote' THEN 'proxy' WHEN 'virtual' THEN 'virtual' ELSE 'hosted' END,'repository_key',key),
               json_object('upstream_url',ak_normalize_upstream_url(upstream_url))) FROM repositories WHERE id=NEW.repository_id)
      WHEN json_type(NEW.origin,'$.upstream_url')='text' THEN json_set(NEW.origin,'$.upstream_url',ak_normalize_upstream_url(NEW.origin->>'upstream_url'))
      ELSE NEW.origin END,
    search_vector=lower(NEW.name||' '||NEW.path||' '||coalesce(NEW.version,'')),
    deleted_at=CASE WHEN NEW.is_deleted THEN coalesce(NEW.deleted_at,clock_time()) END
    WHERE id=NEW.id;
END;
CREATE TRIGGER artifact_origin_immutable BEFORE UPDATE OF origin ON artifacts
WHEN OLD.origin IS NOT NULL AND OLD.origin<>'{}' AND (NEW.origin IS DISTINCT FROM OLD.origin)
 AND (json_type(OLD.origin,'$.upstream_url') IS DISTINCT FROM 'text' OR
      NEW.origin IS DISTINCT FROM json_set(OLD.origin,'$.upstream_url',ak_normalize_upstream_url(OLD.origin->>'upstream_url')))
 -- One-way provenance backfill: an artifact imported before source metadata
 -- was preserved was stamped `hosted` at insert. A backfill may relabel that
 -- row `migration` in the same repository, but never the reverse and never
 -- any other origin transition.
 -- The test on NEW comes first and is never NULL: clearing the origin must
 -- not make the whole condition NULL, which would let the update through.
 AND NOT (
      NEW.origin IS NOT NULL AND (json_type(NEW.origin,'$.kind') IS NOT DISTINCT FROM 'text')
      AND json_type(OLD.origin,'$.kind')='text' AND (OLD.origin->>'kind')='hosted' AND (NEW.origin->>'kind')='migration'
      AND (NEW.origin->>'repository_key')=(OLD.origin->>'repository_key')
 ) BEGIN
  SELECT registry_raise('artifact origin is immutable');
END;
CREATE TRIGGER artifact_deleted AFTER UPDATE OF is_deleted ON artifacts
WHEN (OLD.is_deleted IS DISTINCT FROM NEW.is_deleted) BEGIN
  UPDATE artifacts SET deleted_at=CASE WHEN NEW.is_deleted THEN
    CASE WHEN (NEW.deleted_at IS NOT DISTINCT FROM OLD.deleted_at) THEN clock_time() ELSE NEW.deleted_at END END WHERE id=NEW.id;
END;
CREATE TRIGGER artifact_renamed AFTER UPDATE OF name,path,version ON artifacts BEGIN
  UPDATE artifacts SET search_vector=lower(NEW.name||' '||NEW.path||' '||coalesce(NEW.version,'')) WHERE id=NEW.id;
END;
CREATE TRIGGER mcp_check BEFORE INSERT ON artifacts
WHEN NEW.path LIKE 'servers/%/server.json' AND EXISTS(
 SELECT 1 FROM mcp_version_tombstones t JOIN repositories r ON t.repository_id=r.id
 WHERE t.repository_id=NEW.repository_id AND t.name=NEW.name AND t.version=NEW.version AND r.format='mcp')
BEGIN SELECT registry_raise('mcp_version_tombstones'); END;
CREATE TRIGGER mcp_reserve AFTER INSERT ON artifacts
WHEN NEW.path LIKE 'servers/%/server.json' AND EXISTS(SELECT 1 FROM repositories WHERE id=NEW.repository_id AND format='mcp')
BEGIN INSERT INTO mcp_version_tombstones(repository_id,name,version,first_artifact_id)
 VALUES(NEW.repository_id,NEW.name,NEW.version,NEW.id) ON CONFLICT DO NOTHING; END;
CREATE TRIGGER staged_upload_removed AFTER DELETE ON upload_sessions
WHEN OLD.staged_in_storage AND OLD.staging_purged_at IS NULL AND OLD.staging_storage_backend IS NOT NULL BEGIN
  INSERT INTO upload_staging_orphans(session_id,total_chunks,storage_backend,storage_path)
  VALUES(OLD.id,OLD.total_chunks,OLD.staging_storage_backend,coalesce(OLD.staging_storage_path,'')) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER proxy_download AFTER INSERT ON proxy_download_statistics
WHEN NEW.repository_id IS NULL AND NEW.proxy_cache_id IS NOT NULL BEGIN
  UPDATE proxy_download_statistics SET (repository_id,path)=
    (SELECT repository_id,path FROM proxy_cache_artifacts WHERE id=NEW.proxy_cache_id) WHERE id=NEW.id;
END;
CREATE TRIGGER oci_lease AFTER INSERT ON oci_gc_candidates WHEN NEW.source_repository_id IS NULL BEGIN
 UPDATE oci_gc_candidates SET leased_at=NEW.recorded_at WHERE id=NEW.id;
END;
CREATE TRIGGER oci_lease_updated AFTER UPDATE OF recorded_at ON oci_gc_candidates WHEN (NEW.recorded_at IS DISTINCT FROM OLD.recorded_at) BEGIN
 UPDATE oci_gc_candidates SET leased_at=NEW.recorded_at WHERE id=NEW.id;
END;
CREATE TRIGGER permissions_INSERT AFTER INSERT ON permissions BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER user_group_members_INSERT AFTER INSERT ON user_group_members BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER user_roles_INSERT AFTER INSERT ON user_roles BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER lifecycle_INSERT AFTER INSERT ON lifecycle_policy_repositories BEGIN
 UPDATE lifecycle_policies SET repository_id=(SELECT CASE WHEN count(*)=1 THEN min(repository_id) END
   FROM lifecycle_policy_repositories WHERE policy_id=lifecycle_policies.id),updated_at=clock_time()
 WHERE id IN (NEW.policy_id);
END;
CREATE TRIGGER ledger_artifacts_INSERT AFTER INSERT ON artifacts BEGIN
 INSERT INTO repository_usage_ledger(repository_id,hosted_bytes) VALUES(NEW.repository_id,CASE WHEN NOT NEW.is_deleted AND NEW.storage_key NOT LIKE 'proxy-cache/%' AND NEW.storage_key NOT LIKE 'oci-manifests/%' THEN NEW.size_bytes ELSE 0 END)
 ON CONFLICT(repository_id) DO UPDATE SET hosted_bytes=hosted_bytes+excluded.hosted_bytes,updated_at=clock_time();
END;
CREATE TRIGGER ledger_proxy_cache_artifacts_INSERT AFTER INSERT ON proxy_cache_artifacts BEGIN
 INSERT INTO repository_usage_ledger(repository_id,proxy_bytes) VALUES(NEW.repository_id,NEW.size_bytes)
 ON CONFLICT(repository_id) DO UPDATE SET proxy_bytes=proxy_bytes+excluded.proxy_bytes,updated_at=clock_time();
END;
CREATE TRIGGER ledger_oci_blobs_INSERT AFTER INSERT ON oci_blobs BEGIN
 INSERT INTO repository_usage_ledger(repository_id,oci_bytes) VALUES(NEW.repository_id,NEW.size_bytes)
 ON CONFLICT(repository_id) DO UPDATE SET oci_bytes=oci_bytes+excluded.oci_bytes,updated_at=clock_time();
END;
CREATE TRIGGER permissions_UPDATE AFTER UPDATE ON permissions BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER user_group_members_UPDATE AFTER UPDATE ON user_group_members BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER user_roles_UPDATE AFTER UPDATE ON user_roles BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER lifecycle_UPDATE AFTER UPDATE ON lifecycle_policy_repositories BEGIN
 UPDATE lifecycle_policies SET repository_id=(SELECT CASE WHEN count(*)=1 THEN min(repository_id) END
   FROM lifecycle_policy_repositories WHERE policy_id=lifecycle_policies.id),updated_at=clock_time()
 WHERE id IN (OLD.policy_id,NEW.policy_id);
END;
CREATE TRIGGER ledger_artifacts_UPDATE AFTER UPDATE OF repository_id,size_bytes,is_deleted,storage_key ON artifacts BEGIN
 UPDATE repository_usage_ledger SET hosted_bytes=max(0,hosted_bytes-(CASE WHEN NOT OLD.is_deleted AND OLD.storage_key NOT LIKE 'proxy-cache/%' AND OLD.storage_key NOT LIKE 'oci-manifests/%' THEN OLD.size_bytes ELSE 0 END)),updated_at=clock_time() WHERE repository_id=OLD.repository_id;
 INSERT INTO repository_usage_ledger(repository_id,hosted_bytes) VALUES(NEW.repository_id,CASE WHEN NOT NEW.is_deleted AND NEW.storage_key NOT LIKE 'proxy-cache/%' AND NEW.storage_key NOT LIKE 'oci-manifests/%' THEN NEW.size_bytes ELSE 0 END)
 ON CONFLICT(repository_id) DO UPDATE SET hosted_bytes=hosted_bytes+excluded.hosted_bytes,updated_at=clock_time();
END;
CREATE TRIGGER ledger_proxy_cache_artifacts_UPDATE AFTER UPDATE OF repository_id,size_bytes ON proxy_cache_artifacts BEGIN
 UPDATE repository_usage_ledger SET proxy_bytes=max(0,proxy_bytes-(OLD.size_bytes)),updated_at=clock_time() WHERE repository_id=OLD.repository_id;
 INSERT INTO repository_usage_ledger(repository_id,proxy_bytes) VALUES(NEW.repository_id,NEW.size_bytes)
 ON CONFLICT(repository_id) DO UPDATE SET proxy_bytes=proxy_bytes+excluded.proxy_bytes,updated_at=clock_time();
END;
CREATE TRIGGER ledger_oci_blobs_UPDATE AFTER UPDATE OF repository_id,size_bytes ON oci_blobs BEGIN
 UPDATE repository_usage_ledger SET oci_bytes=max(0,oci_bytes-(OLD.size_bytes)),updated_at=clock_time() WHERE repository_id=OLD.repository_id;
 INSERT INTO repository_usage_ledger(repository_id,oci_bytes) VALUES(NEW.repository_id,NEW.size_bytes)
 ON CONFLICT(repository_id) DO UPDATE SET oci_bytes=oci_bytes+excluded.oci_bytes,updated_at=clock_time();
END;
CREATE TRIGGER permissions_DELETE AFTER DELETE ON permissions BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER user_group_members_DELETE AFTER DELETE ON user_group_members BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER user_roles_DELETE AFTER DELETE ON user_roles BEGIN
 SELECT registry_event('ak_cache_invalidation_v1',json_object('v',1,'kind','permissions_changed'));
END;
CREATE TRIGGER lifecycle_DELETE AFTER DELETE ON lifecycle_policy_repositories BEGIN
 UPDATE lifecycle_policies SET repository_id=(SELECT CASE WHEN count(*)=1 THEN min(repository_id) END
   FROM lifecycle_policy_repositories WHERE policy_id=lifecycle_policies.id),updated_at=clock_time()
 WHERE id IN (OLD.policy_id);
END;
CREATE TRIGGER ledger_artifacts_DELETE AFTER DELETE ON artifacts BEGIN
 UPDATE repository_usage_ledger SET hosted_bytes=max(0,hosted_bytes-(CASE WHEN NOT OLD.is_deleted AND OLD.storage_key NOT LIKE 'proxy-cache/%' AND OLD.storage_key NOT LIKE 'oci-manifests/%' THEN OLD.size_bytes ELSE 0 END)),updated_at=clock_time() WHERE repository_id=OLD.repository_id;
END;
CREATE TRIGGER ledger_proxy_cache_artifacts_DELETE AFTER DELETE ON proxy_cache_artifacts BEGIN
 UPDATE repository_usage_ledger SET proxy_bytes=max(0,proxy_bytes-(OLD.size_bytes)),updated_at=clock_time() WHERE repository_id=OLD.repository_id;
END;
CREATE TRIGGER ledger_oci_blobs_DELETE AFTER DELETE ON oci_blobs BEGIN
 UPDATE repository_usage_ledger SET oci_bytes=max(0,oci_bytes-(OLD.size_bytes)),updated_at=clock_time() WHERE repository_id=OLD.repository_id;
END;

CREATE VIEW registry_scan_ids AS
 WITH baseline AS (
    SELECT id,artifact_id,scan_type,created_at,row_number() OVER (
      PARTITION BY artifact_id,scan_type ORDER BY completed_at DESC NULLS LAST,created_at DESC
    ) AS position
    FROM scan_results WHERE status='completed'
      AND coalesce(scan_completeness,'complete')='complete' AND scan_type<>'external'
 )
 SELECT sr.id AS scan_result_id, sr.artifact_id FROM scan_results sr
 LEFT JOIN baseline b ON b.artifact_id=sr.artifact_id AND b.scan_type=sr.scan_type AND b.position=1
 WHERE b.id IS NULL OR sr.id=b.id OR sr.created_at>b.created_at;

-- Both the physical path and the metadata key may own a Conda shard.
CREATE VIEW registry_conda_mark AS SELECT id AS artifact_id FROM artifacts;
CREATE TRIGGER mark_conda INSTEAD OF INSERT ON registry_conda_mark BEGIN
 INSERT INTO conda_shard_dirty(repository_id,subdir,package_name,mark)
 SELECT repository_id,subdir,package_name,coalesce((SELECT max(mark) FROM conda_shard_dirty),0)+row_number() OVER ()
 FROM (
  SELECT a.repository_id,split_part(a.path,'/',1) AS subdir,a.name AS package_name FROM artifacts a
   WHERE a.id=NEW.artifact_id AND instr(a.path,'/')>0
  UNION
  SELECT a.repository_id,coalesce(m.metadata->>'subdir',CASE WHEN instr(a.path,'/')>0 THEN split_part(a.path,'/',1) ELSE '' END),
   coalesce(m.metadata->>'name',a.name) FROM artifacts a LEFT JOIN artifact_metadata m ON a.id=m.artifact_id WHERE a.id=NEW.artifact_id
 ) keys WHERE package_name IS NOT NULL AND EXISTS (SELECT 1 FROM repositories r WHERE r.id=keys.repository_id
   AND r.format IN ('conda','conda_native') AND r.repo_type IN ('local','staging'));
END;
CREATE TRIGGER conda_insert AFTER INSERT ON artifacts WHEN NEW.path LIKE '%.conda' OR NEW.path LIKE '%.tar.bz2' BEGIN
 INSERT INTO registry_conda_mark VALUES(NEW.id);
END;
CREATE TRIGGER conda_change AFTER UPDATE OF repository_id, path, name, version, size_bytes,
 checksum_sha256, is_deleted, quarantine_status, quarantine_until, created_at ON artifacts
 WHEN NEW.path LIKE '%.conda' OR NEW.path LIKE '%.tar.bz2' OR OLD.path LIKE '%.conda' OR OLD.path LIKE '%.tar.bz2' BEGIN
 INSERT INTO registry_conda_mark VALUES(NEW.id);
END;
CREATE TRIGGER conda_meta_insert AFTER INSERT ON artifact_metadata WHEN NEW.format IN ('conda','conda_native')
 AND EXISTS (SELECT 1 FROM artifacts a WHERE a.id=NEW.artifact_id AND (a.path LIKE '%.conda' OR a.path LIKE '%.tar.bz2')) BEGIN
 INSERT INTO registry_conda_mark VALUES(NEW.artifact_id);
END;
CREATE TRIGGER conda_meta_change AFTER UPDATE ON artifact_metadata WHEN NEW.format IN ('conda','conda_native')
 AND EXISTS (SELECT 1 FROM artifacts a WHERE a.id=NEW.artifact_id AND (a.path LIKE '%.conda' OR a.path LIKE '%.tar.bz2')) BEGIN
 INSERT INTO registry_conda_mark VALUES(NEW.artifact_id);
END;

CREATE TRIGGER format_updated AFTER UPDATE ON format_handlers BEGIN
 UPDATE format_handlers SET updated_at=clock_time() WHERE rowid=NEW.rowid;
END;
CREATE TRIGGER proxy_url_insert AFTER INSERT ON proxy_cache_artifacts
 WHEN NEW.upstream_url IS DISTINCT FROM ak_strip_url_userinfo(NEW.upstream_url) BEGIN
 UPDATE proxy_cache_artifacts SET upstream_url=ak_strip_url_userinfo(NEW.upstream_url) WHERE rowid=NEW.rowid;
END;
CREATE TRIGGER proxy_url_update AFTER UPDATE OF upstream_url ON proxy_cache_artifacts
 WHEN NEW.upstream_url IS DISTINCT FROM ak_strip_url_userinfo(NEW.upstream_url) BEGIN
 UPDATE proxy_cache_artifacts SET upstream_url=ak_strip_url_userinfo(NEW.upstream_url) WHERE rowid=NEW.rowid;
END;
CREATE TRIGGER conda_before_delete BEFORE DELETE ON artifacts
 WHEN OLD.path LIKE '%.conda' OR OLD.path LIKE '%.tar.bz2' BEGIN
 INSERT INTO registry_conda_mark VALUES(OLD.id);
END;
CREATE TRIGGER conda_previous BEFORE UPDATE OF metadata ON artifact_metadata BEGIN
 INSERT INTO registry_conda_mark SELECT OLD.artifact_id WHERE EXISTS (
   SELECT 1 FROM artifacts WHERE id=OLD.artifact_id AND (path LIKE '%.conda' OR path LIKE '%.tar.bz2'));
END;
CREATE TRIGGER conda_meta_remove BEFORE DELETE ON artifact_metadata BEGIN
 INSERT INTO registry_conda_mark SELECT OLD.artifact_id WHERE EXISTS (
   SELECT 1 FROM artifacts WHERE id=OLD.artifact_id AND (path LIKE '%.conda' OR path LIKE '%.tar.bz2'));
END;
