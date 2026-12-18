/**
 * Service status and storage monitoring (task 9.7): the platform's health per
 * service and node, readiness, and the storage summary recalculation. Shapes
 * follow the public system API; fields the UI does not know are ignored.
 */
import { request } from "./http";

/** One service of the platform as the router reports it (assumed shape beyond `service_id`, `node_id`, `state`, `message`). */
export type ServiceHealth = {
  service_id?: string;
  node_id?: string;
  state?: string;
  message?: string;
  url?: string;
  version?: string;
  last_heartbeat?: string;
  start_time?: string;
  [extra: string]: unknown;
};

/** `GET /router/api/v1/system/health`. */
export type PlatformHealth = {
  router?: ServiceHealth;
  services?: ServiceHealth[];
  [extra: string]: unknown;
};

/** `GET /artifactory/api/v1/system/readiness`: `{code: "OK"}` once ready (assumed). */
export type Readiness = { code?: string; [extra: string]: unknown };

export const monitoringPaths = {
  readiness: "/artifactory/api/v1/system/readiness",
  health: "/router/api/v1/system/health",
  calculate: "/artifactory/api/storageinfo/calculate",
} as const;

export const monitoring = {
  readiness: (signal?: AbortSignal) => request<Readiness>(monitoringPaths.readiness, { signal }),
  health: (signal?: AbortSignal) => request<PlatformHealth>(monitoringPaths.health, { signal }),
  /** Asks the server to recalculate the storage summary; it answers before the work is done. */
  calculateStorage: () => request<unknown>(monitoringPaths.calculate, { method: "POST" }),
};
