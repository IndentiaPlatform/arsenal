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

/** The tiles of the metrics dashboard: rates over the last minutes, counts over the last hour, gauges now. */
export type CurrentMetrics = {
  rate_window_seconds: number;
  requests_per_minute: number | null;
  /** Share of responses with a 5xx status, 0 to 1. */
  error_rate: number | null;
  p95_latency_seconds: number | null;
  count_window_seconds: number;
  downloads: number;
  uploads: number;
  auth_failures: number;
  scans: number;
  scan_failures: number;
  storage_used_bytes: number | null;
  storage_quota_bytes: number | null;
  artifacts: number | null;
  repositories: number | null;
  users: number | null;
  db_connections_active: number | null;
  db_connections_max: number | null;
  http_connections_open: number | null;
  scan_queue_pending: number | null;
  scan_workers_busy: number | null;
  scan_workers_capacity: number | null;
};

/** One sampler interval (a minute) of the dashboard history. */
export type SeriesPoint = {
  /** Unix seconds at the end of the interval. */
  at: number;
  seconds: number;
  requests: number;
  errors_5xx: number;
  errors_4xx: number;
  p95_latency_seconds: number | null;
  downloads: number;
  uploads: number;
  auth_failures: number;
  storage_used_bytes: number | null;
};

/** `GET /api/v1/admin/metrics/summary`. */
export type MetricsSummary = {
  enabled: boolean;
  generated_at: number;
  interval_seconds: number;
  current: CurrentMetrics;
  series: SeriesPoint[];
};

export const monitoringPaths = {
  readiness: "/artifactory/api/v1/system/readiness",
  health: "/router/api/v1/system/health",
  calculate: "/artifactory/api/storageinfo/calculate",
  metricsSummary: "/api/v1/admin/metrics/summary",
} as const;

export const monitoring = {
  readiness: (signal?: AbortSignal) => request<Readiness>(monitoringPaths.readiness, { signal }),
  health: (signal?: AbortSignal) => request<PlatformHealth>(monitoringPaths.health, { signal }),
  /** Asks the server to recalculate the storage summary; it answers before the work is done. */
  calculateStorage: () => request<unknown>(monitoringPaths.calculate, { method: "POST" }),
  /** Headline metrics and their last 24 hours (admin only). */
  metricsSummary: (signal?: AbortSignal) => request<MetricsSummary>(monitoringPaths.metricsSummary, { signal }),
};
