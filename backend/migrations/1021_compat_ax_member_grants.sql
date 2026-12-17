-- Review M3/M4: which actions of a native `permissions` row the Access
-- member sync added (as opposed to the native grant API). The sync only
-- adds or removes these, so it never overwrites or deletes a native grant,
-- and it can tell a member a native admin removed. `target_type` is
-- 'project' or 'repository' (roles not covering every environment are
-- granted per repository).
CREATE TABLE IF NOT EXISTS compat_ax_member_grants (
    project_id     UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    principal_type TEXT NOT NULL CHECK (principal_type IN ('user', 'group')),
    principal_id   UUID NOT NULL,
    target_type    TEXT NOT NULL CHECK (target_type IN ('project', 'repository')),
    target_id      UUID NOT NULL,
    added          TEXT[] NOT NULL DEFAULT '{}',
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, principal_type, principal_id, target_type, target_id)
);

-- Rows the old sync wrote for current Access members: it never derived
-- `admin`, so every other action of such a row counts as compat-added.
INSERT INTO compat_ax_member_grants
    (project_id, principal_type, principal_id, target_type, target_id, added)
SELECT m.project_id, p.principal_type, p.principal_id, 'project', m.project_id,
       ARRAY(SELECT a FROM unnest(p.actions) a WHERE a <> 'admin')
FROM compat_ax_project_members m
JOIN permissions p
  ON p.target_type = 'project' AND p.target_id = m.project_id
 AND ((m.user_id IS NOT NULL AND p.principal_type = 'user' AND p.principal_id = m.user_id)
   OR (m.group_id IS NOT NULL AND p.principal_type = 'group' AND p.principal_id = m.group_id))
WHERE NOT ('admin' = ANY (p.actions))
ON CONFLICT DO NOTHING;
