/**
 * msw handlers and state for system logs and support bundles (task 9.6):
 * `/artifactory/api/system/logs/*` and `/artifactory/api/system/support/*`.
 * Admins only, like the server.
 */
import { http, HttpResponse } from "msw";
import type { SupportBundle, SupportBundleRequest } from "../api/logs";

const err = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });

/** Characters returned by a first read (`fileSize=0`): the end of the file. */
export const MOCK_TAIL_CHARS = 4000;

const line = (i: number, level: string, text: string) => `2026-11-22T08:${String(10 + (i % 50)).padStart(2, "0")}:00.000Z [${level}] ${text}\n`;

const seedFiles = (): Record<string, string> => ({
  "arsenal-service.log": [line(0, "INFO ", "Starting service"), line(1, "INFO ", "Database migrations up to date"), line(2, "WARN ", "Disk usage above 80% on /data"), line(3, "INFO ", "Listening on :8080")].join(""),
  "arsenal-access.log": line(0, "ACCEPTED", "DOWNLOAD libs-release-local:org/app/1.0/app-1.0.jar for admin/10.0.0.5"),
  "arsenal-request.log": line(0, "REQUEST", "GET /artifactory/api/repositories 200 12ms"),
  "arsenal-audit.log": "",
});

const seedBundles = (): SupportBundle[] => [
  { id: "sb-20261120", name: "upgrade-check", description: "Before the 1.2 upgrade", created: "2026-11-20T10:00:00Z", status: "success" },
  { id: "sb-20261101", name: "slow-downloads", description: "", created: "2026-11-01T15:30:00Z", status: "success" },
];

export const logState = {
  nodes: ["node-a", "node-b"],
  refreshRateSecs: 10,
  /** Log content per node and file. */
  files: {} as Record<string, Record<string, string>>,
  bundles: seedBundles(),
  created: [] as SupportBundleRequest[],
  deleted: [] as string[],
  /** Log reads as `node:file@fileSize`. */
  reads: [] as string[],
  next: 1,
};

export function resetLogState() {
  logState.nodes = ["node-a", "node-b"];
  logState.refreshRateSecs = 10;
  logState.files = { "node-a": seedFiles(), "node-b": { ...seedFiles(), "arsenal-service.log": line(0, "INFO ", "Second node ready") } };
  logState.bundles = seedBundles();
  logState.created = [];
  logState.deleted = [];
  logState.reads = [];
  logState.next = 1;
}
resetLogState();

/** Appends text to a log file of a node (tests and dev mode). */
export function appendMockLog(node: string, file: string, text: string) {
  const files = (logState.files[node] ??= {});
  files[file] = (files[file] ?? "") + text;
}

export function logHandlers(isAdmin: () => boolean) {
  const guard = () => (isAdmin() ? undefined : err(403, "Only an administrator can read system logs and support bundles"));
  return [
    http.get("*/artifactory/api/system/logs/config", () => {
      const denied = guard();
      if (denied) return denied;
      const files = Object.keys(logState.files[logState.nodes[0] ?? ""] ?? {});
      return HttpResponse.json({ logs: files, nodes: logState.nodes, refreshRateSecs: logState.refreshRateSecs });
    }),
    http.get("*/artifactory/api/system/logs/data", ({ request }) => {
      const denied = guard();
      if (denied) return denied;
      const url = new URL(request.url);
      const id = url.searchParams.get("id") ?? "";
      const node = url.searchParams.get("node") || logState.nodes[0] || "";
      const from = Number(url.searchParams.get("fileSize") ?? "0") || 0;
      logState.reads.push(`${node}:${id}@${from}`);
      if (!logState.nodes.includes(node)) return err(404, `Node '${node}' not found`);
      const content = logState.files[node]?.[id];
      if (content === undefined) return err(404, `Log file '${id}' not found`);
      const size = content.length;
      const logContent = from <= 0 || from > size ? content.slice(Math.max(0, size - MOCK_TAIL_CHARS)) : content.slice(from);
      return HttpResponse.json({ fileSize: size, logContent, lastUpdateModified: Date.now() });
    }),
    http.get("*/artifactory/api/system/support/bundles", () => {
      const denied = guard();
      if (denied) return denied;
      return HttpResponse.json({ count: logState.bundles.length, bundles: logState.bundles });
    }),
    http.post("*/artifactory/api/system/support/bundle", async ({ request }) => {
      const denied = guard();
      if (denied) return denied;
      const body = (await request.json()) as SupportBundleRequest;
      if (!body?.name?.trim()) return err(400, "A support bundle needs a name");
      if (logState.bundles.some((b) => b.name === body.name)) return err(409, `A support bundle named '${body.name}' already exists`);
      const id = `sb-new-${logState.next++}`;
      logState.created.push(body);
      logState.bundles.unshift({ id, name: body.name, description: body.description ?? "", created: new Date().toISOString(), status: "success" });
      return HttpResponse.json({ id }, { status: 201 });
    }),
    http.get("*/artifactory/api/system/support/bundle/:id/archive", ({ params }) => {
      const denied = guard();
      if (denied) return denied;
      const b = logState.bundles.find((x) => x.id === params.id);
      if (!b) return err(404, `Support bundle '${String(params.id)}' not found`);
      return new HttpResponse(new Blob([`bundle ${b.id}`], { type: "application/zip" }), { headers: { "Content-Type": "application/zip" } });
    }),
    http.delete("*/artifactory/api/system/support/bundle/:id", ({ params }) => {
      const denied = guard();
      if (denied) return denied;
      const before = logState.bundles.length;
      logState.bundles = logState.bundles.filter((b) => b.id !== params.id);
      if (logState.bundles.length === before) return err(404, `Support bundle '${String(params.id)}' not found`);
      logState.deleted.push(String(params.id));
      return new HttpResponse(null, { status: 204 });
    }),
  ];
}
