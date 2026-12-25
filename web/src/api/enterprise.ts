/**
 * Enterprise suite API clients:
 * - AppTrust-compatible Governance (`/api/v1/governance`)
 * - Distribution & Edge Nodes (`/api/v1/distribution`)
 * - Runtime Security (`/api/v1/runtime`)
 */
import { request } from "./http";

// ---------------------------------------------------------------------------
// Governance (AppTrust)
// ---------------------------------------------------------------------------

export type GovernanceApplication = {
  id: string;
  key: string;
  name: string;
  description: string;
  project_key: string;
  criticality: "low" | "medium" | "high" | "critical" | string;
  owner: string;
  labels: Record<string, unknown>;
  created_by: string;
  created_at: string;
  updated_at: string;
};

export type GovernancePolicy = {
  id: string;
  key: string;
  name: string;
  description: string;
  policy_type: "security" | "license" | "evidence" | "stage" | "rego" | string;
  enforcement: "enforce" | "warn" | "disabled" | string;
  rules: Array<Record<string, unknown>>;
  rego_source: string;
  stage_scope: string[];
  enabled: boolean;
  created_by: string;
  created_at: string;
  updated_at: string;
};

export type PolicyVerdict = {
  policy_key: string;
  policy_name: string;
  enforcement: string;
  status: "passed" | "failed" | "warned" | "waived" | string;
  reasons: string[];
  waiver_id?: string;
};

export type GovernanceEvaluation = {
  id: string;
  application_id: string;
  release_bundle_name: string;
  release_bundle_version: string;
  stage: string;
  status: "passed" | "failed" | "warned" | "waived" | string;
  summary: { total_policies?: number; passed?: number; failed?: number; warned?: number; waived?: number };
  verdicts: PolicyVerdict[];
  evaluated_by: string;
  evaluated_at: string;
};

export type GovernanceWaiver = {
  id: string;
  application_id: string;
  policy_key: string;
  rule_id: string;
  scope_ref: string;
  reason: string;
  status: "pending" | "approved" | "rejected" | "revoked" | "expired" | string;
  requested_by: string;
  approved_by?: string | null;
  expires_at?: string | null;
  created_at: string;
  updated_at: string;
};

export type GovernanceActivity = {
  id: string;
  application_id?: string | null;
  actor: string;
  action: string;
  resource_type: string;
  resource_id: string;
  details: Record<string, unknown>;
  created_at: string;
};

export const governance = {
  listApplications: (projectKey?: string) =>
    request<GovernanceApplication[]>(
      projectKey ? `/api/v1/governance/applications?project_key=${encodeURIComponent(projectKey)}` : "/api/v1/governance/applications",
    ),
  createApplication: (body: { key: string; name: string; description?: string; project_key?: string; criticality?: string; owner?: string }) =>
    request<GovernanceApplication>("/api/v1/governance/applications", { method: "POST", body }),
  deleteApplication: (key: string) =>
    request<void>(`/api/v1/governance/applications/${encodeURIComponent(key)}`, { method: "DELETE" }),

  listPolicies: () => request<GovernancePolicy[]>("/api/v1/governance/policies"),
  createPolicy: (body: {
    key: string;
    name: string;
    description?: string;
    policy_type?: string;
    enforcement?: string;
    rules?: Array<Record<string, unknown>>;
    rego_source?: string;
    stage_scope?: string[];
    enabled?: boolean;
  }) => request<GovernancePolicy>("/api/v1/governance/policies", { method: "POST", body }),
  deletePolicy: (key: string) =>
    request<void>(`/api/v1/governance/policies/${encodeURIComponent(key)}`, { method: "DELETE" }),

  listEvaluations: (appKey: string) =>
    request<GovernanceEvaluation[]>(`/api/v1/governance/applications/${encodeURIComponent(appKey)}/evaluations`),
  runEvaluation: (
    appKey: string,
    body: {
      release_bundle_name?: string;
      release_bundle_version?: string;
      stage?: string;
      facts?: {
        critical_vulns?: number;
        high_vulns?: number;
        medium_vulns?: number;
        licenses?: string[];
        evidence_types?: string[];
        signed?: boolean;
      };
    },
  ) => request<GovernanceEvaluation>(`/api/v1/governance/applications/${encodeURIComponent(appKey)}/evaluations`, { method: "POST", body }),

  listWaivers: () => request<GovernanceWaiver[]>("/api/v1/governance/waivers"),
  createWaiver: (body: { application_key: string; policy_key: string; reason: string; expires_at?: string }) =>
    request<GovernanceWaiver>("/api/v1/governance/waivers", { method: "POST", body }),
  approveWaiver: (id: string) => request<GovernanceWaiver>(`/api/v1/governance/waivers/${id}/approve`, { method: "POST", body: {} }),
  rejectWaiver: (id: string) => request<GovernanceWaiver>(`/api/v1/governance/waivers/${id}/reject`, { method: "POST", body: {} }),
  revokeWaiver: (id: string) => request<GovernanceWaiver>(`/api/v1/governance/waivers/${id}/revoke`, { method: "POST", body: {} }),

  listActivity: () => request<GovernanceActivity[]>("/api/v1/governance/activity"),
};

// ---------------------------------------------------------------------------
// Distribution & Edge Nodes
// ---------------------------------------------------------------------------

export type EdgeNode = {
  id: string;
  name: string;
  display_name: string;
  url: string;
  region: string;
  zone: string;
  auth_type: string;
  status: "online" | "degraded" | "offline" | "unknown" | string;
  last_heartbeat_at?: string | null;
  last_error?: string | null;
  created_by: string;
  created_at: string;
};

export type DistributionJob = {
  id: string;
  release_bundle_name: string;
  release_bundle_version: string;
  operation: "distribute" | "delete" | string;
  dry_run: boolean;
  status: "pending" | "in_progress" | "completed" | "partial" | "failed" | string;
  target_summary: { total?: number; completed?: number; failed?: number };
  initiated_by: string;
  created_at: string;
  completed_at?: string | null;
};

export type DistributionJobTarget = {
  id: string;
  job_id: string;
  edge_node_id: string;
  edge_node_name: string;
  status: string;
  artifact_count: number;
  transferred_bytes: number;
  message: string;
};

export type DistributionJobDetail = DistributionJob & { targets: DistributionJobTarget[] };

export type PreheatJob = { id: number; type: "preheat"; state: string };
export type PreheatScope = "single_seed_peer" | "all_seed_peers" | "all_peers";
export type PreheatRequest = { image: string; reference: string; scope?: PreheatScope; scheduler_cluster_ids?: number[] };
export type RegistryTarget = { id: string; registry: string; namespace: string; repository: string; on_push: boolean };
export type RegistryJob = Omit<DistributionJob, "target_summary"> & {
  target_summary: {
    image: PreheatRequest;
    target: string;
    destination: string;
    tag: string;
    digest: string;
    manager_id: number | null;
    attempts: number;
    message: string;
  };
};

export const distribution = {
  registryJobs: () => request<{ targets: RegistryTarget[]; jobs: RegistryJob[] }>("/api/v1/registry-distribution/jobs"),
  registryPush: (body: { image: string; reference: string; target: string; tag: string }) =>
    request<RegistryJob>("/api/v1/registry-distribution/jobs", { method: "POST", body }),
  registryRetry: (id: string) => request<RegistryJob>(`/api/v1/registry-distribution/jobs/${encodeURIComponent(id)}/retry`, { method: "POST" }),
  preheat: (body: PreheatRequest) =>
    request<PreheatJob>("/api/v1/dragonfly/preheat", { method: "POST", body }),
  preheatStatus: (id: number) => request<PreheatJob>(`/api/v1/dragonfly/preheat/${id}`),
  listEdges: () => request<EdgeNode[]>("/api/v1/distribution/edges"),
  createEdge: (body: { name: string; display_name?: string; url: string; region?: string; zone?: string }) =>
    request<EdgeNode>("/api/v1/distribution/edges", { method: "POST", body }),
  deleteEdge: (id: string) => request<void>(`/api/v1/distribution/edges/${id}`, { method: "DELETE" }),
  checkEdgeHealth: (id: string) => request<EdgeNode>(`/api/v1/distribution/edges/${id}/health`, { method: "POST", body: {} }),

  listJobs: () => request<DistributionJob[]>("/api/v1/distribution/jobs"),
  getJob: (id: string) => request<DistributionJobDetail>(`/api/v1/distribution/jobs/${id}`),
  createJob: (body: {
    release_bundle_name: string;
    release_bundle_version: string;
    operation?: string;
    dry_run?: boolean;
    edge_names?: string[];
    regions?: string[];
  }) => request<DistributionJobDetail>("/api/v1/distribution/jobs", { method: "POST", body }),
};

// ---------------------------------------------------------------------------
// Runtime Security
// ---------------------------------------------------------------------------

export type RuntimeOverview = {
  total_clusters: number;
  connected_clusters: number;
  total_workloads: number;
  verified_workloads: number;
  shadow_workloads: number;
  vulnerable_workloads: number;
};

export type RuntimeCluster = {
  id: string;
  name: string;
  display_name: string;
  provider: string;
  api_url: string;
  region: string;
  environment: string;
  status: string;
  agent_version: string;
  last_snapshot_at?: string | null;
  created_at: string;
};

export type RuntimeWorkload = {
  id: string;
  cluster_id: string;
  namespace: string;
  workload_kind: string;
  workload_name: string;
  pod_name: string;
  container_name: string;
  image_ref: string;
  image_digest: string;
  matched_artifact_id?: string | null;
  matched_repo_key?: string | null;
  is_verified: boolean;
  vuln_summary: { scanned?: boolean; critical?: number; high?: number; medium?: number; low?: number };
  governance_status: string;
  last_seen_at: string;
};

export const runtimeSecurity = {
  overview: () => request<RuntimeOverview>("/api/v1/runtime/overview"),
  listClusters: () => request<RuntimeCluster[]>("/api/v1/runtime/clusters"),
  registerCluster: (body: { name: string; display_name?: string; provider?: string; api_url?: string; region?: string; environment?: string }) =>
    request<RuntimeCluster>("/api/v1/runtime/clusters", { method: "POST", body }),
  deleteCluster: (id: string) => request<void>(`/api/v1/runtime/clusters/${id}`, { method: "DELETE" }),
  listWorkloads: (clusterId: string, unverifiedOnly = false) =>
    request<RuntimeWorkload[]>(
      `/api/v1/runtime/clusters/${clusterId}/workloads${unverifiedOnly ? "?unverified_only=true" : ""}`,
    ),
};
