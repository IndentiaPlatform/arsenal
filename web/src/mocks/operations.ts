/** Browser demo fixtures. Never dispatch real jobs or infer a security verdict. */
import { http, HttpResponse } from "msw";
import type { Job, Model, Snapshot, Sync } from "../api/models";
import type {
  DistributionJobDetail,
  EdgeNode,
  RuntimeCluster,
  GovernanceApplication,
  GovernancePolicy,
  GovernanceEvaluation,
  GovernanceWaiver,
} from "../api/enterprise";

const models = "*/api/v1/models";
const governance = "*/api/v1/governance";
const runtime = "*/api/v1/runtime";
const edges = "*/api/v1/distribution/edges";
const jobs = "*/api/v1/distribution/jobs";
const dragonfly = "*/api/v1/dragonfly/preheat";
const endpoint = "https://models.example.test";
const actor = "demo";
const now = () => new Date().toISOString();
const id = () => crypto.randomUUID();
const missing = () => HttpResponse.json({ message: "Unknown demo resource" }, { status: 404 });
const empty = () => new HttpResponse(null, { status: 204 });
const initial = () => ({
  sync: new Map<string, Job>(),
  catalog: new Map<string, Model>(),
  snapshots: new Map<string, Snapshot>(),
  apps: new Map<string, GovernanceApplication>([
    [
      "pay",
      {
        id: "pay",
        key: "pay",
        name: "Payments",
        project_key: "alpha",
        criticality: "high",
        description: "",
        owner: actor,
        labels: {},
        created_by: actor,
        created_at: now(),
        updated_at: now(),
      },
    ],
  ]),
  policies: new Map<string, GovernancePolicy>(),
  evaluations: new Map<string, GovernanceEvaluation[]>(),
  waivers: new Map<string, GovernanceWaiver>(),
  clusters: new Map<string, RuntimeCluster>(),
  edges: new Map<string, EdgeNode>(),
  jobs: new Map<string, DistributionJobDetail>(),
  preheat: 0,
});
let data = initial();
function collection<T extends { id: string }>(
  url: string,
  store: () => Map<string, T>,
  key: (item: T) => string,
  defaults: Partial<T>,
) {
  return [
    http.get(url, ({ request }) => {
      const project = new URL(request.url).searchParams.get("project_key");
      return HttpResponse.json(
        [...store().values()].filter((item) => !project || !("project_key" in item) || item.project_key === project),
      );
    }),
    http.post(url, async ({ request }) => {
      const value = {
        ...defaults,
        ...((await request.json()) as T),
        id: id(),
        created_at: now(),
        updated_at: now(),
        created_by: actor,
      };
      store().set(key(value), value);
      return HttpResponse.json(value);
    }),
    http.delete(url + "/:id", ({ params }) => (store().delete(String(params.id)) ? empty() : missing())),
  ];
}
export function resetOperations() {
  data = initial();
}
export const operationHandlers = [
  http.get(models + "/sources", () => HttpResponse.json([{ name: "MatrixHub", endpoint, authenticated: true }])),
  http.get(models + "/catalog/:repo", ({ params }) =>
    HttpResponse.json([...data.catalog.values()].filter((m) => m.repository === params.repo)),
  ),
  http.post(models + "/sync", async ({ request }) => {
    const body = (await request.json()) as Sync;
    const job: Job = { id: id(), request: body, state: "running", completed: 0, total: 1, bytes: 0 };
    data.sync.set(job.id, job);
    return HttpResponse.json(job);
  }),
  http.delete(models + "/sync/:id", ({ params }) => {
    const job = data.sync.get(String(params.id));
    if (!job) return missing();
    job.state = "cancelled";
    return empty();
  }),
  http.get(models + "/sync/:id", ({ params }) => {
    const job = data.sync.get(String(params.id));
    if (!job) return missing();
    if (job.state === "running") {
      const { repository, model } = job.request;
      const item: Model = {
        id: id(),
        repository,
        model,
        commit: "d".repeat(40),
        sha256: "e".repeat(64),
        state: "review",
        metadata: { tensorElements: 24, weights: 1, scan: "demo" },
        bytes: 256,
        files: 1,
        created: now(),
      };
      data.catalog.set(item.id, item);
      data.snapshots.set(item.id, {
        ...item,
        imported_by: actor,
        manifest: {
          endpoint,
          model,
          commit: item.commit,
          files: [{ path: "weights.safetensors", size: item.bytes, sha256: item.sha256 }],
        },
        decisions: [],
        evidence: [],
      });
      Object.assign(job, { state: "completed", completed: 1, bytes: item.bytes, snapshot: item.id });
    }
    return HttpResponse.json(job);
  }),
  http.get(models + "/snapshots/:id", ({ params }) => {
    const s = data.snapshots.get(String(params.id));
    return s ? HttpResponse.json(s) : missing();
  }),
  http.get(models + "/snapshots/:id/manifest", ({ params }) => {
    const snapshot = data.snapshots.get(String(params.id));
    return snapshot ? HttpResponse.json(snapshot.manifest) : missing();
  }),
  http.post(models + "/snapshots/:id/evidence", async ({ params, request }) => {
    const snapshot = data.snapshots.get(String(params.id));
    if (!snapshot) return missing();
    const body = (await request.json()) as { sha256: string; profile: string; report_sha256: string };
    if (snapshot.sha256 !== body.sha256) return new HttpResponse(null, { status: 409 });
    snapshot.evidence.push({ actor, profile: body.profile, report_sha256: body.report_sha256 });
    return new HttpResponse(null, { status: 204 });
  }),
  http.post(models + "/snapshots/:id/decision", async ({ params, request }) => {
    const s = data.snapshots.get(String(params.id)),
      item = data.catalog.get(String(params.id));
    if (!s || !item) return missing();
    const body = (await request.json()) as {
      state: "released" | "revoked";
      sha256: string;
      expected_decisions: number;
    };
    if (body.sha256 !== s.sha256 || body.expected_decisions !== s.decisions.length)
      return HttpResponse.json({ message: "Stale decision" }, { status: 409 });
    s.state = item.state = body.state;
    s.decisions.push({ state: body.state, at: now(), actor });
    return HttpResponse.json(item);
  }),
  ...collection(
    governance + "/applications",
    () => data.apps,
    (a) => a.key,
    { project_key: "", criticality: "medium" },
  ),
  ...collection(
    governance + "/policies",
    () => data.policies,
    (p) => p.key,
    { enabled: true, stage_scope: [], rules: [] },
  ),
  ...collection(
    governance + "/waivers",
    () => data.waivers,
    (w) => w.id,
    { status: "pending", requested_by: actor },
  ),
  http.post(governance + "/waivers/:id/:action", ({ params }) => {
    const w = data.waivers.get(String(params.id));
    if (!w) return missing();
    w.status = params.action === "approve" ? "approved" : params.action === "reject" ? "rejected" : "revoked";
    return HttpResponse.json(w);
  }),
  http.get(governance + "/activity", () => HttpResponse.json([])),
  http.get(governance + "/applications/:key/evaluations", ({ params }) =>
    HttpResponse.json(data.evaluations.get(String(params.key)) ?? []),
  ),
  http.post(governance + "/applications/:key/evaluations", async ({ request, params }) => {
    const key = String(params.key),
      body = (await request.json()) as GovernanceEvaluation;
    const entry = {
      ...body,
      id: id(),
      application_id: key,
      evaluated_by: actor,
      evaluated_at: now(),
      status: "demo",
      summary: {},
      verdicts: [],
    };
    data.evaluations.set(key, [entry, ...(data.evaluations.get(key) ?? [])]);
    return HttpResponse.json(entry);
  }),
  ...collection(
    runtime + "/clusters",
    () => data.clusters,
    (c) => c.id,
    { status: "pending", agent_version: "" },
  ),
  http.get(runtime + "/clusters/:id/workloads", () => HttpResponse.json([])),
  http.get(runtime + "/overview", () =>
    HttpResponse.json({
      total_clusters: data.clusters.size,
      connected_clusters: 0,
      total_workloads: 0,
      verified_workloads: 0,
      shadow_workloads: 0,
      vulnerable_workloads: 0,
    }),
  ),
  ...collection(
    edges,
    () => data.edges,
    (e) => e.id,
    { status: "unknown", region: "", zone: "" },
  ),
  http.post(edges + "/:id/health", ({ params }) => {
    const edge = data.edges.get(String(params.id));
    return edge ? HttpResponse.json(edge) : missing();
  }),
  http.get(jobs, () => HttpResponse.json([...data.jobs.values()])),
  http.get(jobs + "/:id", ({ params }) => {
    const job = data.jobs.get(String(params.id));
    return job ? HttpResponse.json(job) : missing();
  }),
  http.post(jobs, async ({ request }) => {
    const body = (await request.json()) as DistributionJobDetail & { edge_names?: string[]; regions?: string[] };
    const jobId = id();
    const targets = [...data.edges.values()]
      .filter(
        (e) =>
          (!body.edge_names?.length || body.edge_names.includes(e.name)) &&
          (!body.regions?.length || body.regions.includes(e.region)),
      )
      .map((e) => ({
        id: id(),
        job_id: jobId,
        edge_node_id: e.id,
        edge_node_name: e.name,
        status: "preview",
        artifact_count: 0,
        transferred_bytes: 0,
        message: "Demo",
      }));
    const job = {
      ...body,
      id: jobId,
      dry_run: true,
      targets,
      target_summary: { total: targets.length },
      initiated_by: actor,
      status: "preview",
      created_at: now(),
    };
    data.jobs.set(job.id, job);
    return HttpResponse.json(job);
  }),
  http.post(dragonfly, () => HttpResponse.json({ id: ++data.preheat, type: "preheat", state: "PENDING" })),
  http.get("*/api/v1/registry-distribution/jobs", () => HttpResponse.json({ targets: [], jobs: [] })),
  http.get(dragonfly + "/:id", ({ params }) =>
    HttpResponse.json({ id: Number(params.id), type: "preheat", state: "SUCCESS" }),
  ),
];
