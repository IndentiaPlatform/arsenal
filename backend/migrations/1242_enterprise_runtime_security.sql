-- Runtime Security: Kubernetes/OKD cluster registration, workload inventory, and live image assessment.

CREATE TABLE IF NOT EXISTS runtime_clusters (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    provider TEXT NOT NULL DEFAULT 'okd',
    api_url TEXT NOT NULL DEFAULT '',
    region TEXT NOT NULL DEFAULT 'eu-west',
    environment TEXT NOT NULL DEFAULT 'prod',
    status TEXT NOT NULL DEFAULT 'connected',
    agent_version TEXT NOT NULL DEFAULT '',
    last_snapshot_at TIMESTAMPTZ,
    created_by TEXT NOT NULL DEFAULT 'system',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS runtime_workloads (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    cluster_id UUID NOT NULL REFERENCES runtime_clusters(id) ON DELETE CASCADE,
    namespace TEXT NOT NULL,
    workload_kind TEXT NOT NULL DEFAULT 'Deployment',
    workload_name TEXT NOT NULL,
    pod_name TEXT NOT NULL,
    container_name TEXT NOT NULL,
    image_ref TEXT NOT NULL,
    image_digest TEXT NOT NULL DEFAULT '',
    running_since TIMESTAMPTZ,
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    matched_artifact_id UUID,
    matched_repo_key TEXT,
    is_verified BOOLEAN NOT NULL DEFAULT FALSE,
    vuln_summary JSONB NOT NULL DEFAULT '{"critical":0,"high":0,"medium":0,"low":0}'::jsonb,
    governance_status TEXT NOT NULL DEFAULT 'unknown',
    UNIQUE(cluster_id, namespace, pod_name, container_name)
);
CREATE INDEX IF NOT EXISTS idx_runtime_workloads_cluster ON runtime_workloads(cluster_id, namespace);
CREATE INDEX IF NOT EXISTS idx_runtime_workloads_digest ON runtime_workloads(image_digest);

CREATE TABLE IF NOT EXISTS runtime_snapshots (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    cluster_id UUID NOT NULL REFERENCES runtime_clusters(id) ON DELETE CASCADE,
    workload_count INT NOT NULL DEFAULT 0,
    verified_count INT NOT NULL DEFAULT 0,
    unverified_count INT NOT NULL DEFAULT 0,
    vulnerable_count INT NOT NULL DEFAULT 0,
    captured_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_runtime_snapshots_cluster ON runtime_snapshots(cluster_id, captured_at DESC);
