-- Wave scan, phase 3 (compat/PLAN-scan.md task 3.4): what Xray adds to the
-- licence catalogue and to component licences.
--
-- The catalogue itself is a built-in asset (the ScanCode LicenseDB key set);
-- these tables hold only the changes callers make: custom licences, priorities
-- set on any catalogue or custom licence, licences assigned to a component
-- version (`licenses/assign[Bulk]`) and assigned copyrights. Component ids are
-- the scheme-qualified ids of `compat_xr_components` (`npm://name:1.0.0`). No
-- native or other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_licenses_custom (
    name        TEXT PRIMARY KEY,
    full_name   TEXT NOT NULL DEFAULT '',
    refs        JSONB NOT NULL DEFAULT '[]',
    category    TEXT NOT NULL DEFAULT 'Uncategorized',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS ux_compat_xr_licenses_custom_lower
    ON compat_xr_licenses_custom (lower(name));

CREATE TABLE IF NOT EXISTS compat_xr_license_priorities (
    name        TEXT PRIMARY KEY,
    priority    INTEGER NOT NULL,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS compat_xr_license_overrides (
    component_id  TEXT NOT NULL,
    license       TEXT NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (component_id, license)
);

CREATE TABLE IF NOT EXISTS compat_xr_copyrights (
    component_id  TEXT PRIMARY KEY,
    copyrights    JSONB NOT NULL DEFAULT '[]',
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
