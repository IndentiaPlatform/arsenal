-- OIDC providers and identity mappings of the access wave
-- (compat/PLAN-access.md task 5.4, REQ-ACCESS-044, 045, 046).
--
-- An Access OIDC provider is a native `ci_oidc_providers` row (name, issuer
-- URL, audience, type) and an identity mapping a native
-- `ci_oidc_identity_mappings` row (name, priority, claim filters). The JFrog
-- fields the native rows have no column for (the provider type as JFrog
-- spells it, `organization`, `description`, the mapping's `token_spec` and
-- its claims as submitted) are kept as documents beside them.
CREATE TABLE IF NOT EXISTS compat_ax_oidc_providers (
    provider_id UUID PRIMARY KEY REFERENCES ci_oidc_providers(id) ON DELETE CASCADE,
    doc JSONB NOT NULL DEFAULT '{}'::jsonb
);

CREATE TABLE IF NOT EXISTS compat_ax_oidc_mappings (
    mapping_id UUID PRIMARY KEY REFERENCES ci_oidc_identity_mappings(id) ON DELETE CASCADE,
    doc JSONB NOT NULL DEFAULT '{}'::jsonb
);
