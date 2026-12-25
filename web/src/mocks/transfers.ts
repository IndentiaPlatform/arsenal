/**
 * msw handlers and state for the transfers page: `GET /api/v1/peers/transfers`
 * and `GET /api/v1/peers/transfers/tasks`, both admin only.
 */
import { http, HttpResponse } from "msw";
import type { LiveTransfer, Transfers, TransferTask, TransferTasks, TransferTaskState } from "../api/transfers";

const err = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });

const MIB = 1024 * 1024;
const NOW = Date.UTC(2026, 11, 22, 20, 30, 0);
const HOMELAB = "0d7f5a52-6f0c-4d3e-9f0a-3f1f3a1f0001";
const ARCHIVE = "0d7f5a52-6f0c-4d3e-9f0a-3f1f3a1f0002";
const ago = (seconds: number) => new Date(NOW - seconds * 1000).toISOString();

const transfer = (id: string, x: Partial<LiveTransfer>): LiveTransfer => ({
  id,
  peer_id: HOMELAB,
  peer_name: "homelab",
  repository: "docker-hosted",
  name: "indentia/fleet-api:latest",
  digest: null,
  layer: null,
  layers: null,
  size_bytes: 100 * MIB,
  done_bytes: 0,
  resumed_from_bytes: null,
  bytes_per_second: 0,
  running_seconds: 0,
  state: "active",
  ...x,
});

export const seedTransfers = (): Transfers => ({
  instance: "htz",
  generated_at: new Date(NOW).toISOString(),
  peers: [
    {
      id: ARCHIVE,
      name: "archive",
      endpoint_url: "https://archive.example.test",
      status: "offline",
      region: null,
      last_heartbeat_at: ago(5400),
      last_sync_at: ago(9000),
      max_bandwidth_bps: null,
      concurrent_transfers_limit: 2,
      backoff_until: ago(-600),
      consecutive_failures: 4,
      bytes_transferred_total: 812 * MIB,
    },
    {
      id: HOMELAB,
      name: "homelab",
      endpoint_url: "https://homelab.example.test",
      status: "online",
      region: "nl",
      last_heartbeat_at: ago(20),
      last_sync_at: ago(75),
      max_bandwidth_bps: 200_000_000,
      concurrent_transfers_limit: 3,
      backoff_until: null,
      consecutive_failures: 0,
      bytes_transferred_total: 48_213 * MIB,
    },
  ],
  sending: [
    transfer("s1", { digest: "sha256:5d1c", layer: 3, layers: 7, size_bytes: 412 * MIB, done_bytes: 268 * MIB, bytes_per_second: 12 * MIB, running_seconds: 23, resumed_from_bytes: 96 * MIB }),
    transfer("s2", { repository: "models", name: "bge-m3/model.safetensors", size_bytes: 2200 * MIB, done_bytes: 1450 * MIB, bytes_per_second: 9 * MIB, running_seconds: 160 }),
    transfer("s3", { name: "indentia/agent-orchestrator:2.14.0", digest: "sha256:77aa", layer: 9, layers: 9, size_bytes: 38 * MIB, done_bytes: 38 * MIB, running_seconds: 6, state: "finishing" }),
  ],
  receiving: [
    transfer("r1", { peer_id: null, name: "indentia/searchapp:4f1c2e9", digest: "sha256:c0de", size_bytes: 96 * MIB, done_bytes: 41 * MIB, bytes_per_second: 5 * MIB, running_seconds: 8 }),
  ],
  step_seconds: 10,
  history: Array.from({ length: 89 }, (_, i) => ({
    at: NOW / 1000 - (88 - i) * 10,
    sent_bytes: i < 18 || (i > 44 && i < 52) ? 0 : (14 + ((i * 7) % 11)) * 10 * MIB,
    received_bytes: i > 60 && i < 86 ? (4 + ((i * 3) % 4)) * 10 * MIB : 0,
  })),
});

const task = (id: string, x: Partial<TransferTask>): TransferTask => ({
  id,
  peer_id: HOMELAB,
  peer_name: "homelab",
  task_type: "push",
  repository: "docker-hosted",
  path: "v2/indentia/fleet-api/manifests/latest",
  size_bytes: 612 * MIB,
  bytes_transferred: 0,
  error_message: null,
  retry_count: 0,
  max_retries: 3,
  created_at: ago(120),
  started_at: null,
  completed_at: null,
  ...x,
});

const seedTasks = (): Record<TransferTaskState, TransferTask[]> => ({
  waiting: [
    task("w1", { path: "v2/indentia/searchapp/manifests/4f1c2e9", size_bytes: 388 * MIB }),
    task("w2", { repository: "models", path: "reranker/model.safetensors", size_bytes: 1100 * MIB }),
    task("w3", { repository: "files", path: "old/release-1.0.tar.gz", size_bytes: 25 * MIB, task_type: "delete" }),
  ],
  failed: [
    task("f1", { peer_id: ARCHIVE, peer_name: "archive", error_message: "HTTP request failed: connection refused", retry_count: 3, completed_at: ago(900) }),
    task("f2", { path: "v2/indentia/gitops/manifests/1.8.2", error_message: "Remote peer returned 413: quota exceeded", retry_count: 1, completed_at: ago(300) }),
  ],
  completed: [
    task("c1", { path: "v2/indentia/fleet-api/manifests/9b2d7aa", bytes_transferred: 214 * MIB, started_at: ago(110), completed_at: ago(75) }),
    task("c2", { repository: "files", path: "tools/ig-2.3.1.tar.gz", bytes_transferred: 61 * MIB, size_bytes: 61 * MIB, started_at: ago(640), completed_at: ago(632) }),
  ],
});

const seedCounts = (): TransferTasks["counts"] => [
  { peer_id: HOMELAB, waiting: 3, waiting_bytes: 1488 * MIB, running: 3, failed: 1, completed_last_day: 142, completed_last_day_bytes: 18_400 * MIB },
  { peer_id: ARCHIVE, waiting: 0, waiting_bytes: 0, running: 0, failed: 1, completed_last_day: 0, completed_last_day_bytes: 0 },
];

export const transfersState = { live: seedTransfers(), tasks: seedTasks(), counts: seedCounts() };

export function resetTransfersState() {
  transfersState.live = seedTransfers();
  transfersState.tasks = seedTasks();
  transfersState.counts = seedCounts();
}

export function transfersHandlers(isAdmin: () => boolean) {
  return [
    http.get("*/api/v1/peers/transfers", () => (isAdmin() ? HttpResponse.json(transfersState.live) : err(403, "Admin access required"))),
    http.get("*/api/v1/peers/transfers/tasks", ({ request }) => {
      if (!isAdmin()) return err(403, "Admin access required");
      const wanted = (new URL(request.url).searchParams.get("state") ?? "waiting") as TransferTaskState;
      return HttpResponse.json({ counts: transfersState.counts, items: transfersState.tasks[wanted] } satisfies TransferTasks);
    }),
  ];
}
