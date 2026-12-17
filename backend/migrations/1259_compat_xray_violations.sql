-- Wave scan, phase 4 (compat/PLAN-scan.md task 4.1): Xray violations.
--
-- `compat::scan::evaluate` turns an artifact's issues, components and licences into
-- violations of the policies its covering watches assign. One row per watch, policy,
-- rule, issue and artifact; `components` lists the hit components. Rows keep their id
-- and `created_at` across re-evaluations (upsert on the natural key); rows a new
-- evaluation no longer yields are deleted. `ignore_rule_id` names the ignore rule that
-- covers the violation (plan task 4.4). No native or other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_violations (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    watch_id        UUID NOT NULL REFERENCES compat_xr_watches(id) ON DELETE CASCADE,
    policy_id       UUID NOT NULL REFERENCES compat_xr_policies(id) ON DELETE CASCADE,
    rule_name       TEXT NOT NULL,
    kind            TEXT NOT NULL CHECK (kind IN ('security', 'license', 'operational_risk')),
    issue_id        TEXT NOT NULL,
    artifact_id     UUID NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    components      TEXT[] NOT NULL DEFAULT '{}',
    severity        TEXT NOT NULL,
    is_blocking     BOOLEAN NOT NULL DEFAULT false,
    fail_build      BOOLEAN NOT NULL DEFAULT false,
    ignore_rule_id  UUID,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (watch_id, policy_id, rule_name, issue_id, artifact_id)
);

CREATE INDEX IF NOT EXISTS ix_compat_xr_violations_artifact
    ON compat_xr_violations (artifact_id);
CREATE INDEX IF NOT EXISTS ix_compat_xr_violations_blocking
    ON compat_xr_violations (artifact_id) WHERE is_blocking AND ignore_rule_id IS NULL;
