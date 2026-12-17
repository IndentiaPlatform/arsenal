-- The layout, artifact and dirty-root decisions are in the same revision.
CREATE VIEW rpm_layout AS
 SELECT repository_id,cast(value AS integer) AS depth
 FROM repository_config WHERE key='repodata_depth' AND cast(value AS integer)>0;

CREATE VIEW rpm_config_check AS SELECT repository_id,value FROM repository_config;
CREATE TRIGGER rpm_check INSTEAD OF INSERT ON rpm_config_check BEGIN
 SELECT registry_raise('AK_RPM_DEPTH_RANGE') WHERE NEW.value IS NULL
  OR NOT regexp('^[0-9]{1,4}$',NEW.value) OR cast(NEW.value AS integer)>1023;
 SELECT registry_raise('AK_RPM_DEPTH_UNSUPPORTED') WHERE cast(NEW.value AS integer)>0
  AND NOT EXISTS (SELECT 1 FROM repositories r WHERE r.id=NEW.repository_id
    AND r.format='rpm' AND r.repo_type='local' AND coalesce(r.format_key,'rpm')='rpm'
    AND NOT r.curation_enabled AND r.curation_source_repo_id IS NULL
    AND r.curation_target_repo_id IS NULL AND r.active_publication_id IS NULL
    AND NOT EXISTS (SELECT 1 FROM repository_versions WHERE repository_id=r.id)
    AND NOT EXISTS (SELECT 1 FROM virtual_repo_members WHERE member_repo_id=r.id)
    AND NOT EXISTS (SELECT 1 FROM repositories WHERE r.id IN (curation_source_repo_id,curation_target_repo_id)));
 SELECT registry_raise('AK_RPM_DEPTH_POPULATED') WHERE
   cast(NEW.value AS integer)<>coalesce((SELECT depth FROM rpm_layout WHERE repository_id=NEW.repository_id),0)
   AND EXISTS(SELECT 1 FROM artifacts WHERE repository_id=NEW.repository_id);
END;
CREATE TRIGGER rpm_config_insert BEFORE INSERT ON repository_config WHEN NEW.key='repodata_depth' BEGIN
 INSERT INTO rpm_config_check VALUES(NEW.repository_id,NEW.value);
END;
CREATE TRIGGER rpm_config_update BEFORE UPDATE ON repository_config BEGIN
 SELECT registry_raise('AK_RPM_DEPTH_UNSUPPORTED') WHERE OLD.key='repodata_depth'
   AND (OLD.key<>NEW.key OR OLD.repository_id<>NEW.repository_id);
 INSERT INTO rpm_config_check SELECT NEW.repository_id,NEW.value WHERE NEW.key='repodata_depth';
END;
CREATE TRIGGER rpm_config_delete BEFORE DELETE ON repository_config
 WHEN OLD.key='repodata_depth' AND EXISTS (SELECT 1 FROM repositories WHERE id=OLD.repository_id) BEGIN
 INSERT INTO rpm_config_check VALUES(OLD.repository_id,'0');
END;
CREATE TRIGGER rpm_virtual_insert BEFORE INSERT ON virtual_repo_members
 WHEN EXISTS (SELECT 1 FROM rpm_layout WHERE repository_id=NEW.member_repo_id)
 BEGIN SELECT registry_raise('AK_RPM_DEPTH_UNSUPPORTED'); END;
CREATE TRIGGER rpm_virtual_move BEFORE UPDATE OF member_repo_id ON virtual_repo_members
 WHEN EXISTS (SELECT 1 FROM rpm_layout WHERE repository_id=NEW.member_repo_id)
 BEGIN SELECT registry_raise('AK_RPM_DEPTH_UNSUPPORTED'); END;
CREATE TRIGGER rpm_version_insert BEFORE INSERT ON repository_versions
 WHEN EXISTS (SELECT 1 FROM rpm_layout WHERE repository_id=NEW.repository_id)
 BEGIN SELECT registry_raise('AK_RPM_DEPTH_UNSUPPORTED'); END;
CREATE TRIGGER rpm_version_move BEFORE UPDATE OF repository_id ON repository_versions
 WHEN EXISTS (SELECT 1 FROM rpm_layout WHERE repository_id=NEW.repository_id)
 BEGIN SELECT registry_raise('AK_RPM_DEPTH_UNSUPPORTED'); END;
CREATE TRIGGER rpm_repository_insert BEFORE INSERT ON repositories
 WHEN EXISTS (SELECT 1 FROM rpm_layout WHERE repository_id IN (NEW.curation_source_repo_id,NEW.curation_target_repo_id))
 BEGIN SELECT registry_raise('AK_RPM_DEPTH_UNSUPPORTED'); END;
CREATE TRIGGER rpm_repository_change BEFORE UPDATE OF curation_enabled,curation_source_repo_id,
 curation_target_repo_id,active_publication_id,repo_type,format,format_key ON repositories
 WHEN EXISTS (SELECT 1 FROM rpm_layout WHERE repository_id IN (NEW.curation_source_repo_id,NEW.curation_target_repo_id)
  OR (repository_id=NEW.id AND (NEW.format<>'rpm' OR coalesce(NEW.format_key,'rpm')<>'rpm' OR NEW.repo_type<>'local'
      OR NEW.curation_enabled OR NEW.curation_source_repo_id IS NOT NULL OR NEW.curation_target_repo_id IS NOT NULL
      OR NEW.active_publication_id IS NOT NULL)))
 BEGIN SELECT registry_raise('AK_RPM_DEPTH_UNSUPPORTED'); END;

CREATE VIEW rpm_package_check AS SELECT repository_id,path,checksum_sha256,storage_key FROM artifacts;
CREATE TRIGGER rpm_guard INSTEAD OF INSERT ON rpm_package_check
 WHEN EXISTS(SELECT 1 FROM rpm_layout WHERE repository_id=NEW.repository_id) BEGIN
 SELECT registry_raise('AK_RPM_DEPTH_PATH') WHERE NOT registry_rpm_valid(NEW.path,
  (SELECT depth FROM rpm_layout WHERE repository_id=NEW.repository_id));
 SELECT registry_raise('AK_RPM_DEPTH_STORAGE') WHERE NOT regexp('^[0-9a-f]{64}$',NEW.checksum_sha256)
  OR NEW.storage_key<>substr(NEW.checksum_sha256,1,2)||'/'||substr(NEW.checksum_sha256,3,2)||'/'||NEW.checksum_sha256;
END;
CREATE TRIGGER rpm_guard_insert BEFORE INSERT ON artifacts BEGIN
 INSERT INTO rpm_package_check VALUES(NEW.repository_id,NEW.path,NEW.checksum_sha256,NEW.storage_key);
END;
CREATE TRIGGER rpm_guard_update BEFORE UPDATE OF repository_id,path,checksum_sha256,storage_key ON artifacts BEGIN
 INSERT INTO rpm_package_check VALUES(NEW.repository_id,NEW.path,NEW.checksum_sha256,NEW.storage_key);
END;

CREATE VIEW rpm_mark AS SELECT repository_id,path FROM artifacts;
CREATE TRIGGER rpm_mark_root INSTEAD OF INSERT ON rpm_mark WHEN substr(NEW.path,-4)='.rpm' BEGIN
 INSERT INTO rpm_repodata_dirty(repository_id,root)
 SELECT repository_id,root FROM (
   SELECT r.id AS repository_id,registry_rpm_root(NEW.path,coalesce(l.depth,0)) AS root
   FROM repositories r LEFT JOIN rpm_layout l ON l.repository_id=r.id
   WHERE r.id=NEW.repository_id AND r.format='rpm' AND r.repo_type='local'
 ) m WHERE NOT EXISTS (SELECT 1 FROM rpm_repodata_roots x WHERE x.repository_id=m.repository_id AND x.root=m.root AND x.dirty_since IS NOT NULL)
   AND NOT EXISTS (SELECT 1 FROM rpm_repodata_dirty x WHERE x.repository_id=m.repository_id AND x.root=m.root);
END;
CREATE TRIGGER rpm_new AFTER INSERT ON artifacts WHEN substr(NEW.path,-4)='.rpm' BEGIN
 INSERT INTO rpm_mark VALUES(NEW.repository_id,NEW.path);
END;
CREATE TRIGGER rpm_change AFTER UPDATE OF repository_id,path,name,version,size_bytes,checksum_sha256,storage_key,updated_at,is_deleted ON artifacts BEGIN
 INSERT INTO rpm_mark VALUES(OLD.repository_id,OLD.path);
 INSERT INTO rpm_mark SELECT NEW.repository_id,NEW.path WHERE OLD.repository_id<>NEW.repository_id OR OLD.path<>NEW.path;
END;
CREATE TRIGGER rpm_remove AFTER DELETE ON artifacts WHEN NOT OLD.is_deleted AND substr(OLD.path,-4)='.rpm' BEGIN
 INSERT INTO rpm_mark VALUES(OLD.repository_id,OLD.path);
END;
CREATE VIEW rpm_metadata AS SELECT id FROM artifacts;
CREATE TRIGGER rpm_metadata_mark INSTEAD OF INSERT ON rpm_metadata BEGIN
 INSERT INTO rpm_mark SELECT repository_id,path FROM artifacts WHERE id=NEW.id;
 UPDATE artifacts SET updated_at=clock_time() WHERE id=NEW.id AND repository_id IN (SELECT repository_id FROM rpm_layout);
END;
CREATE TRIGGER rpm_meta_new AFTER INSERT ON artifact_metadata
 WHEN json_remove(NEW.metadata,'$.repodata_heal_failures')<>'{}' BEGIN
 INSERT INTO rpm_metadata VALUES(NEW.artifact_id);
END;
CREATE TRIGGER rpm_meta_update AFTER UPDATE ON artifact_metadata
 WHEN OLD.artifact_id<>NEW.artifact_id OR OLD.format<>NEW.format OR (OLD.properties IS DISTINCT FROM NEW.properties)
   OR json_remove(OLD.metadata,'$.repodata','$.repodata_heal_failures')<>json_remove(NEW.metadata,'$.repodata','$.repodata_heal_failures') BEGIN
 INSERT INTO rpm_metadata VALUES(NEW.artifact_id);
END;
CREATE TRIGGER rpm_meta_delete AFTER DELETE ON artifact_metadata BEGIN
 INSERT INTO rpm_metadata VALUES(OLD.artifact_id);
END;
