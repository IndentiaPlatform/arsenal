WITH candidates AS (
    SELECT DISTINCT same.id AS artifact_id, same.repository_id, same.checksum_sha256
    FROM (SELECT DISTINCT artifact_id FROM scan_findings WHERE is_acknowledged) acked
    JOIN artifacts a ON a.id = acked.artifact_id AND NOT a.is_deleted
    JOIN artifacts same
      ON same.repository_id = a.repository_id
     AND same.checksum_sha256 = a.checksum_sha256
     AND NOT same.is_deleted
),
current_rows AS (
    SELECT
        c.repository_id,
        c.checksum_sha256,
        sf.finding_class,
        finding_advisory_key(sf.cve_id, sf.title) AS advisory_key,
        finding_component_key(sf.affected_component) AS component_key,
        finding_component_key(sf.affected_version) AS component_version_key,
        finding_severity_rank(sf.severity) AS severity_rank,
        sf.is_acknowledged,
        sf.acknowledged_by,
        sf.acknowledged_reason,
        sf.acknowledged_at
    FROM candidates c
    JOIN registry_scan_ids cs ON cs.artifact_id = c.artifact_id
    JOIN scan_findings sf
      ON sf.scan_result_id = cs.scan_result_id
     AND sf.artifact_id = c.artifact_id
),
decided AS (
    SELECT
        repository_id,
        checksum_sha256,
        finding_class,
        advisory_key,
        component_key,
        component_version_key,
        MAX(severity_rank) AS max_severity_rank,
        json_group_array(acknowledged_reason ORDER BY acknowledged_at DESC NULLS LAST)->>0 AS reason,
        json_group_array(acknowledged_by ORDER BY acknowledged_at DESC NULLS LAST)->>0 AS acknowledged_by,
        MAX(acknowledged_at) AS acknowledged_at
    FROM current_rows
    GROUP BY repository_id, checksum_sha256, finding_class, advisory_key,
             component_key, component_version_key
    HAVING MIN(is_acknowledged)
),
inserted AS MATERIALIZED (
    SELECT gen_random_uuid() AS id, d.*
    FROM decided d
)
INSERT INTO finding_acknowledgements (
    id, lineage_id, repository_id, checksum_sha256, finding_class, advisory_key,
    component_key, component_version_key, max_severity_rank, reason,
    acknowledged_by, acknowledged_at, created_via
)
SELECT
    id, id, repository_id, checksum_sha256, finding_class, advisory_key,
    component_key, component_version_key, max_severity_rank, reason,
    acknowledged_by, COALESCE(acknowledged_at, clock_time()), 'migration'
FROM inserted WHERE true ON CONFLICT DO NOTHING;
