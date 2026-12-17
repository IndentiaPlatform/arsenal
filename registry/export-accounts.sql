-- Private, read-only snapshot. Never export credentials, authenticators or sessions.
-- Flatten only grants that apply to existing repositories. A conditioned rule
-- suppresses the entire user/repository pair to avoid widening its scope.
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SELECT json_build_object('type','header', 'count', count(*)) FROM users;
WITH principals AS (
    SELECT id AS uid, id AS pid, CASE WHEN is_service_account THEN 'service_account' ELSE 'user' END AS kind
    FROM users
    UNION ALL SELECT user_id, group_id, 'group' FROM user_group_members
), rules AS (
    SELECT pr.uid, r.id AS rid, p.actions, p.conditions
    FROM principals pr
    JOIN permissions p ON p.principal_type = pr.kind AND p.principal_id = pr.pid
    JOIN repositories r ON (p.target_type = 'repository' AND p.target_id = r.id)
                       OR (p.target_type = 'project' AND p.target_id = r.project_id)
), candidates AS (
    SELECT uid, rid, unnest(actions) AS action FROM rules
    UNION
    SELECT ra.user_id, ra.repository_id, unnest(role.permissions)
    FROM role_assignments ra JOIN roles role ON role.id = ra.role_id
    WHERE ra.repository_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM rules WHERE uid = ra.user_id AND rid = ra.repository_id
    )
), grants AS (
    SELECT c.uid, r.key, array_agg(DISTINCT c.action ORDER BY c.action) AS actions
    FROM candidates c JOIN repositories r ON c.rid = r.id
    WHERE c.action IN ('read','write','delete')
      AND NOT EXISTS (SELECT 1 FROM rules p WHERE p.uid = c.uid AND p.rid = c.rid AND p.conditions <> '{}'::jsonb)
    GROUP BY c.uid, r.key
)
SELECT json_build_object(
   'sourceId', u.id, 'name', u.username, 'wasActive', u.is_active, 'wasAdmin', u.is_admin,
   'grants', COALESCE((SELECT json_agg(json_build_object('repository',g.key,'actions',g.actions) ORDER BY g.key)
                        FROM grants g WHERE g.uid = u.id), '[]'::json)
) FROM users u ORDER BY u.id;
SELECT json_build_object('type','complete', 'count', count(*)) FROM users;
COMMIT;
