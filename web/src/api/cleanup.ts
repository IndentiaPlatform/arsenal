/**
 * Cleanup policies (task 9.9): package, build and release bundle (v2) cleanup
 * policies, their runs and run reports. Shapes follow the public cleanup API
 * where known and are assumed otherwise; fields the UI does not know are
 * ignored and sent back unchanged on edit.
 */
import { request, requestBlob } from "./http";

/** The three kinds of policy, also the path segment of their calls. */
export type PolicyKind = "packages" | "builds" | "bundles";
export const POLICY_KINDS: PolicyKind[] = ["packages", "builds", "bundles"];

export type CleanupPolicy = {
  key: string;
  /** Kind of policy in the combined view (assumed field). */
  policyType?: string;
  description?: string;
  cronExp?: string;
  /** Most items one run deletes. */
  itemsLimit?: number;
  /** Longest a run may take, in minutes. */
  durationInMinutes?: number;
  enabled?: boolean;
  skipTrashcan?: boolean;
  projectKey?: string;
  /** What the policy looks at and the conditions; keys depend on the kind. */
  searchCriteria?: Record<string, unknown>;
  [extra: string]: unknown;
};

/** `GET …/cleanup/policies/view`: a list or `{policies:[…]}` (assumed). */
export type CleanupPolicyView = CleanupPolicy[] | { policies?: CleanupPolicy[] };

export type CleanupRun = {
  runId: string;
  policyKey?: string;
  policyType?: string;
  /** `running`, `completed`, `failed`, `stopped` (assumed). */
  status?: string;
  dryRun?: boolean;
  startTime?: string;
  endTime?: string;
  deletedItems?: number;
  deletedBytes?: number;
  [extra: string]: unknown;
};
/** `GET …/cleanup/policies/runs/view`: a list, `{runs:[…]}` (assumed) or the backend's `{runViews:[…]}` (numeric `runId`). */
export type CleanupRunView = CleanupRun[] | { runs?: CleanupRun[]; runViews?: CleanupRun[] };

/** The backend requires `itemType` on both views (`cleanup/views.rs` ITEM_TYPES). */
const RUN_ITEM_TYPES = "package,artifact,build,releaseBundle";

export type CleanupReportLine = { name?: string; type?: string; items?: number; sizeBytes?: number; [extra: string]: unknown };
/** `GET …/runs/summaryReports?runId=` (assumed shape). */
export type CleanupSummary = { runId?: string; reports?: CleanupReportLine[] };

const CL = "/artifactory/api/cleanup";
const enc = encodeURIComponent;

export const cleanupPaths = {
  view: `${CL}/policies/view`,
  policies: (kind: PolicyKind) => `${CL}/${kind}/policies`,
  policy: (kind: PolicyKind, key: string) => `${CL}/${kind}/policies/${enc(key)}`,
  runsView: `${CL}/policies/runs/view`,
  summaryReports: `${CL}/policies/runs/summaryReports`,
  downloadReport: `${CL}/policies/runs/downloadReport`,
  /** `PUT {"action":"stop"}` asks one run to stop; there is no stop-all route. */
  run: (runId: string) => `${CL}/policies/runs/${enc(runId)}`,
  /** Disables every policy (backend: `cleanup/crud.rs`, under the packages root). */
  forceDisableAll: `${CL}/packages/policies/forceDisableAll`,
} as const;

const stopRun = (runId: string) => request<unknown>(cleanupPaths.run(runId), { method: "PUT", body: { action: "stop" } });

export const cleanup = {
  view: (signal?: AbortSignal) =>
    request<CleanupPolicyView | null>(cleanupPaths.view, { query: { itemType: RUN_ITEM_TYPES }, signal }),
  get: (kind: PolicyKind, key: string, signal?: AbortSignal) => request<CleanupPolicy>(cleanupPaths.policy(kind, key), { signal }),
  create: (kind: PolicyKind, p: CleanupPolicy) => request<unknown>(cleanupPaths.policy(kind, p.key), { method: "POST", body: p }),
  update: (kind: PolicyKind, p: CleanupPolicy) => request<unknown>(cleanupPaths.policy(kind, p.key), { method: "PUT", body: p }),
  remove: (kind: PolicyKind, key: string) => request<unknown>(cleanupPaths.policy(kind, key), { method: "DELETE" }),
  enablement: (kind: PolicyKind, key: string, enabled: boolean) =>
    request<unknown>(`${cleanupPaths.policy(kind, key)}/enablement`, { method: "POST", body: { enabled } }),
  /** Start a run now; `dryRun` only reports what would be deleted (body assumed). */
  run: (kind: PolicyKind, key: string, dryRun: boolean) =>
    request<{ runId?: string } | null>(`${cleanupPaths.policy(kind, key)}/run`, { method: "PUT", body: { dryRun } }),
  runs: (signal?: AbortSignal) => request<CleanupRunView | null>(cleanupPaths.runsView, { query: { itemType: RUN_ITEM_TYPES }, signal }),
  summary: (runId: string, signal?: AbortSignal) => request<CleanupSummary>(cleanupPaths.summaryReports, { query: { runId }, signal }),
  report: (runId: string) => requestBlob(cleanupPaths.downloadReport, { query: { runId } }),
  stopRun,
  /** Asks every given run to stop, one `stopRun` each (the backend has no stop-all call). */
  stopAll: async (runIds: string[]) => {
    await Promise.all(runIds.map(stopRun));
  },
  disableAll: () => request<unknown>(cleanupPaths.forceDisableAll, { method: "PUT" }),
};
