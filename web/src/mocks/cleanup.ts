/**
 * msw handlers and state for cleanup policies (task 9.9):
 * `/artifactory/api/cleanup/*`. Admins only, like the server. A run finishes
 * at once in the mock unless `cleanupState.holdRuns` is set.
 */
import { http, HttpResponse } from "msw";
import type { CleanupPolicy, CleanupRun, PolicyKind } from "../api/cleanup";

const err = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });
const KINDS: PolicyKind[] = ["packages", "builds", "bundles"];
const TYPE: Record<PolicyKind, string> = { packages: "packages", builds: "builds", bundles: "releaseBundles" };

type Stored = CleanupPolicy & { kind: PolicyKind };

const seedPolicies = (): Stored[] => [
  {
    kind: "packages",
    key: "old-snapshots",
    description: "Snapshots nobody downloaded for half a year",
    cronExp: "0 0 3 ? * SUN",
    enabled: true,
    itemsLimit: 10000,
    durationInMinutes: 120,
    skipTrashcan: false,
    searchCriteria: {
      includeAllProjects: true,
      includeRepos: ["libs-snapshot-local"],
      excludeRepos: [],
      packageTypes: ["maven"],
      includePackages: ["**"],
      excludePackages: [],
      createdBeforeInMonths: 6,
      lastDownloadedBeforeInMonths: 6,
      keepLastNVersions: 3,
    },
  },
  {
    kind: "builds",
    key: "ci-builds",
    cronExp: "0 30 2 * * ?",
    enabled: false,
    projectKey: "alpha",
    searchCriteria: { includedBuilds: ["ci-*"], excludedBuilds: [], createdBeforeInMonths: 12, keepLastNBuilds: 10, deleteArtifacts: true },
  },
];

const seedRuns = (): CleanupRun[] => [
  {
    runId: "run-2",
    policyKey: "old-snapshots",
    policyType: "packages",
    status: "COMPLETED",
    dryRun: true,
    startTime: "2026-11-21T03:00:00Z",
    endTime: "2026-11-21T03:04:00Z",
    deletedItems: 42,
    deletedBytes: 52428800,
  },
  {
    runId: "run-1",
    policyKey: "ci-builds",
    policyType: "builds",
    status: "FAILED",
    dryRun: false,
    startTime: "2026-11-14T02:30:00Z",
    endTime: "2026-11-14T02:31:00Z",
    deletedItems: 0,
    deletedBytes: 0,
  },
];

export const cleanupState = {
  policies: seedPolicies(),
  runs: seedRuns(),
  /** Requests seen, as `METHOD kind/key[/action]` (tests). */
  calls: [] as string[],
  /** Bodies sent on create and update (tests). */
  bodies: [] as CleanupPolicy[],
  /** New runs stay `RUNNING` until stopped (tests). */
  holdRuns: false,
  next: 3,
};

export function resetCleanupState() {
  cleanupState.policies = seedPolicies();
  cleanupState.runs = seedRuns();
  cleanupState.calls = [];
  cleanupState.bodies = [];
  cleanupState.holdRuns = false;
  cleanupState.next = 3;
}
resetCleanupState();

const view = (p: Stored): CleanupPolicy => {
  const { kind, ...rest } = p;
  return { ...rest, policyType: TYPE[kind] };
};

export function cleanupHandlers(isAdmin: () => boolean) {
  const guard = () => (isAdmin() ? undefined : err(403, "Only an administrator can manage cleanup policies"));
  const find = (kind: string, key: string) => cleanupState.policies.find((p) => p.kind === kind && p.key === key);
  const kindOf = (k: unknown): PolicyKind | undefined => (KINDS as unknown[]).includes(k) ? (k as PolicyKind) : undefined;
  const base = "*/artifactory/api/cleanup";
  return [
    http.get(`${base}/policies/view`, () => guard() ?? HttpResponse.json({ policies: cleanupState.policies.map(view) })),
    http.get(`${base}/policies/runs/view`, () => guard() ?? HttpResponse.json({ runs: cleanupState.runs })),
    http.get(`${base}/policies/runs/summaryReports`, ({ request }) => {
      const denied = guard();
      if (denied) return denied;
      const id = new URL(request.url).searchParams.get("runId") ?? "";
      const run = cleanupState.runs.find((r) => r.runId === id);
      if (!run) return err(404, `Run '${id}' not found`);
      const reports = run.deletedItems
        ? [
            { name: "libs-snapshot-local", type: "maven", items: Math.ceil(run.deletedItems / 2), sizeBytes: Math.ceil((run.deletedBytes ?? 0) / 2) },
            { name: "libs-snapshot-local/org/old", type: "maven", items: Math.floor(run.deletedItems / 2), sizeBytes: Math.floor((run.deletedBytes ?? 0) / 2) },
          ]
        : [];
      return HttpResponse.json({ runId: id, reports });
    }),
    http.get(`${base}/policies/runs/downloadReport`, ({ request }) => {
      const denied = guard();
      if (denied) return denied;
      const id = new URL(request.url).searchParams.get("runId") ?? "";
      const run = cleanupState.runs.find((r) => r.runId === id);
      if (!run) return err(404, `Run '${id}' not found`);
      return new HttpResponse(`path,size\nlibs-snapshot-local/a.jar,1024\n`, { headers: { "Content-Type": "text/csv" } });
    }),
    // Backend: `PUT …/policies/runs/:run_id {"action":"stop"}` (compat/cleanup/run.rs); there is no stop-all.
    http.put(`${base}/policies/runs/:runId`, async ({ params, request }) => {
      const denied = guard();
      if (denied) return denied;
      const body = (await request.json().catch(() => null)) as { action?: string } | null;
      if (body?.action !== "stop") return err(400, "Invalid action, the supported action is 'stop'");
      const run = cleanupState.runs.find((r) => r.runId === params.runId);
      if (!run) return err(404, `Run '${String(params.runId)}' does not exist`);
      cleanupState.calls.push(`PUT stop ${run.runId}`);
      Object.assign(run, { status: "STOPPED", endTime: new Date().toISOString() });
      return new HttpResponse(null, { status: 204 });
    }),
    // Backend: compat/cleanup/crud.rs mounts it under the packages root only.
    http.put(`${base}/packages/policies/forceDisableAll`, () => {
      const denied = guard();
      if (denied) return denied;
      cleanupState.calls.push("PUT disableAll");
      for (const p of cleanupState.policies) p.enabled = false;
      return new HttpResponse(null, { status: 204 });
    }),
    http.get(`${base}/:kind/policies/:key`, ({ params }) => {
      const denied = guard();
      if (denied) return denied;
      const p = find(String(params.kind), String(params.key));
      return p ? HttpResponse.json(view(p)) : err(404, `Policy '${String(params.key)}' not found`);
    }),
    http.post(`${base}/:kind/policies/:key/enablement`, async ({ params, request }) => {
      const denied = guard();
      if (denied) return denied;
      const p = find(String(params.kind), String(params.key));
      if (!p) return err(404, `Policy '${String(params.key)}' not found`);
      const body = (await request.json()) as { enabled?: unknown };
      if (typeof body?.enabled !== "boolean") return err(400, "enabled must be true or false");
      cleanupState.calls.push(`POST ${p.kind}/${p.key}/enablement=${body.enabled}`);
      p.enabled = body.enabled;
      return new HttpResponse(null, { status: 204 });
    }),
    http.put(`${base}/:kind/policies/:key/run`, async ({ params, request }) => {
      const denied = guard();
      if (denied) return denied;
      const p = find(String(params.kind), String(params.key));
      if (!p) return err(404, `Policy '${String(params.key)}' not found`);
      const body = (await request.json().catch(() => ({}))) as { dryRun?: unknown };
      const dryRun = body?.dryRun === true;
      cleanupState.calls.push(`PUT ${p.kind}/${p.key}/run${dryRun ? "?dry" : ""}`);
      if (cleanupState.runs.some((r) => r.policyKey === p.key && /RUNNING/i.test(r.status ?? ""))) return err(409, `Policy '${p.key}' is already running`);
      const runId = `run-${cleanupState.next++}`;
      const now = new Date().toISOString();
      cleanupState.runs.unshift({
        runId,
        policyKey: p.key,
        policyType: TYPE[p.kind],
        status: cleanupState.holdRuns ? "RUNNING" : "COMPLETED",
        dryRun,
        startTime: now,
        endTime: cleanupState.holdRuns ? undefined : now,
        deletedItems: cleanupState.holdRuns ? undefined : 7,
        deletedBytes: cleanupState.holdRuns ? undefined : 7168,
      });
      return HttpResponse.json({ runId });
    }),
    http.post(`${base}/:kind/policies/:key`, async ({ params, request }) => {
      const denied = guard();
      if (denied) return denied;
      const kind = kindOf(params.kind);
      if (!kind) return err(404, "Not found");
      const body = (await request.json()) as CleanupPolicy;
      const key = String(params.key);
      if (cleanupState.policies.some((p) => p.key.toLowerCase() === key.toLowerCase())) return err(409, `A policy named '${key}' already exists`);
      if (!body || body.key !== key) return err(400, "The key in the body must match the path");
      cleanupState.calls.push(`POST ${kind}/${key}`);
      cleanupState.bodies.push(body);
      cleanupState.policies.push({ ...body, kind });
      return HttpResponse.json(body, { status: 201 });
    }),
    http.put(`${base}/:kind/policies/:key`, async ({ params, request }) => {
      const denied = guard();
      if (denied) return denied;
      const p = find(String(params.kind), String(params.key));
      if (!p) return err(404, `Policy '${String(params.key)}' not found`);
      const body = (await request.json()) as CleanupPolicy;
      cleanupState.calls.push(`PUT ${p.kind}/${p.key}`);
      cleanupState.bodies.push(body);
      const at = cleanupState.policies.indexOf(p);
      cleanupState.policies[at] = { ...body, key: p.key, kind: p.kind };
      return HttpResponse.json(body);
    }),
    http.delete(`${base}/:kind/policies/:key`, ({ params }) => {
      const denied = guard();
      if (denied) return denied;
      const p = find(String(params.kind), String(params.key));
      if (!p) return err(404, `Policy '${String(params.key)}' not found`);
      cleanupState.calls.push(`DELETE ${p.kind}/${p.key}`);
      cleanupState.policies = cleanupState.policies.filter((x) => x !== p);
      return new HttpResponse(null, { status: 204 });
    }),
  ];
}
