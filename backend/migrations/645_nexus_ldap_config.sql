-- Nexus LDAP server settings (wave nexus, N4.8, REQ-NEXUS-SECURITY-035..039).
--
-- A Nexus LDAP server is a native `ldap_configs` row (name, URL, bind
-- account, encrypted bind password, user base/filter, attributes) that the
-- fork's own LDAP login uses. This table keeps what Nexus says about the
-- server and the native row cannot hold: the server object exactly as the
-- client sent it (search base and user base DN apart, object classes, group
-- mapping, timeouts, auth realm; never the password) and its position in the
-- Nexus server order. Deleting the native row deletes this one.
CREATE TABLE IF NOT EXISTS nexus_ldap_config (
    ldap_id    UUID PRIMARY KEY REFERENCES ldap_configs(id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    config     JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
