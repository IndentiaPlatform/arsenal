-- LDAP settings and LDAP group settings of the access wave
-- (compat/PLAN-access.md task 5.2, REQ-ACCESS-041/042).
--
-- An Access LDAP setting is a native `ldap_configs` row (name = key, server
-- URL, base DN, filter, manager DN/password, enabled). The JFrog fields the
-- native row has no column for (`user_dn_pattern`, `search_sub_tree`,
-- `auto_create_user`, ...) are kept as a document beside it. The document
-- never holds the manager password: that lives only encrypted in
-- `ldap_configs.bind_password_encrypted`.
CREATE TABLE IF NOT EXISTS compat_ax_ldap_settings (
    ldap_config_id UUID PRIMARY KEY REFERENCES ldap_configs(id) ON DELETE CASCADE,
    doc JSONB NOT NULL DEFAULT '{}'::jsonb
);

-- LDAP group settings, each bound to one LDAP setting (`enabled_ldap`).
CREATE TABLE IF NOT EXISTS compat_ax_ldap_groups (
    name VARCHAR(255) PRIMARY KEY,
    enabled_ldap VARCHAR(255) NOT NULL
        REFERENCES ldap_configs(name) ON UPDATE CASCADE ON DELETE CASCADE,
    strategy VARCHAR(32) NOT NULL DEFAULT 'STATIC',
    doc JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW()
);
