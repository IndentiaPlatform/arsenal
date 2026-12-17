-- Wave rest (PLAN-rest R.1): Access rules that need storage.
--
-- REQ-LATER-MISC-038: the Access `platform_auditor` user flag. Its own table
-- so the native `users` table stays untouched.
CREATE TABLE IF NOT EXISTS compat_lt_platform_auditors (
    user_id    UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- REQ-OTHER-PRODUCTS-006: the predefined global roles keep the Pipelines
-- actions of the original (compat/later/pipeline_actions.rs holds the same
-- table). Appended only when missing, so a re-run changes nothing.
WITH grants(role, action) AS (
    VALUES
        ('Developer', 'READ_SOURCES_PIPELINE'), ('Developer', 'TRIGGER_PIPELINE'),
        ('Developer', 'READ_INTEGRATIONS_PIPELINE'), ('Developer', 'READ_POOLS_PIPELINE'),
        ('Contributor', 'READ_SOURCES_PIPELINE'), ('Contributor', 'READ_INTEGRATIONS_PIPELINE'),
        ('Contributor', 'READ_POOLS_PIPELINE'),
        ('Viewer', 'READ_SOURCES_PIPELINE'), ('Viewer', 'READ_INTEGRATIONS_PIPELINE'),
        ('Viewer', 'READ_POOLS_PIPELINE'),
        ('Security Manager', 'READ_SOURCES_PIPELINE'),
        ('Security Manager', 'READ_INTEGRATIONS_PIPELINE'),
        ('Security Manager', 'READ_POOLS_PIPELINE'),
        ('Release Manager', 'MANAGE_SOURCES_PIPELINE'),
        ('Release Manager', 'MANAGE_INTEGRATIONS_PIPELINE'),
        ('Release Manager', 'MANAGE_POOLS_PIPELINE'),
        ('Project Admin', 'TRIGGER_PIPELINE'), ('Project Admin', 'READ_SOURCES_PIPELINE'),
        ('Project Admin', 'MANAGE_SOURCES_PIPELINE'), ('Project Admin', 'READ_INTEGRATIONS_PIPELINE'),
        ('Project Admin', 'MANAGE_INTEGRATIONS_PIPELINE'), ('Project Admin', 'READ_POOLS_PIPELINE'),
        ('Project Admin', 'MANAGE_POOLS_PIPELINE'), ('Project Admin', 'MANAGE_RESOURCES')
)
UPDATE compat_ax_roles r
SET actions = r.actions || ARRAY(
        SELECT g.action FROM grants g
        WHERE g.role = r.name AND NOT (g.action = ANY (r.actions))
    )
WHERE r.project_id IS NULL
  AND r.type <> 'CUSTOM_GLOBAL'
  AND EXISTS (SELECT 1 FROM grants g WHERE g.role = r.name AND NOT (g.action = ANY (r.actions)));
