/**
 * System logs and support bundles (task 9.6): the live log tail and the
 * support bundles of the server. Shapes follow the public system API; fields
 * the UI does not know are ignored.
 */
import { request, requestBlob } from "./http";

const SYS = "/artifactory/api/system";
const enc = encodeURIComponent;

/** Log files the server offers, its nodes and the refresh it suggests (assumed shape). */
export type LogConfig = { logs?: string[]; nodes?: string[]; refreshRateSecs?: number };

/**
 * One read of a log file. `fileSize` is how far the server has read; send it
 * back to get only what was written since (assumed shape).
 */
export type LogData = { fileSize?: number; logContent?: string; lastUpdateModified?: number };

export type SupportBundle = { id: string; name?: string; description?: string; created?: string; status?: string };
export type SupportBundleList = { count?: number; bundles?: SupportBundle[] };

export type SupportBundleRequest = {
  name: string;
  description?: string;
  parameters: {
    configuration: boolean;
    system: boolean;
    logs: { include: boolean; start_date?: string; end_date?: string };
    thread_dump: { count: number; interval: number };
  };
};
export type SupportBundleCreated = { id?: string; [extra: string]: unknown };

export const logPaths = {
  config: `${SYS}/logs/config`,
  data: `${SYS}/logs/data`,
  bundles: `${SYS}/support/bundles`,
  bundle: `${SYS}/support/bundle`,
} as const;

export const systemLogs = {
  config: (signal?: AbortSignal) => request<LogConfig>(logPaths.config, { signal }),
  /** `id` is the log file; `fileSize` 0 reads the end of the file. The node goes as `node` (assumed). */
  data: (id: string, fileSize: number, node?: string, signal?: AbortSignal) =>
    request<LogData>(logPaths.data, { query: { id, fileSize, node }, signal }),
};

export const supportBundles = {
  list: (signal?: AbortSignal) => request<SupportBundleList>(logPaths.bundles, { signal }),
  create: (body: SupportBundleRequest) => request<SupportBundleCreated>(logPaths.bundle, { method: "POST", body }),
  archive: (id: string) => requestBlob(`${logPaths.bundle}/${enc(id)}/archive`),
  remove: (id: string) => request<unknown>(`${logPaths.bundle}/${enc(id)}`, { method: "DELETE" }),
};
