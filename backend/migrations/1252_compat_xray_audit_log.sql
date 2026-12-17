-- Wave scan, phase 1 (compat/PLAN-scan.md task 1.3): the Xray audit log.
--
-- One row per governance event (`watchCreated`, `watchUpdated`, `watchDeleted`, ...),
-- written by the compat Xray handlers from the first watch route on; the search and
-- export routes of REQ-XRAY-DATA-007/114 read it (phase 9).
-- No native or other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_audit_log (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    event_name     TEXT NOT NULL,
    event_subject  TEXT NOT NULL,
    event_details  JSONB NOT NULL DEFAULT '{}',
    occurred_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    triggered_by   TEXT NOT NULL,
    correlation_id UUID NOT NULL DEFAULT gen_random_uuid()
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_audit_log_occurred
    ON compat_xr_audit_log (occurred_at DESC);
