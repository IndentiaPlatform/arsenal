/**
 * Cleanup policies (task 9.9): reading the policy and run views, the editor
 * draft with its checks, and the policy body sent to the server.
 *
 * `searchCriteria` per kind (assumed where the public docs are silent):
 * - packages: `includeAllProjects`, `includeRepos`, `excludeRepos`,
 *   `packageTypes`, `includePackages`, `excludePackages`,
 *   `createdBeforeInMonths`, `lastDownloadedBeforeInMonths`, `keepLastNVersions`;
 * - builds: `includeAllProjects`, `includedBuilds`, `excludedBuilds`,
 *   `createdBeforeInMonths`, `keepLastNBuilds`, `deleteArtifacts`;
 * - bundles: `includeAllProjects`, `includedBundles`, `excludedBundles`,
 *   `createdBeforeInMonths`, `keepLastNVersions`, `excludePromotedEnvironments`.
 */
import type { CleanupPolicy, CleanupPolicyView, CleanupRun, CleanupRunView, PolicyKind } from "../api";
import { POLICY_KINDS } from "../api";
import { cronProblem } from "../repositories/replicationModel";

export const DEFAULT_POLICY_CRON = "0 0 3 ? * SUN";
export const POLICY_KEY_MAX = 40;
const KEY_RE = /^[A-Za-z0-9][A-Za-z0-9_-]*$/;

const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && x.trim() !== "") : []);
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : typeof v === "string" && /^\d+$/.test(v) ? Number(v) : undefined);

/** The kind of a policy from the combined view; unknown kinds are left out. */
export function policyKind(p: Pick<CleanupPolicy, "policyType">): PolicyKind | undefined {
  const t = (p.policyType ?? "").toLowerCase();
  if (/^package/.test(t)) return "packages";
  if (/^build/.test(t)) return "builds";
  if (/bundle/.test(t)) return "bundles";
  return undefined;
}

export const isPolicyKind = (v: string | undefined): v is PolicyKind => (POLICY_KINDS as string[]).includes(v ?? "");

export type PolicyRow = CleanupPolicy & { kind: PolicyKind };

/** Policies from the view, with their kind, sorted by kind and key. */
export function readPolicies(view: CleanupPolicyView | null | undefined): PolicyRow[] {
  const list = Array.isArray(view) ? view : (view?.policies ?? []);
  const rows: PolicyRow[] = [];
  for (const p of list) {
    const kind = p && typeof p.key === "string" ? policyKind(p) : undefined;
    if (kind) rows.push({ ...p, kind });
  }
  return rows.sort((a, b) => POLICY_KINDS.indexOf(a.kind) - POLICY_KINDS.indexOf(b.kind) || a.key.localeCompare(b.key));
}

/** Policies the project scope shows: all, or only those of the project. */
export const scopedPolicies = (rows: PolicyRow[], project: string | undefined) => (project ? rows.filter((p) => p.projectKey === project) : rows);

export function filterPolicies(rows: PolicyRow[], q: string, kind: PolicyKind | undefined): PolicyRow[] {
  const s = q.trim().toLowerCase();
  return rows.filter((p) => (!kind || p.kind === kind) && (!s || `${p.key} ${p.description ?? ""}`.toLowerCase().includes(s)));
}

export type RunState = "running" | "completed" | "failed" | "stopped" | "unknown";
export function runState(r: Pick<CleanupRun, "status">): RunState {
  const s = (r.status ?? "").toLowerCase();
  if (/run|progress|start/.test(s)) return "running";
  if (/complete|success|done|finish/.test(s)) return "completed";
  if (/fail|error/.test(s)) return "failed";
  if (/stop|abort|cancel/.test(s)) return "stopped";
  return "unknown";
}

/** Runs from the view, newest first. */
export function readRuns(view: CleanupRunView | null | undefined): CleanupRun[] {
  const list = Array.isArray(view) ? view : (view?.runs ?? view?.runViews ?? []);
  return list
    .filter((r) => r && (typeof r.runId === "string" || typeof r.runId === "number"))
    .map(normalizeRun)
    .sort((a, b) => (b.startTime ?? "").localeCompare(a.startTime ?? ""));
}

/** The backend sends `runId` and epoch-millisecond times as numbers; the UI works on strings. */
function normalizeRun(r: CleanupRun): CleanupRun {
  const iso = (v: unknown) => (typeof v === "number" ? new Date(v).toISOString() : (v as string | undefined));
  return { ...r, runId: String(r.runId), startTime: iso(r.startTime), endTime: iso(r.endTime) ?? undefined };
}

export const filterRuns = (runs: CleanupRun[], policy: string) => (policy ? runs.filter((r) => r.policyKey === policy) : runs);
export const anyRunning = (runs: CleanupRun[]) => runs.some((r) => runState(r) === "running");
export const reportFileName = (r: Pick<CleanupRun, "runId" | "policyKey">) => `cleanup-${(r.policyKey || "policy").replace(/[^\w.-]+/g, "_")}-${r.runId.replace(/[^\w.-]+/g, "_")}.csv`;

export type PolicyDraft = {
  kind: PolicyKind;
  key: string;
  description: string;
  /** Empty means a global policy. */
  projectKey: string;
  allProjects: boolean;
  include: string[];
  exclude: string[];
  packageTypes: string[];
  includePackages: string[];
  excludePackages: string[];
  createdBeforeMonths: string;
  lastDownloadedBeforeMonths: string;
  keepLast: string;
  deleteArtifacts: boolean;
  excludePromotedEnvironments: string[];
  cronExp: string;
  enabled: boolean;
  itemsLimit: string;
  durationMinutes: string;
  skipTrashcan: boolean;
};

const numText = (v: unknown) => {
  const n = num(v);
  return n === undefined || n === 0 ? "" : String(n);
};

/** Editor draft from a stored policy, or a new one of `kind` (in `project` when scoped). */
export function policyDraft(kind: PolicyKind, p?: CleanupPolicy, project?: string): PolicyDraft {
  const c = p?.searchCriteria ?? {};
  const inc = kind === "packages" ? c.includeRepos : kind === "builds" ? c.includedBuilds : c.includedBundles;
  const exc = kind === "packages" ? c.excludeRepos : kind === "builds" ? c.excludedBuilds : c.excludedBundles;
  return {
    kind,
    key: p?.key ?? "",
    description: p?.description ?? "",
    projectKey: p ? (p.projectKey ?? "") : (project ?? ""),
    allProjects: c.includeAllProjects === true,
    include: p ? strings(inc) : kind === "packages" ? [] : ["**"],
    exclude: strings(exc),
    packageTypes: strings(c.packageTypes),
    includePackages: p ? strings(c.includePackages) : ["**"],
    excludePackages: strings(c.excludePackages),
    createdBeforeMonths: p ? numText(c.createdBeforeInMonths) : "12",
    lastDownloadedBeforeMonths: numText(c.lastDownloadedBeforeInMonths),
    keepLast: numText(kind === "builds" ? c.keepLastNBuilds : c.keepLastNVersions),
    deleteArtifacts: c.deleteArtifacts === true,
    excludePromotedEnvironments: strings(c.excludePromotedEnvironments),
    cronExp: p?.cronExp ?? DEFAULT_POLICY_CRON,
    enabled: p ? p.enabled !== false : false,
    itemsLimit: numText(p?.itemsLimit),
    durationMinutes: numText(p?.durationInMinutes),
    skipTrashcan: p?.skipTrashcan === true,
  };
}

export type PolicyField = "key" | "description" | "include" | "packageTypes" | "includePackages" | "createdBeforeMonths" | "lastDownloadedBeforeMonths" | "keepLast" | "conditions" | "cronExp" | "itemsLimit" | "durationMinutes";
export type PolicyProblem = "required" | "pattern" | "tooLong" | "taken" | "number" | "invalid" | "none";
export type PolicyProblems = Partial<Record<PolicyField, PolicyProblem>>;

const wholeOrEmpty = (s: string) => s.trim() === "" || /^\d+$/.test(s.trim());

/** Problems of a draft; `taken` are the keys already used (only checked when `isNew`). */
export function policyProblems(d: PolicyDraft, taken: string[], isNew: boolean): PolicyProblems {
  const p: PolicyProblems = {};
  const key = d.key.trim();
  if (isNew) {
    if (!key) p.key = "required";
    else if (key.length > POLICY_KEY_MAX) p.key = "tooLong";
    else if (!KEY_RE.test(key)) p.key = "pattern";
    else if (taken.some((k) => k.toLowerCase() === key.toLowerCase())) p.key = "taken";
  }
  if (d.description.length > 1024) p.description = "tooLong";
  if (d.include.length === 0) p.include = "none";
  if (d.kind === "packages") {
    if (d.packageTypes.length === 0) p.packageTypes = "none";
    if (d.includePackages.length === 0) p.includePackages = "none";
  }
  for (const f of ["createdBeforeMonths", "lastDownloadedBeforeMonths", "keepLast"] as const) if (!wholeOrEmpty(d[f])) p[f] = "number";
  const months = (s: string) => Number(s.trim() || "0");
  const conditionSet = months(d.createdBeforeMonths) > 0 || (d.kind === "packages" && months(d.lastDownloadedBeforeMonths) > 0);
  if (!p.createdBeforeMonths && !p.lastDownloadedBeforeMonths && !conditionSet) p.conditions = "none";
  const cron = cronProblem(d.cronExp);
  if (cron) p.cronExp = cron;
  for (const f of ["itemsLimit", "durationMinutes"] as const) if (!wholeOrEmpty(d[f]) || d[f].trim() === "0") p[f] = "number";
  return p;
}

/** Fields shown on each wizard step, for the step's `valid` flag. */
export const STEP_FIELDS: PolicyField[][] = [
  ["key", "description"],
  ["include", "packageTypes", "includePackages"],
  ["createdBeforeMonths", "lastDownloadedBeforeMonths", "keepLast", "conditions"],
  ["cronExp", "itemsLimit", "durationMinutes"],
];
export const stepValid = (p: PolicyProblems, step: number) => STEP_FIELDS[step].every((f) => !p[f]);

const optNum = (s: string) => (s.trim() ? Number(s.trim()) : undefined);
const drop = <T extends Record<string, unknown>>(o: T) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined)) as T;

/**
 * The policy body: the draft over the stored policy, so criteria the editor
 * does not know are kept.
 */
export function policyFromDraft(d: PolicyDraft, stored?: CleanupPolicy): CleanupPolicy {
  const common = { includeAllProjects: d.projectKey ? undefined : d.allProjects, createdBeforeInMonths: optNum(d.createdBeforeMonths) ?? 0 };
  const own =
    d.kind === "packages"
      ? {
          includeRepos: d.include,
          excludeRepos: d.exclude,
          packageTypes: d.packageTypes,
          includePackages: d.includePackages,
          excludePackages: d.excludePackages,
          lastDownloadedBeforeInMonths: optNum(d.lastDownloadedBeforeMonths) ?? 0,
          keepLastNVersions: optNum(d.keepLast) ?? 0,
        }
      : d.kind === "builds"
        ? { includedBuilds: d.include, excludedBuilds: d.exclude, keepLastNBuilds: optNum(d.keepLast) ?? 0, deleteArtifacts: d.deleteArtifacts }
        : { includedBundles: d.include, excludedBundles: d.exclude, keepLastNVersions: optNum(d.keepLast) ?? 0, excludePromotedEnvironments: d.excludePromotedEnvironments };
  const { kind: _kind, policyType: _type, ...rest } = (stored ?? {}) as CleanupPolicy & { kind?: unknown };
  return drop({
    ...rest,
    key: stored?.key ?? d.key.trim(),
    description: d.description.trim() || undefined,
    projectKey: d.projectKey || undefined,
    cronExp: d.cronExp.trim(),
    enabled: d.enabled,
    itemsLimit: optNum(d.itemsLimit),
    durationInMinutes: optNum(d.durationMinutes),
    skipTrashcan: d.kind === "packages" ? d.skipTrashcan : undefined,
    searchCriteria: drop({ ...(stored?.searchCriteria ?? {}), ...common, ...own }),
  });
}

/** One-line reading of what a policy deletes, for the table. */
export function conditionSummary(p: CleanupPolicy, kind: PolicyKind): { created?: number; downloaded?: number; keep?: number } {
  const c = p.searchCriteria ?? {};
  return {
    created: num(c.createdBeforeInMonths) || undefined,
    downloaded: kind === "packages" ? num(c.lastDownloadedBeforeInMonths) || undefined : undefined,
    keep: num(kind === "builds" ? c.keepLastNBuilds : c.keepLastNVersions) || undefined,
  };
}
