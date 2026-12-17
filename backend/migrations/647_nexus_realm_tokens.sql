-- Nexus package token realms (wave nexus, N4.10, REQ-NEXUS-SECURITY-053..056).
--
-- One stable key per user and realm (`DockerToken`, `NpmToken`, `ConanToken`,
-- `NuGetApiKey`, ...). Issuing a token again returns the same key; an npm
-- logout deletes the row and a NuGet key reset replaces the key. The client
-- presents `<realm>.<key>` as a Bearer token (`NuGetApiKey`: the raw key in
-- `X-NuGet-ApiKey`) on the realm's own format routes.
CREATE TABLE IF NOT EXISTS nexus_realm_tokens (
    user_id    UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    realm      TEXT NOT NULL,
    key        UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, realm)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_nexus_realm_tokens_realm_key
    ON nexus_realm_tokens (realm, key);
