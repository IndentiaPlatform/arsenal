-- Access tokens issued through the Artifactory-compatible token APIs
-- (`/access/api/v1/tokens`, `/artifactory/api/security/token`; PLAN 1.7).
--
-- The token itself is the fork's own JWT pair: `token_id` is the session
-- family of that pair, so revoking a token is the native sign-out of that
-- family (`session_family_revocations` + `refresh_token_jti`). This table only
-- holds what Artifactory reports about a token and the fork's JWT does not
-- carry: the requested scope, the group narrowing of an
-- `applied-permissions/groups:` / `member-of-groups:<g>` token, the
-- description, and the native API token that serves as its reference token.
CREATE TABLE IF NOT EXISTS compat_access_tokens (
    token_id           UUID PRIMARY KEY,
    user_id            UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    scope              TEXT NOT NULL,
    -- NULL unless the token is narrowed to these groups' permissions.
    groups             TEXT[],
    description        TEXT,
    audience           TEXT,
    refreshable        BOOLEAN NOT NULL DEFAULT false,
    reference_token_id UUID REFERENCES api_tokens(id) ON DELETE SET NULL,
    issued_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at         TIMESTAMPTZ,
    revoked_at         TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_compat_access_tokens_user
    ON compat_access_tokens (user_id) WHERE revoked_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_compat_access_tokens_reference
    ON compat_access_tokens (reference_token_id) WHERE reference_token_id IS NOT NULL;
