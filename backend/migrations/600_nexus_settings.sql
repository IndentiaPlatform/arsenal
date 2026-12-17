-- Instance-wide settings of the Nexus compatible layer (wave nexus, N0.6).
--
-- One JSONB document per setting key (`ssrf-protection`, and later
-- `anonymous`, `realms`, `email`, `http`, `iq`, `eula`, `telemetry`,
-- `lifecycle`). A missing row means the Nexus default for that key.
CREATE TABLE IF NOT EXISTS nexus_settings (
    key        TEXT PRIMARY KEY,
    value      JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
