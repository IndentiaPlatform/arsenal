-- Wave scan, phase 0 (compat/PLAN-scan.md task 0.3): the scan worker's watermark.
--
-- `compat::scan::worker` polls native `scan_results` for scans that finished after
-- the watermark (ordered by `(completed_at, id)`) and advances it after each batch.
-- One row per worker name; no native table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_state (
    worker        TEXT PRIMARY KEY,
    watermark_at  TIMESTAMPTZ NOT NULL DEFAULT 'epoch',
    watermark_id  UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000',
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
