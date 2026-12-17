-- Switches and small singletons of the leftover compat features (wave `rest`,
-- compat/PLAN-rest.md task 0.3). One row per key; an absent row means the
-- default of the original's trial (see `compat::later::settings`).
CREATE TABLE IF NOT EXISTS compat_lt_settings (
    key        TEXT PRIMARY KEY,
    value      JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
