-- Refreshable access tokens of the access wave (compat/PLAN-access.md task 4.6,
-- REQ-ACCESS-036).
--
-- A refreshable compat token hands out an opaque, single-use refresh secret
-- instead of the native refresh JWT; only its SHA-256 is stored here.
-- A refresh consumes it (sets it to NULL) and mints a new token with a new
-- `token_id`, a new row that copies the ceiling below.
--
-- `refresh_hash`:   SHA-256 (hex) of the current refresh secret, NULL once used.
-- `cap_at`:         the chain never lives past this (expiry of the token that
--                   minted it for itself); NULL = uncapped (password caller,
--                   or an admin minting for another user).
-- `ceiling_scopes`: action-scope ceiling of the pair (NULL = unrestricted).
-- `ceiling_repos`:  repository allow-list of the pair (NULL = unrestricted,
--                   empty = nothing).
ALTER TABLE compat_access_tokens
    ADD COLUMN IF NOT EXISTS refresh_hash TEXT,
    ADD COLUMN IF NOT EXISTS cap_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS ceiling_scopes TEXT[],
    ADD COLUMN IF NOT EXISTS ceiling_repos UUID[];

CREATE UNIQUE INDEX IF NOT EXISTS compat_access_tokens_refresh_hash_idx
    ON compat_access_tokens (refresh_hash) WHERE refresh_hash IS NOT NULL;
