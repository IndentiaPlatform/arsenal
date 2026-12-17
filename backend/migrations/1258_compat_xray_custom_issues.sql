-- Wave scan, phase 3 (compat/PLAN-scan.md task 3.5): custom issues.
--
-- A custom issue (`POST /xray/api/v1/events`) is a `compat_xr_issues` row with
-- `provider = 'Custom'`, the caller's id as `issue_id` and `custom:<id>` as
-- `issue_key`. `custom` keeps what the registry has no column for: the package
-- type, the components with their vulnerable versions, the CVEs and the
-- sources. The feeds never enrich these rows (`enrich_pending` skips them).
ALTER TABLE compat_xr_issues ADD COLUMN IF NOT EXISTS custom JSONB;

CREATE INDEX IF NOT EXISTS ix_compat_xr_issues_custom
    ON compat_xr_issues (issue_id) WHERE provider = 'Custom';
