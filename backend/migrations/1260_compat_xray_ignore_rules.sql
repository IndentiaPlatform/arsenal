-- Wave scan, phase 4 (compat/PLAN-scan.md task 4.4): Xray ignore rules.
--
-- `filters` is the normalised `ignore_filters` document as the API returns it.
-- `expires_raw` keeps the caller's `expires_at` text so it is echoed unchanged.
-- Deleting is a soft delete: `deleted_by`/`deleted_at` are set and the rule
-- stops applying; it stays readable by id. `compat_xr_violations.ignore_rule_id`
-- names the rule that covered a violation at its last evaluation. No native or
-- other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_ignore_rules (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    author       TEXT NOT NULL,
    notes        TEXT NOT NULL,
    filters      JSONB NOT NULL,
    expires_at   TIMESTAMPTZ,
    expires_raw  TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_by   TEXT,
    deleted_at   TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_ignore_rules_live
    ON compat_xr_ignore_rules (created_at) WHERE deleted_at IS NULL;
