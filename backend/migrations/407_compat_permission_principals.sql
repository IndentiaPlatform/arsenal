-- Bind the principals of Artifactory v2 permission targets by id (compat
-- layer, third review P1).
--
-- A target document names its users and groups, and those names used to be
-- resolved again on every load. A user or group deleted and re-created (or
-- JIT-provisioned by SSO) under the same name therefore inherited the old
-- grants, and a renamed principal lost them while the next one to take the
-- name gained them.
--
-- Each name a target binds is recorded here with the id it resolved to when
-- the target was written. Loading a target renders each bound name as the
-- principal's current name and drops a name whose principal is gone, so a
-- grant follows the identity rather than the name. `anonymous` names no
-- table row and stays bound by name.
CREATE TABLE IF NOT EXISTS compat_permission_principals (
    target       TEXT NOT NULL REFERENCES compat_permission_targets(name)
                     ON DELETE CASCADE ON UPDATE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('user', 'group')),
    name         TEXT NOT NULL,
    principal_id UUID NOT NULL,
    PRIMARY KEY (target, kind, name)
);

-- Targets written before this migration: bind each name to the principal
-- holding it now.
INSERT INTO compat_permission_principals (target, kind, name, principal_id)
SELECT DISTINCT t.name, 'user', u.username, u.id
FROM compat_permission_targets t
CROSS JOIN LATERAL jsonb_each(t.document) AS s(section, body)
CROSS JOIN LATERAL jsonb_object_keys(
    CASE WHEN jsonb_typeof(s.body -> 'actions' -> 'users') = 'object'
         THEN s.body -> 'actions' -> 'users' ELSE '{}'::jsonb END) AS k(principal)
JOIN users u ON u.username = k.principal
WHERE s.section IN ('repo', 'build', 'releaseBundle')
ON CONFLICT DO NOTHING;

INSERT INTO compat_permission_principals (target, kind, name, principal_id)
SELECT DISTINCT t.name, 'group', g.name, g.id
FROM compat_permission_targets t
CROSS JOIN LATERAL jsonb_each(t.document) AS s(section, body)
CROSS JOIN LATERAL jsonb_object_keys(
    CASE WHEN jsonb_typeof(s.body -> 'actions' -> 'groups') = 'object'
         THEN s.body -> 'actions' -> 'groups' ELSE '{}'::jsonb END) AS k(principal)
JOIN groups g ON g.name = k.principal
WHERE s.section IN ('repo', 'build', 'releaseBundle')
ON CONFLICT DO NOTHING;
