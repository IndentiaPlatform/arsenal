-- Distribution & Edge Nodes: multi-site Release Bundle v2 distribution and tracking.

CREATE TABLE IF NOT EXISTS distribution_edge_nodes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    url TEXT NOT NULL,
    region TEXT NOT NULL DEFAULT 'eu-west',
    zone TEXT NOT NULL DEFAULT 'default',
    auth_type TEXT NOT NULL DEFAULT 'bearer',
    api_key_ref TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'unknown',
    last_heartbeat_at TIMESTAMPTZ,
    last_error TEXT,
    capabilities JSONB NOT NULL DEFAULT '{}'::jsonb,
    labels JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by TEXT NOT NULL DEFAULT 'system',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS distribution_jobs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    release_bundle_name TEXT NOT NULL,
    release_bundle_version TEXT NOT NULL,
    operation TEXT NOT NULL DEFAULT 'distribute',
    dry_run BOOLEAN NOT NULL DEFAULT FALSE,
    status TEXT NOT NULL DEFAULT 'pending',
    target_summary JSONB NOT NULL DEFAULT '{}'::jsonb,
    initiated_by TEXT NOT NULL DEFAULT 'system',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    completed_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_dist_jobs_created ON distribution_jobs(created_at DESC);

CREATE TABLE IF NOT EXISTS distribution_job_targets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    job_id UUID NOT NULL REFERENCES distribution_jobs(id) ON DELETE CASCADE,
    edge_node_id UUID NOT NULL REFERENCES distribution_edge_nodes(id) ON DELETE CASCADE,
    edge_node_name TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    artifact_count INT NOT NULL DEFAULT 0,
    transferred_bytes BIGINT NOT NULL DEFAULT 0,
    message TEXT NOT NULL DEFAULT '',
    started_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_dist_targets_job ON distribution_job_targets(job_id);
