-- Wave scan, plan task 8.1 (REQ-XRAY-DATA-092): a component found inside an
-- archive in a generic repository keeps its path below the archive
-- (`lodash-4.17.15.tgz`, `inner.zip/lib/a.jar`), which its impact path and the
-- dependency graph show. NULL for every other component. Only the wave's own
-- table is altered.
ALTER TABLE compat_xr_components ADD COLUMN IF NOT EXISTS path TEXT;
