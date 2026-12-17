-- Singleton platform settings of the compat layer (tools wave tasks 2.11,
-- 2.14): one JSON document per key.
--
-- - `logshipping`: the Access log shipping configuration
--   (`/access/api/v1/logshipping/config`), exactly `{"enabled":<bool>}`;
--   destinations are deployment configuration, not API fields;
-- - `sumologic`: the Artifactory UI Sumo Logic settings (task 2.14).
--
-- A missing row reads as the setting's default.

CREATE TABLE IF NOT EXISTS compat_settings (
    key        TEXT PRIMARY KEY,
    document   JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
