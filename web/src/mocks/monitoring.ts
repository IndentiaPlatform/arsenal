/**
 * msw handlers and state for service status and storage monitoring (task 9.7):
 * `GET /artifactory/api/v1/system/readiness`, `GET /router/api/v1/system/health`
 * and `POST /artifactory/api/storageinfo/calculate`. Ping and storage info
 * live in handlers.ts. Health and recalculation are admin only.
 */
import { http, HttpResponse } from "msw";
import type { PlatformHealth } from "../api/monitoring";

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

export const monitoringState = {
  health: seedHealth(),
  ready: true,
  /** Recalculations asked for. */
  calculations: 0,
};

export function resetMonitoringState() {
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
