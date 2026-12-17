-- Artifactory user and group fields the fork has no column for (compat layer,
-- PLAN 1.6).
--
-- The fork's `users` and `groups` tables hold the core fields (name, email,
-- password, admin flag, description, memberships). Artifactory additionally
-- carries per-user UI flags and per-group `autoJoin` / `adminPrivileges`
-- (REQ-SECURITY-007..016, DEEP-REPO-056/058). A principal created through the
-- fork's native API has no row here; the compat layer then serves the
-- Artifactory defaults.
CREATE TABLE IF NOT EXISTS compat_user_config (
    user_id                    UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    profile_updatable          BOOLEAN NOT NULL DEFAULT true,
    disable_ui_access          BOOLEAN NOT NULL DEFAULT false,
    internal_password_disabled BOOLEAN NOT NULL DEFAULT false,
    updated_at                 TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS compat_group_config (
    group_id         UUID PRIMARY KEY REFERENCES groups(id) ON DELETE CASCADE,
    auto_join        BOOLEAN NOT NULL DEFAULT false,
    admin_privileges BOOLEAN NOT NULL DEFAULT false,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_compat_group_config_auto_join
    ON compat_group_config (group_id) WHERE auto_join;
