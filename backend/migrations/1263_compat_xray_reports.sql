-- Wave scan, phase 6 (compat/PLAN-scan.md task 6.1): Xray reports.
--
-- One row per `POST /xray/api/v1/reports/<kind>`: the request as sent (the
-- spec endpoint echoes it), the generation state (`pending` -> `running` ->
-- `completed`, `aborted` or `failed`) and, once generated, the rows as
-- produced from the stored findings, licences and violations at that moment.
-- The rows are shaped per API version when they are read. No native or
-- other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_reports (
    id                   BIGSERIAL PRIMARY KEY,
    kind                 TEXT NOT NULL CHECK (kind IN
                             ('vulnerabilities', 'licenses', 'operationalRisks', 'violations', 'cveSearch')),
    name                 TEXT NOT NULL,
    request              JSONB NOT NULL,
    status               TEXT NOT NULL DEFAULT 'pending',
    total_artifacts      INTEGER NOT NULL DEFAULT 0,
    processed_artifacts  INTEGER NOT NULL DEFAULT 0,
    rows                 JSONB NOT NULL DEFAULT '[]',
    author               TEXT NOT NULL,
    aborting_user        TEXT,
    error                TEXT,
    start_time           TIMESTAMPTZ NOT NULL DEFAULT now(),
    end_time             TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_reports_kind
    ON compat_xr_reports (kind);
