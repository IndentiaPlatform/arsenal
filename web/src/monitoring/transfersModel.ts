/**
 * Pure helpers for the transfers page (`/admin/monitoring/transfers`): which
 * instances the map draws, speeds, time left, and the rows of the chart.
 */
import type { LiveTransfer, TransferCounts, TransferPeer, TransferStep, Transfers } from "../api";

/** An instance at the other end, with what moves to and from it. */
export type TransferNode = {
  id: string;
  /** Undefined for a sender that does not say who it is. */
  name?: string;
  /** Unset for an instance that only sends here and is not registered as a peer. */
  peer?: TransferPeer;
  sending: LiveTransfer[];
  receiving: LiveTransfer[];
  counts?: TransferCounts;
};

/** Every registered peer, then the senders that are not registered here. */
export function transferNodes(live: Transfers, counts: TransferCounts[] = []): TransferNode[] {
  const nodes: TransferNode[] = live.peers.map((peer) => ({
    id: peer.id,
    name: peer.name,
    peer,
    sending: live.sending.filter((x) => x.peer_id === peer.id),
    receiving: [],
    counts: counts.find((c) => c.peer_id === peer.id),
  }));
  for (const transfer of live.receiving) {
    const name = transfer.peer_name ?? undefined;
    let node = nodes.find((n) => n.name === name);
    if (!node) nodes.push((node = { id: `sender:${name ?? ""}`, name, sending: [], receiving: [] }));
    node.receiving.push(transfer);
  }
  return nodes;
}

export const totalSpeed = (list: LiveTransfer[]) => list.reduce((sum, x) => sum + x.bytes_per_second, 0);

/** Share that is across, 0 to 100; undefined when the size is unknown. */
export function percentDone(x: Pick<LiveTransfer, "done_bytes" | "size_bytes">): number | undefined {
  if (x.size_bytes === null) return undefined;
  if (x.size_bytes === 0) return 100;
  // 100% is for the state after it, when every byte is across.
  return x.done_bytes >= x.size_bytes ? 100 : Math.min(99, (x.done_bytes / x.size_bytes) * 100);
}

/** Seconds left at the present speed; undefined when that says nothing. */
export function secondsLeft(x: LiveTransfer): number | undefined {
  if (x.state !== "active" || x.size_bytes === null || x.bytes_per_second <= 0) return undefined;
  return Math.max(0, x.size_bytes - x.done_bytes) / x.bytes_per_second;
}

/** "8 s", "3 min", "1 h 5 min". */
export function formatDuration(seconds: number): string {
  const s = Math.max(1, Math.ceil(seconds));
  if (s < 60) return `${s} s`;
  const minutes = Math.round(s / 60);
  if (minutes < 60) return `${minutes} min`;
  const rest = minutes % 60;
  return `${Math.floor(minutes / 60)} h${rest ? ` ${rest} min` : ""}`;
}

/** Bits per second in decimal steps, as network limits are written; undefined without a limit. */
export function formatBandwidth(bps: number | null): string | undefined {
  if (!bps || bps < 0) return undefined;
  if (bps >= 1e9) return `${+(bps / 1e9).toFixed(1)} Gbit/s`;
  if (bps >= 1e6) return `${+(bps / 1e6).toFixed(1)} Mbit/s`;
  return `${+(bps / 1e3).toFixed(1)} kbit/s`;
}

/** `image:tag` for the path of an image manifest, else the path itself. */
export function itemName(path: string | null): string {
  if (!path) return "—";
  const image = /^v2\/(.+)\/manifests\/([^/]+)$/.exec(path);
  if (!image) return path;
  return `${image[1]}${image[2].includes(":") ? "@" : ":"}${image[2]}`;
}

/** The host of a peer's address, or the address when it is not a URL. */
export function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

/** One point of the chart, in bytes per second. */
export type SpeedRow = { at: number; time: string; sent: number; received: number };

export function speedRows(history: TransferStep[], stepSeconds: number, locale = "en-GB"): SpeedRow[] {
  const time = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
  const step = Math.max(1, stepSeconds);
  return history.map((h) => ({
    at: h.at,
    time: time.format(new Date(h.at * 1000)),
    sent: h.sent_bytes / step,
    received: h.received_bytes / step,
  }));
}

/** The counts of every peer together. */
export function totalCounts(counts: TransferCounts[]) {
  const sum = (key: Exclude<keyof TransferCounts, "peer_id">) => counts.reduce((n, c) => n + c[key], 0);
  return {
    waiting: sum("waiting"),
    waitingBytes: sum("waiting_bytes"),
    failed: sum("failed"),
    completed: sum("completed_last_day"),
    completedBytes: sum("completed_last_day_bytes"),
  };
}

/** Whether the server is leaving the peer alone after failures. */
export function isPaused(peer: TransferPeer, now: string): boolean {
  return peer.backoff_until !== null && Date.parse(peer.backoff_until) > Date.parse(now);
}
