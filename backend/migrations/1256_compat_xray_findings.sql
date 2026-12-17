-- Wave scan, phase 3 (compat/PLAN-scan.md task 3.1): the Xray issue registry,
-- per-artifact findings and components.
--
-- `compat_xr_issues` mints one stable `XRAY-<n>` id per advisory, keyed by its
-- primary alias (the CVE when there is one), and caches what the advisory feeds
-- add (OSV record, NVD CVSS v2): CVSS vectors and scores, CWE, publication date,
-- references and the OSV `affected` ranges. `compat_xr_findings` links an
-- artifact's components to issues (one row per advisory and component after the
-- native scanners' duplicates are folded); `compat_xr_components` lists the
-- artifact's components in their three id forms with their licences. No native
-- or other-wave table is altered.
CREATE SEQUENCE IF NOT EXISTS compat_xr_issue_seq START WITH 100001;

CREATE TABLE IF NOT EXISTS compat_xr_issues (
    issue_id        TEXT PRIMARY KEY DEFAULT ('XRAY-' || nextval('compat_xr_issue_seq')),
    issue_key       TEXT NOT NULL UNIQUE,
    osv_id          TEXT,
    aliases         TEXT[] NOT NULL DEFAULT '{}',
    provider        TEXT NOT NULL,
    issue_type      TEXT NOT NULL DEFAULT 'security',
    severity        TEXT NOT NULL,
    summary         TEXT NOT NULL DEFAULT '',
    source_summary  BOOLEAN NOT NULL DEFAULT false,
    description     TEXT NOT NULL DEFAULT '',
    cvss_v2_vector  TEXT,
    cvss_v2_score   DOUBLE PRECISION,
    cvss_v3_vector  TEXT,
    cvss_v3_score   DOUBLE PRECISION,
    cvss_v4_vector  TEXT,
    cwe             TEXT[] NOT NULL DEFAULT '{}',
    published       TIMESTAMPTZ,
    refs            JSONB NOT NULL DEFAULT '[]',
    osv_affected    JSONB,
    osv_at          TIMESTAMPTZ,
    osv_tries       INTEGER NOT NULL DEFAULT 0,
    nvd_at          TIMESTAMPTZ,
    nvd_tries       INTEGER NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_issues_osv_pending
    ON compat_xr_issues (created_at) WHERE osv_at IS NULL;
CREATE INDEX IF NOT EXISTS ix_compat_xr_issues_aliases
    ON compat_xr_issues USING gin (aliases);

CREATE TABLE IF NOT EXISTS compat_xr_components (
    artifact_id   UUID NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    component_id  TEXT NOT NULL,
    short_id      TEXT NOT NULL,
    purl          TEXT NOT NULL,
    pkg_type      TEXT NOT NULL,
    licenses      TEXT[] NOT NULL DEFAULT '{}',
    is_root       BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (artifact_id, component_id)
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_components_component
    ON compat_xr_components (component_id);

CREATE TABLE IF NOT EXISTS compat_xr_findings (
    artifact_id     UUID NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    issue_id        TEXT NOT NULL REFERENCES compat_xr_issues(issue_id) ON DELETE CASCADE,
    component_id    TEXT NOT NULL,
    severity        TEXT NOT NULL,
    fixed_versions  TEXT[] NOT NULL DEFAULT '{}',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (artifact_id, issue_id, component_id)
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_findings_issue
    ON compat_xr_findings (issue_id);

-- When the findings of an artifact were last derived from its native scan.
ALTER TABLE compat_xr_artifacts ADD COLUMN IF NOT EXISTS findings_at TIMESTAMPTZ;
