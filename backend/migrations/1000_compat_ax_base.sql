-- Access wave base tables (compat layer, compat/PLAN-access.md task 0.8).
--
-- Only what the fork has no native object for: roles, Access environments,
-- the Access-only project fields, project members and repository shares.
-- Projects themselves are native `projects` (155); users, groups and
-- repositories are native rows. Every reference cascades on delete, so
-- removing a native object never leaves an orphan here.

-- Global roles (project_id NULL) and project roles (project_id set).
-- `type` is the wire value: ADMIN, PREDEFINED, CUSTOM_GLOBAL or CUSTOM.
CREATE TABLE IF NOT EXISTS compat_ax_roles (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id   UUID REFERENCES projects(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    type         TEXT NOT NULL
        CHECK (type IN ('ADMIN', 'PREDEFINED', 'CUSTOM_GLOBAL', 'CUSTOM')),
    description  TEXT NOT NULL DEFAULT '',
    environments TEXT[] NOT NULL DEFAULT '{}',
    actions      TEXT[] NOT NULL DEFAULT '{}',
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_ax_roles_global
    ON compat_ax_roles (name) WHERE project_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_ax_roles_project
    ON compat_ax_roles (project_id, name) WHERE project_id IS NOT NULL;

-- Global environments (project_id NULL) and project environments, which
-- the API requires to be named `<project key>-...`. `builtin` marks DEV and
-- PROD, which cannot be renamed or deleted.
CREATE TABLE IF NOT EXISTS compat_ax_environments (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID REFERENCES projects(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    builtin    BOOLEAN NOT NULL DEFAULT false,
    position   INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_ax_environments_global
    ON compat_ax_environments (name) WHERE project_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_ax_environments_project
    ON compat_ax_environments (project_id, name) WHERE project_id IS NOT NULL;

-- Access project fields the native `projects` row lacks. The quota lives in
-- native `projects.quota_bytes` (NULL on the wire is -1).
CREATE TABLE IF NOT EXISTS compat_ax_project_config (
    project_id       UUID PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    soft_limit       BOOLEAN NOT NULL DEFAULT false,
    admin_privileges JSONB NOT NULL DEFAULT '{}'::jsonb,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Project members: exactly one of user_id / group_id, with role names.
CREATE TABLE IF NOT EXISTS compat_ax_project_members (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    user_id    UUID REFERENCES users(id) ON DELETE CASCADE,
    group_id   UUID REFERENCES groups(id) ON DELETE CASCADE,
    roles      TEXT[] NOT NULL DEFAULT '{}',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((user_id IS NULL) <> (group_id IS NULL))
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_ax_project_members_user
    ON compat_ax_project_members (project_id, user_id) WHERE user_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_ax_project_members_group
    ON compat_ax_project_members (project_id, group_id) WHERE group_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_compat_ax_project_members_user
    ON compat_ax_project_members (user_id);
CREATE INDEX IF NOT EXISTS idx_compat_ax_project_members_group
    ON compat_ax_project_members (group_id);

-- A project repository shared with one project, or with all projects when
-- target_project_id is NULL. Assignment itself is native
-- `repositories.project_id`.
CREATE TABLE IF NOT EXISTS compat_ax_repo_shares (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    repository_id     UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    target_project_id UUID REFERENCES projects(id) ON DELETE CASCADE,
    read_only         BOOLEAN NOT NULL DEFAULT false,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_ax_repo_shares_project
    ON compat_ax_repo_shares (repository_id, target_project_id)
    WHERE target_project_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_ax_repo_shares_all
    ON compat_ax_repo_shares (repository_id) WHERE target_project_id IS NULL;
CREATE INDEX IF NOT EXISTS idx_compat_ax_repo_shares_target
    ON compat_ax_repo_shares (target_project_id);

-- Built-in global environments.
INSERT INTO compat_ax_environments (project_id, name, builtin, position)
VALUES (NULL, 'DEV', true, 0), (NULL, 'PROD', true, 1)
ON CONFLICT DO NOTHING;

-- Predefined global roles (spec/access.md "Roles and environments",
-- REQ-ACCESS-019; action names from REQ-ACCESS-161).
INSERT INTO compat_ax_roles (project_id, name, type, description, environments, actions)
VALUES
    (NULL, 'Project Admin', 'ADMIN', 'Manages the project',
     ARRAY['DEV', 'PROD'],
     ARRAY['READ_REPOSITORY', 'ANNOTATE_REPOSITORY', 'DEPLOY_CACHE_REPOSITORY',
           'DELETE_OVERWRITE_REPOSITORY', 'READ_BUILD', 'ANNOTATE_BUILD', 'DEPLOY_BUILD',
           'DELETE_BUILD', 'DISTRIBUTE_DESTINATION', 'DELETE_DESTINATION',
           'READ_APPLICATION', 'CREATE_APPLICATION', 'DELETE_APPLICATION',
           'BIND_APPLICATION']),
    (NULL, 'Developer', 'PREDEFINED', 'Develops and deploys artifacts and builds',
     ARRAY['DEV'],
     ARRAY['READ_REPOSITORY', 'ANNOTATE_REPOSITORY', 'DEPLOY_CACHE_REPOSITORY',
           'DELETE_OVERWRITE_REPOSITORY', 'READ_BUILD', 'ANNOTATE_BUILD', 'DEPLOY_BUILD',
           'DELETE_BUILD', 'READ_APPLICATION']),
    (NULL, 'Contributor', 'PREDEFINED', 'Contributes artifacts and builds',
     ARRAY['DEV'],
     ARRAY['READ_REPOSITORY', 'ANNOTATE_REPOSITORY', 'DEPLOY_CACHE_REPOSITORY',
           'READ_BUILD', 'ANNOTATE_BUILD', 'DEPLOY_BUILD']),
    (NULL, 'Viewer', 'PREDEFINED', 'Reads artifacts and builds',
     ARRAY['DEV', 'PROD'],
     ARRAY['READ_REPOSITORY', 'READ_BUILD', 'READ_APPLICATION']),
    (NULL, 'Release Manager', 'PREDEFINED', 'Promotes and distributes releases',
     ARRAY['DEV', 'PROD'],
     ARRAY['READ_REPOSITORY', 'ANNOTATE_REPOSITORY', 'DEPLOY_CACHE_REPOSITORY',
           'DELETE_OVERWRITE_REPOSITORY', 'READ_BUILD', 'ANNOTATE_BUILD', 'DEPLOY_BUILD',
           'DELETE_BUILD', 'DISTRIBUTE_DESTINATION', 'DELETE_DESTINATION',
           'READ_APPLICATION', 'CREATE_APPLICATION', 'BIND_APPLICATION']),
    (NULL, 'Security Manager', 'PREDEFINED', 'Manages security metadata',
     ARRAY['DEV', 'PROD'],
     ARRAY['READ_REPOSITORY', 'ANNOTATE_REPOSITORY', 'READ_BUILD', 'ANNOTATE_BUILD']),
    (NULL, 'Application Admin', 'PREDEFINED', 'Manages applications',
     ARRAY['DEV', 'PROD'],
     ARRAY['READ_APPLICATION', 'CREATE_APPLICATION', 'DELETE_APPLICATION',
           'BIND_APPLICATION']),
    (NULL, 'Model Developer', 'PREDEFINED', 'Develops and deploys ML models',
     ARRAY['DEV'],
     ARRAY['READ_REPOSITORY', 'ANNOTATE_REPOSITORY', 'DEPLOY_CACHE_REPOSITORY']),
    (NULL, 'Model Governor', 'PREDEFINED', 'Governs ML models',
     ARRAY['DEV', 'PROD'],
     ARRAY['READ_REPOSITORY', 'ANNOTATE_REPOSITORY'])
ON CONFLICT DO NOTHING;
