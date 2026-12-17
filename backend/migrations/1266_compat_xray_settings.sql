-- Wave scan, phase 9 (compat/PLAN-scan.md task 9.1): Xray service settings.
--
-- One row per `/xray/api/v1/configuration/<setting>` document (`workersCount`,
-- `gc`, `dbsync/time`, `systemParameters`, `impactPathsPurger`). A missing row
-- reads as the built-in defaults of `compat::xray::settings`; a stored value is
-- overlaid on those defaults, so new default keys appear without a rewrite.
CREATE TABLE IF NOT EXISTS compat_xr_settings (
    name        TEXT PRIMARY KEY,
    value       JSONB NOT NULL,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
