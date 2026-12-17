-- AppTrust-compatible Governance: applications, policies, evaluations, waivers, and activity log.

CREATE TABLE IF NOT EXISTS governance_applications (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    project_key TEXT NOT NULL DEFAULT 'default',
    criticality TEXT NOT NULL DEFAULT 'medium',
    owner TEXT NOT NULL DEFAULT '',
    labels JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by TEXT NOT NULL DEFAULT 'system',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS governance_policies (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    policy_type TEXT NOT NULL DEFAULT 'security',
    enforcement TEXT NOT NULL DEFAULT 'enforce',
    rules JSONB NOT NULL DEFAULT '[]'::jsonb,
    rego_source TEXT NOT NULL DEFAULT '',
    stage_scope TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_by TEXT NOT NULL DEFAULT 'system',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS governance_evaluations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    application_id UUID NOT NULL REFERENCES governance_applications(id) ON DELETE CASCADE,
    release_bundle_name TEXT NOT NULL DEFAULT '',
    release_bundle_version TEXT NOT NULL DEFAULT '',
    stage TEXT NOT NULL DEFAULT 'prod',
    status TEXT NOT NULL DEFAULT 'passed',
    summary JSONB NOT NULL DEFAULT '{}'::jsonb,
    verdicts JSONB NOT NULL DEFAULT '[]'::jsonb,
    evaluated_by TEXT NOT NULL DEFAULT 'system',
    evaluated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_gov_eval_app ON governance_evaluations(application_id, evaluated_at DESC);

CREATE TABLE IF NOT EXISTS governance_waivers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    application_id UUID NOT NULL REFERENCES governance_applications(id) ON DELETE CASCADE,
    policy_key TEXT NOT NULL,
    rule_id TEXT NOT NULL DEFAULT '*',
    scope_ref TEXT NOT NULL DEFAULT '*',
    reason TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    requested_by TEXT NOT NULL,
    approved_by TEXT,
    expires_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_gov_waivers_app ON governance_waivers(application_id, status);

CREATE TABLE IF NOT EXISTS governance_activity_log (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    application_id UUID REFERENCES governance_applications(id) ON DELETE SET NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    resource_type TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    details JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_gov_activity_created ON governance_activity_log(created_at DESC);
