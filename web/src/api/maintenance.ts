/**
 * Maintenance and system import/export (task 9.8): garbage collection,
 * storage optimisation, pruning of unreferenced data, and the full system
 * export to and import from a folder on the server. Schedules, the storage
 * quota and backup definitions live in the system configuration descriptor
 * (`artifactory.systemConfiguration` / `patchConfiguration`); running tasks in
 * `artifactory.tasks`.
 */
import { request } from "./http";

/** `GET …/system/storage/prune/status` (assumed shape; unknown fields are ignored). */
export type PruneStatus = {
  /** `idle`, `running`, `stopping`, `finished`, `stopped` or `failed`. */
  status?: string;
  started?: string;
  finished?: string;
  /** Unreferenced files removed by the current or last run. */
  removedFiles?: number;
  /** Bytes freed by the current or last run. */
  freedBytes?: number;
  message?: string;
  [extra: string]: unknown;
};

/** Body of `POST /artifactory/api/export/system`. */
export type SystemExportRequest = {
  exportPath: string;
  includeMetadata: boolean;
  createArchive: boolean;
  excludeContent: boolean;
  verbose: boolean;
  failOnError: boolean;
  failIfEmpty: boolean;
  m2: boolean;
  bypassFiltering: boolean;
};

/** Body of `POST /artifactory/api/import/system`. */
export type SystemImportRequest = {
  importPath: string;
  includeMetadata: boolean;
  verbose: boolean;
  failOnError: boolean;
  failIfEmpty: boolean;
};

const AF = "/artifactory/api";

export const maintenancePaths = {
  gc: `${AF}/system/storage/gc`,
  optimize: `${AF}/system/storage/optimize`,
  pruneStart: `${AF}/system/storage/prune/start`,
  pruneStop: `${AF}/system/storage/prune/stop`,
  pruneStatus: `${AF}/system/storage/prune/status`,
  exportSystem: `${AF}/export/system`,
  importSystem: `${AF}/import/system`,
} as const;

export const maintenance = {
  /** Run garbage collection now; answers the server's message. */
  runGc: () => request<string>(maintenancePaths.gc, { method: "POST", text: true }),
  /** Start storage optimisation; the server answers before the work is done. */
  optimize: () => request<string>(maintenancePaths.optimize, { method: "POST", text: true }),
  startPrune: () =>
    request<string>(maintenancePaths.pruneStart, {
      method: "POST",
      text: true,
    }),
  stopPrune: () => request<string>(maintenancePaths.pruneStop, { method: "POST", text: true }),
  pruneStatus: (signal?: AbortSignal) => request<PruneStatus | null>(maintenancePaths.pruneStatus, { signal }).then((r) => r ?? {}),
  /** Export the whole system to a folder on the server; answers the server's log as text. */
  exportSystem: (r: SystemExportRequest) =>
    request<string>(maintenancePaths.exportSystem, {
      method: "POST",
      body: r,
      text: true,
    }),
  /** Import a full system export from a folder on the server; answers the server's log as text. */
  importSystem: (r: SystemImportRequest) =>
    request<string>(maintenancePaths.importSystem, {
      method: "POST",
      body: r,
      text: true,
    }),
};
