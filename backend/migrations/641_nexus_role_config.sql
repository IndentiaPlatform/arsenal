-- Nexus-only role fields (wave nexus, N4.2).
--
-- A Nexus role is a native `roles` row: `roles.name` is the Nexus role id,
-- `roles.description` its description, user membership the native
-- `user_roles`. This side table keeps what the native row has no column
-- for: the display name, the user source, the privilege names and child
-- role ids, and the read-only flag of the built-ins. Only roles with a row
-- here are Nexus roles; the native-only roles (admin, developer, ...) are
-- not listed by the Nexus API.
CREATE TABLE IF NOT EXISTS nexus_role_config (
    role_id     UUID PRIMARY KEY REFERENCES roles(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    source      TEXT NOT NULL DEFAULT 'default',
    privileges  TEXT[] NOT NULL DEFAULT '{}',
    child_roles TEXT[] NOT NULL DEFAULT '{}',
    read_only   BOOLEAN NOT NULL DEFAULT false,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- The built-ins (native rows from migration 640).
INSERT INTO nexus_role_config (role_id, name, privileges, read_only)
SELECT id, name, ARRAY['nx-all'], true FROM roles WHERE name = 'nx-admin'
ON CONFLICT (role_id) DO NOTHING;

INSERT INTO nexus_role_config (role_id, name, privileges, read_only)
SELECT id, name,
       ARRAY['nx-healthcheck-read', 'nx-search-read',
             'nx-repository-view-*-*-read', 'nx-repository-view-*-*-browse'],
       true
FROM roles WHERE name = 'nx-anonymous'
ON CONFLICT (role_id) DO NOTHING;
