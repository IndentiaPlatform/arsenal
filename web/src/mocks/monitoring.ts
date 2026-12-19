/**
 * msw handlers and state for service status and storage monitoring (task 9.7):
 * `GET /artifactory/api/v1/system/readiness`, `GET /router/api/v1/system/health`
 * `POST /artifactory/api/storageinfo/calculate` and the metrics dashboard's
 * `GET /api/v1/admin/metrics/summary`. Ping and storage info
 * live in handlers.ts. Health and recalculation are admin only.
 */
import { http, HttpResponse } from "msw";
import type { MetricsSummary, PlatformHealth } from "../api/monitoring";

const err = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });

const seedHealth = (): PlatformHealth => ({
  router: { node_id: "node-a", state: "HEALTHY", message: "OK", url: "http://node-a:8082", version: "7.3.1", start_time: "2026-11-20T07:00:00Z", last_heartbeat: "2026-11-22T08:59:30Z" },
  services: [
    { service_id: "arsenal@node-a", node_id: "node-a", state: "HEALTHY", message: "OK", url: "http://node-a:8081", version: "1.2.0", start_time: "2026-11-20T07:00:05Z", last_heartbeat: "2026-11-22T08:59:31Z" },
    { service_id: "access@node-a", node_id: "node-a", state: "HEALTHY", message: "OK", url: "http://node-a:8040", version: "1.2.0", start_time: "2026-11-20T07:00:03Z", last_heartbeat: "2026-11-22T08:59:29Z" },
    { service_id: "arsenal@node-b", node_id: "node-b", state: "UNHEALTHY", message: "Database connection refused", url: "http://node-b:8081", version: "1.2.0", start_time: "2026-11-21T12:00:00Z", last_heartbeat: "2026-11-22T08:41:02Z" },
    { service_id: "events@node-b", node_id: "node-b", state: "STARTING", message: "Waiting for the access service", url: "http://node-b:8061", version: "1.2.0", start_time: "2026-11-22T08:58:00Z" },
  ],
});

/** An hour of dashboard history ending at 09:00 UTC, with one burst of 5xx errors. */
export const seedMetricsSummary = (): MetricsSummary => {
  const end = Date.UTC(2026, 10, 22, 9, 0, 0) / 1000;
  const series = Array.from({ length: 60 }, (_, i) => ({
    at: end - (59 - i) * 60,
    seconds: 60,
    requests: 120 + (i % 10) * 6,
    errors_5xx: i === 42 ? 9 : 0,
    errors_4xx: i % 15 === 0 ? 4 : 1,
    p95_latency_seconds: 0.08 + (i % 7) * 0.01,
    downloads: 20 + (i % 5),
    uploads: i % 6 === 0 ? 3 : 0,
    auth_failures: i === 30 ? 2 : 0,
    storage_used_bytes: 5_368_709_120 + i * 1_048_576,
  }));
  return {
    enabled: true,
    generated_at: end,
    interval_seconds: 60,
    current: {
      rate_window_seconds: 300,
      requests_per_minute: 150,
      error_rate: 0.012,
      p95_latency_seconds: 0.112,
      count_window_seconds: 3600,
      downloads: 1320,
      uploads: 30,
      auth_failures: 2,
      scans: 30,
      scan_failures: 1,
      storage_used_bytes: 5_430_575_104,
      storage_quota_bytes: 10_737_418_240,
      artifacts: 4821,
      repositories: 37,
      users: 58,
      db_connections_active: 4,
      db_connections_max: 50,
      http_connections_open: 12,
      scan_queue_pending: 3,
      scan_workers_busy: 2,
      scan_workers_capacity: 4,
    },
    series,
  };
};

export const monitoringState = {
  metrics: seedMetricsSummary(),
  health: seedHealth(),
  ready: true,
  /** Recalculations asked for. */
  calculations: 0,
};

export function resetMonitoringState() {
  monitoringState.metrics = seedMetricsSummary();
  monitoringState.health = seedHealth();
  monitoringState.ready = true;
  monitoringState.calculations = 0;
}
resetMonitoringState();

export function monitoringHandlers(isAdmin: () => boolean) {
  return [
    http.get("*/artifactory/api/v1/system/readiness", () =>
      monitoringState.ready ? HttpResponse.json({ code: "OK" }) : HttpResponse.json({ code: "UNAVAILABLE" }, { status: 503 }),
    ),
    http.get("*/api/v1/admin/metrics/summary", () =>
      isAdmin() ? HttpResponse.json(monitoringState.metrics) : err(403, "Only an administrator can read the metrics"),
    ),
    http.get("*/router/api/v1/system/health", () =>
      isAdmin() ? HttpResponse.json(monitoringState.health) : err(403, "Only an administrator can read the service status"),
    ),
    http.post("*/artifactory/api/storageinfo/calculate", () => {
      if (!isAdmin()) return err(403, "Only an administrator can recalculate storage");
      monitoringState.calculations++;
      return new HttpResponse(null, { status: 202 });
    }),
  ];
}
