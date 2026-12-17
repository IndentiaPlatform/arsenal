-- SAML providers of the access wave (compat/PLAN-access.md task 5.3,
-- REQ-ACCESS-043).
--
-- An Access SAML setting is a native `saml_configs` row (name, login URL =
-- `sso_url`, logout URL = `slo_url`, service provider name = `sp_entity_id`,
-- IdP certificate, enabled). The JFrog fields the native row has no column
-- for (`auto_user_creation`, `verify_audience_restriction`, `email_attribute`,
-- ...) are kept as a document beside it.
CREATE TABLE IF NOT EXISTS compat_ax_saml_settings (
    saml_config_id UUID PRIMARY KEY REFERENCES saml_configs(id) ON DELETE CASCADE,
    doc JSONB NOT NULL DEFAULT '{}'::jsonb
);
