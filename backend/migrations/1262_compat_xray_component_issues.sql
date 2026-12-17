-- Wave scan (compat/PLAN-scan.md task 5.2 follow-up): the component -> issue
-- knowledge of the Xray registry.
--
-- `compat_xr_findings` rows go with their artifact (ON DELETE CASCADE), so once
-- the repository that held `npm://lodash:4.17.15` is deleted nothing remembered
-- that the component is hit by CVE-2020-8203. Xray's component database keeps
-- that knowledge independently of any artifact, and `component/searchByCves`
-- reads it. Every non-custom match (artifact scan or graph scan) is recorded
-- here and outlives its artifact; it goes only with the issue itself.
CREATE TABLE IF NOT EXISTS compat_xr_component_issues (
    component_id  TEXT NOT NULL,
    issue_id      TEXT NOT NULL REFERENCES compat_xr_issues(issue_id) ON DELETE CASCADE,
    first_seen    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (component_id, issue_id)
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_component_issues_issue
    ON compat_xr_component_issues (issue_id);

INSERT INTO compat_xr_component_issues (component_id, issue_id)
SELECT DISTINCT component_id, issue_id FROM compat_xr_findings
ON CONFLICT DO NOTHING;
