-- Transient users of group-scoped access tokens (compat/PLAN-access.md task 4.2,
-- REQ-ACCESS-033).
--
-- An instance-wide admin may mint an `applied-permissions/groups:<g>` token
-- for a username that does not exist. The native gates need a `users` row
-- behind every token, so the compat layer creates one: a service account
-- (hidden from the user lists) with no password (cannot log in), never admin,
-- whose only rights are its memberships of the groups such tokens named.
-- This table marks those rows, so a later token may add a group membership
-- to a transient user and never to a real one.
CREATE TABLE IF NOT EXISTS compat_ax_transient_users (
    user_id    UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
