-- Nexus-only user fields (wave nexus, N4.1).
--
-- A Nexus user is a native `users` row (username, password hash, admin
-- flag, active flag); this side table keeps what Nexus has and the native
-- row does not: first/last name, the four-valued status and the e-mail
-- address as the client sent it. Native `users.email` is UNIQUE while Nexus
-- lets any number of users share an address, so a native row whose address
-- is already taken carries a placeholder and the real one lives here.
-- `disabled`/`locked` map onto `users.is_active = false`. A native user with
-- no row here is rendered from the native columns.
CREATE TABLE IF NOT EXISTS nexus_user_config (
    user_id       UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    first_name    TEXT NOT NULL DEFAULT '',
    last_name     TEXT NOT NULL DEFAULT '',
    email_address TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'locked', 'disabled', 'changepassword')),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- The built-in Nexus roles users can be given before any custom role exists
-- (nx-admin maps onto the native admin flag; nx-anonymous is the anonymous
-- user's role). Native rows so `user_roles` can reference them.
INSERT INTO roles (name, description, is_system) VALUES
    ('nx-admin', 'Administrator Role', true),
    ('nx-anonymous', 'Anonymous Role', true)
ON CONFLICT (name) DO NOTHING;
