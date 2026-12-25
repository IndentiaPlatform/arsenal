-- Private snapshot. Never export credentials, authenticators or sessions.
-- Keep provenance so revoking a membership can remove just that group's
-- actions. A conditional rule suppresses the entire user/repository pair.
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SELECT json_build_object('type','header', 'count', count(*)) FROM users;
WITH principals AS (
    SELECT id AS uid, id AS pid, CASE WHEN is_service_account THEN 'service_account' ELSE 'user' END AS kind
    FROM users
    UNION ALL SELECT user_id, group_id, 'group' FROM user_group_members
), rules AS (
    SELECT pr.uid, r.id AS rid, p.actions, p.conditions,
           CASE WHEN pr.kind = 'group' THEN pr.pid END AS gid
    FROM principals pr
    JOIN permissions p ON p.principal_type = pr.kind AND p.principal_id = pr.pid
    JOIN repositories r ON (p.target_type = 'repository' AND p.target_id = r.id)
                       OR (p.target_type = 'project' AND p.target_id = r.project_id)
), candidates AS (
    SELECT uid, rid, gid, unnest(actions) AS action FROM rules
    UNION
    SELECT ra.user_id, ra.repository_id, NULL::uuid, unnest(role.permissions)
    FROM role_assignments ra JOIN roles role ON role.id = ra.role_id
    WHERE ra.repository_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM rules WHERE uid = ra.user_id AND rid = ra.repository_id
    )
), permitted AS (
    SELECT c.uid, r.key, c.gid, c.action
    FROM candidates c JOIN repositories r ON c.rid = r.id
    WHERE c.action IN ('read','write','delete')
      AND NOT EXISTS (SELECT 1 FROM rules p WHERE p.uid = c.uid AND p.rid = c.rid AND p.conditions <> '{}'::jsonb)
), grants AS (
    SELECT uid, key, array_agg(DISTINCT action ORDER BY action) AS actions FROM permitted GROUP BY uid,key
), sources AS (
    SELECT uid, gid, key, array_agg(DISTINCT action ORDER BY action) AS actions FROM permitted GROUP BY uid,gid,key
)
SELECT json_build_object(
   'sourceId', u.id, 'name', u.username, 'wasActive', u.is_active, 'wasAdmin', u.is_admin,
   'grants', COALESCE((SELECT json_agg(json_build_object('repository',g.key,'actions',g.actions) ORDER BY g.key)
                        FROM grants g WHERE g.uid = u.id), '[]'::json),
   'sources', COALESCE((SELECT json_agg(json_build_object('groupId',s.gid,'repository',s.key,'actions',s.actions)
                                 ORDER BY s.gid,s.key) FROM sources s WHERE s.uid=u.id), '[]'::json)
) FROM users u ORDER BY u.id;
SELECT json_build_object('type','complete','count',count(*)) FROM users;
COMMIT;
