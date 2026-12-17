-- Wave scan, phase 2 (compat/PLAN-scan.md task 2.2): per-artifact Xray state.
--
-- The SCA state of an artifact is derived live from native `scan_results`; this
-- table records what Xray adds on top: when the scan worker last evaluated the
-- artifact's watches (`evaluated_at`, compared with the scan's finish time to
-- tell `violations` PENDING from DONE). One row per artifact the worker has
-- seen; no native table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_artifacts (
    artifact_id   UUID PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    scanned_at    TIMESTAMPTZ,
    evaluated_at  TIMESTAMPTZ,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_artifacts_repo
    ON compat_xr_artifacts (repository_id);
