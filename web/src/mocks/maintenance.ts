/**
 * msw state and handlers for maintenance, backups and system import/export
 * (task 9.8): the `gcConfig`, `quotaConfig`, `cleanupConfig`,
 * `virtualCacheCleanupConfig` and `backups` sections of the descriptor
 * (written into it and patched from handlers.ts), and
 * `POST …/system/storage/gc|optimize|prune/start|prune/stop`,
 * `GET …/system/storage/prune/status`, `POST …/export/system`,
 * `POST …/import/system`. Everything is admin only.
 */
import { http, HttpResponse } from "msw";
import type { PruneStatus, SystemExportRequest, SystemImportRequest, SystemTask } from "../api";
import type { Backup } from "../maintenance/model";

const err = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });

const seedBackups = (): Backup[] => [
  {
    key: "backup-daily",
    enabled: true,
    cronExp: "0 0 2 * * ?",
    dir: "/var/backups/arsenal",
    retentionPeriodHours: 168,
    createArchive: false,
    excludedRepositories: [],
    excludeNewRepositories: false,
    excludeBuilds: false,
    sendMailOnError: true,
  },
  {
    key: "backup-weekly",
    enabled: false,
    cronExp: "0 0 3 ? * SUN",
    dir: "/mnt/nas/arsenal",
    retentionPeriodHours: 0,
    createArchive: false,
    excludedRepositories: ["npm-remote"],
    excludeNewRepositories: true,
    excludeBuilds: true,
    sendMailOnError: true,
  },
];

const seed = () => ({
  gcCron: "0 0 /4 * * ?",
  quota: {
    enabled: true,
    diskSpaceLimitPercentage: 95,
    diskSpaceWarningPercentage: 85,
  },
  cleanupCron: "0 12 5 * * ?",
  virtualCleanupCron: "0 12 0 * * ?",
  backups: seedBackups(),
  prune: {
    status: "idle",
    finished: "2026-11-20T03:00:00Z",
    removedFiles: 12,
  } as PruneStatus,
  /** Calls made: `gc`, `optimize`, `prune:start`, `prune:stop`, `export:<path>[:flags]`, `import:<path>[:flags]`. */
  calls: [] as string[],
  /** When set, `POST …/system/storage/gc` fails with this message (500). */
  gcRefusal: "",
  readOnly: false,
});

export const maintenanceState = seed();

export function resetMaintenanceState() {
  Object.assign(maintenanceState, seed());
}

const esc = (v: string) => v.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const tag = (name: string, v: string | number | boolean) => `<${name}>${esc(String(v))}</${name}>`;

/** The maintenance sections of the descriptor XML. */
export function maintenanceXml(): string {
  const m = maintenanceState;
  return [
    `  <gcConfig>${tag("cronExp", m.gcCron)}</gcConfig>`,
    `  <quotaConfig>${Object.entries(m.quota)
      .map(([k, v]) => tag(k, v))
      .join("")}</quotaConfig>`,
    `  <cleanupConfig>${tag("cronExp", m.cleanupCron)}</cleanupConfig>`,
    `  <virtualCacheCleanupConfig>${tag("cronExp", m.virtualCleanupCron)}</virtualCacheCleanupConfig>`,
    `  <backups>`,
    ...m.backups.map(
      (b) =>
        `    <backup>${tag("key", b.key)}${tag("enabled", b.enabled)}${tag("cronExp", b.cronExp)}${tag("dir", b.dir)}${tag("retentionPeriodHours", b.retentionPeriodHours)}${tag(
          "createArchive",
          b.createArchive,
        )}<excludedRepositories>${b.excludedRepositories.map((r) => tag("repositoryRef", r)).join("")}</excludedRepositories>${tag("sendMailOnError", b.sendMailOnError)}${tag(
          "excludeBuilds",
          b.excludeBuilds,
        )}${tag("excludeNewRepositories", b.excludeNewRepositories)}</backup>`,
    ),
    `  </backups>`,
  ].join("\n");
}

type Patch = Record<string, unknown>;
const isObj = (v: unknown): v is Patch => typeof v === "object" && v !== null && !Array.isArray(v);
const CRON = /^\S+(\s+\S+){5,6}$/;

/** Apply the maintenance parts of a merge patch; answers the error message, if any (nothing is changed then). */
export function applyMaintenancePatch(patch: Patch): string | undefined {
  const next = structuredClone({ ...maintenanceState, calls: [] });
  const cron = (section: string, set: (v: string) => void) => {
    const v = patch[section];
    if (!isObj(v) || typeof v.cronExp !== "string") return undefined;
    if (!CRON.test(v.cronExp.trim())) return `'${v.cronExp}' is not a valid cron expression`;
    set(v.cronExp.trim());
    return undefined;
  };
  const problem =
    cron("gcConfig", (v) => (next.gcCron = v)) ??
    cron("cleanupConfig", (v) => (next.cleanupCron = v)) ??
    cron("virtualCacheCleanupConfig", (v) => (next.virtualCleanupCron = v));
  if (problem) return problem;
  if (isObj(patch.quotaConfig)) {
    Object.assign(next.quota, patch.quotaConfig);
    if (next.quota.enabled && next.quota.diskSpaceWarningPercentage >= next.quota.diskSpaceLimitPercentage) return "The quota warning must be below the limit";
  }
  if (isObj(patch.backups)) {
    for (const [key, v] of Object.entries(patch.backups)) {
      if (v === null) {
        next.backups = next.backups.filter((b) => b.key !== key);
        continue;
      }
      if (!isObj(v)) continue;
      let b = next.backups.find((x) => x.key === key);
      if (!b) {
        b = { ...seedBackups()[0], key, dir: "", excludedRepositories: [] };
        next.backups.push(b);
      }
      Object.assign(b, v, { key });
      if (!b.dir.startsWith("/")) return `Backup '${key}' needs an absolute folder`;
      if (b.retentionPeriodHours === 0 && b.createArchive) return `Backup '${key}': an incremental backup cannot be an archive`;
    }
  }
  const { calls: _c, ...rest } = next;
  Object.assign(maintenanceState, rest);
  return undefined;
}

const flags = (o: Record<string, unknown>) =>
  Object.entries(o)
    .filter(([, v]) => v === true)
    .map(([k]) => k)
    .join(",");

export function maintenanceHandlers(isAdmin: () => boolean, addTask: (t: SystemTask) => void) {
  const m = maintenanceState;
  const forbidden = () => err(403, "Only an administrator can do this");
  return [
    http.get("*/api/v1/admin/registry-mode", () => isAdmin() ? HttpResponse.json({ read_only: m.readOnly, multi_node: false }) : forbidden()),
    http.put("*/api/v1/admin/registry-mode", async ({ request }) => {
      if (!isAdmin()) return forbidden();
      m.readOnly = (await request.json() as { read_only: boolean }).read_only;
      return HttpResponse.json({ read_only: m.readOnly, multi_node: false });
    }),
    http.post("*/artifactory/api/system/storage/gc", () => {
      if (!isAdmin()) return forbidden();
      if (m.gcRefusal) return err(500, m.gcRefusal);
      m.calls.push("gc");
      addTask({
        id: `task-gc-${m.calls.length + 1}`,
        type: "GarbageCollectorJob",
        state: "running",
        description: "Garbage collection",
        started: "2026-11-22T09:00:00Z",
      });
      return HttpResponse.text("Garbage collection started");
    }),
    http.post("*/artifactory/api/system/storage/optimize", () => {
      if (!isAdmin()) return forbidden();
      m.calls.push("optimize");
      return HttpResponse.text("Storage optimization scheduled");
    }),
    http.get("*/artifactory/api/system/storage/prune/status", () => (isAdmin() ? HttpResponse.json(m.prune) : forbidden())),
    http.post("*/artifactory/api/system/storage/prune/start", () => {
      if (!isAdmin()) return forbidden();
      if (m.prune.status === "running") return err(409, "Pruning is already running");
      m.calls.push("prune:start");
      m.prune = {
        status: "running",
        started: "2026-11-22T09:00:00Z",
        removedFiles: 0,
      };
      return HttpResponse.text("Pruning started");
    }),
    http.post("*/artifactory/api/system/storage/prune/stop", () => {
      if (!isAdmin()) return forbidden();
      if (m.prune.status !== "running") return err(409, "Pruning is not running");
      m.calls.push("prune:stop");
      m.prune = {
        ...m.prune,
        status: "stopped",
        finished: "2026-11-22T09:01:00Z",
      };
      return HttpResponse.text("Pruning stopped");
    }),
    http.post("*/artifactory/api/export/system", async ({ request }) => {
      if (!isAdmin()) return forbidden();
      const body = (await request.json()) as Partial<SystemExportRequest>;
      const path = (body.exportPath ?? "").replace(/\/+$/, "");
      if (!path.startsWith("/")) return err(400, "The export path must be an absolute folder on the server");
      if (path.startsWith("/readonly")) return err(500, `Cannot write to '${path}': permission denied`);
      const f = flags(body);
      m.calls.push(`export:${path}${f ? `:${f}` : ""}`);
      addTask({
        id: `task-sysexport-${m.calls.length}`,
        type: "SystemExportJob",
        state: "finished",
        description: `System export to ${path}`,
      });
      return HttpResponse.text(
        [`Exporting the system to '${path}'.`, ...(body.verbose ? ["Exported configuration", "Exported security"] : []), "System export finished."].join("\n"),
      );
    }),
    http.post("*/artifactory/api/import/system", async ({ request }) => {
      if (!isAdmin()) return forbidden();
      const body = (await request.json()) as Partial<SystemImportRequest>;
      const path = (body.importPath ?? "").replace(/\/+$/, "");
      if (!path.startsWith("/")) return err(400, "The import path must be an absolute folder on the server");
      if (path.startsWith("/missing")) return err(404, `Folder '${path}' does not hold a system export`);
      const f = flags(body);
      m.calls.push(`import:${path}${f ? `:${f}` : ""}`);
      addTask({
        id: `task-sysimport-${m.calls.length}`,
        type: "SystemImportJob",
        state: "finished",
        description: `System import from ${path}`,
      });
      return HttpResponse.text(`Importing the system from '${path}'.\nSystem import finished.`);
    }),
  ];
}
