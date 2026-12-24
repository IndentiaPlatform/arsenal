/**
 * Transfers between this instance and its peers: what moves now, and what
 * waits, failed or arrived. Admin only.
 */
import { request } from "./http";

/** A peer this instance sends to. */
export type TransferPeer = {
  id: string;
  name: string;
  endpoint_url: string;
  status: "online" | "offline" | "syncing" | "degraded";
  region: string | null;
  last_heartbeat_at: string | null;
  last_sync_at: string | null;
  /** Bits per second; null or 0 is unlimited. */
  max_bandwidth_bps: number | null;
  concurrent_transfers_limit: number | null;
  /** Until when the server leaves the peer alone after failures. */
  backoff_until: string | null;
  consecutive_failures: number;
  bytes_transferred_total: number;
};

/** One transfer in progress. */
export type LiveTransfer = {
  id: string;
  /** Set for a transfer this instance sends. */
  peer_id: string | null;
  /** What the other side is called; null when a sender does not say. */
  peer_name: string | null;
  repository: string;
  /** `image:tag`, or the path of a file. */
  name: string;
  digest: string | null;
  layer: number | null;
  layers: number | null;
  size_bytes: number | null;
  done_bytes: number;
  resumed_from_bytes: number | null;
  bytes_per_second: number;
  running_seconds: number;
  state: "active" | "finishing" | "interrupted";
};

/** Bytes that moved in one step; `at` is the end of it in Unix seconds. */
export type TransferStep = { at: number; sent_bytes: number; received_bytes: number };

/** `GET /api/v1/peers/transfers`. */
export type Transfers = {
  instance: string;
  generated_at: string;
  peers: TransferPeer[];
  sending: LiveTransfer[];
  receiving: LiveTransfer[];
  step_seconds: number;
  history: TransferStep[];
};

export type TransferTaskState = "waiting" | "failed" | "completed";

export type TransferCounts = {
  peer_id: string;
  waiting: number;
  waiting_bytes: number;
  running: number;
  failed: number;
  completed_last_day: number;
  completed_last_day_bytes: number;
};

export type TransferTask = {
  id: string;
  peer_id: string;
  peer_name: string;
  task_type: string;
  repository: string | null;
  path: string | null;
  size_bytes: number | null;
  /** Bytes that were really sent: layers the peer holds are skipped. */
  bytes_transferred: number;
  error_message: string | null;
  retry_count: number;
  max_retries: number;
  created_at: string;
  started_at: string | null;
  completed_at: string | null;
};

/** `GET /api/v1/peers/transfers/tasks`. */
export type TransferTasks = { counts: TransferCounts[]; items: TransferTask[] };

export const transfers = {
  live: (signal?: AbortSignal) => request<Transfers>("/api/v1/peers/transfers", { signal }),
  /** Counts per peer, and the first 100 tasks in one state. */
  tasks: (state: TransferTaskState, signal?: AbortSignal) =>
    request<TransferTasks>(`/api/v1/peers/transfers/tasks?state=${state}&limit=100`, { signal }),
};
