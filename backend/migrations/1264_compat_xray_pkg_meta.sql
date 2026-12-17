-- Wave scan, phase 6 (compat/PLAN-scan.md task 6.2): operational-risk data.
--
-- Public registry metadata of a package (npm packument, PyPI JSON), reduced to
-- what the operational-risk rows and policies read: every version with its
-- release time and deprecation, and the latest version. Cached per package for
-- a day; `doc` is NULL when the registry did not know the package. No native
-- or other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_pkg_meta (
    pkg_type    TEXT NOT NULL,
    name        TEXT NOT NULL,
    doc         JSONB,
    fetched_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (pkg_type, name)
);
