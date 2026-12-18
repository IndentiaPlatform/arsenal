/**
 * Pure helpers for service status and storage monitoring (task 9.7).
 */
import type { PlatformHealth, ServiceHealth, StorageInfo, StorageRepositorySummary } from "../api";

export type ServiceState = "healthy" | "starting" | "unhealthy" | "unknown";

/** Reads a reported state (`HEALTHY`, `STARTING`, `UNHEALTHY`, `OK`, …). */
export function serviceState(state: string | undefined): ServiceState {
  const s = (state ?? "").trim().toUpperCase();
  if (s === "HEALTHY" || s === "OK" || s === "UP" || s === "ONLINE") return "healthy";
  if (s === "STARTING" || s === "PENDING" || s === "INITIALIZING" || s === "STARTED") return "starting";
  if (s === "UNHEALTHY" || s === "DOWN" || s === "FAILED" || s === "ERROR" || s === "OFFLINE" || s === "STOPPED") return "unhealthy";
  return "unknown";
}

export type ServiceRow = {
  id: string;
  /** Service name without its `@node` suffix (`jfrt@abc` → `jfrt`). */
  name: string;
  node: string;
  state: ServiceState;
  rawState: string;
  url?: string;
  version?: string;
  heartbeat?: string;
  started?: string;
  details?: string;
};

function toRow(s: ServiceHealth, index: number): ServiceRow {
  const sid = (s.service_id ?? "").trim();
  const at = sid.indexOf("@");
  const node = (s.node_id ?? "").trim() || (at > 0 ? sid.slice(at + 1) : "");
  const name = (at > 0 ? sid.slice(0, at) : sid) || "—";
  const details = (s.message ?? "").trim();
  return {
    id: `${sid || "service"}|${node}|${index}`,
    name,
    node,
    state: serviceState(s.state),
    rawState: (s.state ?? "").trim(),
    url: s.url || undefined,
    version: s.version || undefined,
    heartbeat: s.last_heartbeat || undefined,
    started: s.start_time || undefined,
    details: details && details.toUpperCase() !== "OK" ? details : undefined,
  };
}

const ORDER: Record<ServiceState, number> = { unhealthy: 0, starting: 1, unknown: 2, healthy: 3 };

/** The router and every service as table rows: problems first, then by node and name. */
export function serviceRows(health: PlatformHealth | undefined): ServiceRow[] {
  if (!health) return [];
  const list: ServiceHealth[] = [];
  if (health.router && (health.router.service_id || health.router.state)) list.push({ service_id: "router", ...health.router });
  list.push(...(health.services ?? []));
  return list
    .map(toRow)
    .sort((a, b) => ORDER[a.state] - ORDER[b.state] || a.node.localeCompare(b.node) || a.name.localeCompare(b.name));
}

export type ServiceSummary = { total: number; healthy: number; nodes: number; problems: number };

export function serviceSummary(rows: ServiceRow[]): ServiceSummary {
  return {
    total: rows.length,
    healthy: rows.filter((r) => r.state === "healthy").length,
    problems: rows.filter((r) => r.state === "unhealthy").length,
    nodes: new Set(rows.map((r) => r.node).filter(Boolean)).size,
  };
}

const UNITS: Record<string, number> = { B: 1, BYTE: 1, BYTES: 1, KB: 1024, MB: 1024 ** 2, GB: 1024 ** 3, TB: 1024 ** 4, PB: 1024 ** 5 };

/** Bytes of a human size such as "2.5 GB", "870 MB" or "0 bytes"; a bare number is bytes. */
export function parseSize(text: string | number | undefined): number | undefined {
  if (typeof text === "number") return Number.isFinite(text) ? text : undefined;
  const m = /^\s*([\d.,]+)\s*([a-z]*)/i.exec(text ?? "");
  if (!m) return undefined;
  const n = Number(m[1].replace(/,/g, ""));
  const unit = (m[2] || "B").toUpperCase();
  const factor = UNITS[unit] ?? UNITS[unit.replace(/IB$/, "B")];
  return Number.isFinite(n) && factor ? n * factor : undefined;
}

/** A percentage written in the text ("3.4 MB (45.6%)", "66.67%"), if any. */
export function parsePercent(text: string | undefined): number | undefined {
  const m = /(-?[\d.]+)\s*%/.exec(text ?? "");
  const n = m ? Number(m[1]) : NaN;
  return Number.isFinite(n) ? n : undefined;
}

/** The size without the "(x%)" the server may append. */
export function sizeOnly(text: string | undefined): string | undefined {
  const s = (text ?? "").replace(/\s*\([^)]*%\)\s*$/, "").trim();
  return s || undefined;
}

export type FileStoreUsage = { type?: string; used?: string; total?: string; free?: string; percent?: number };

/** Used share of the file store: written by the server, or worked out from the sizes. */
export function fileStoreUsage(info: StorageInfo | undefined): FileStoreUsage | undefined {
  const f = info?.fileStoreSummary;
  if (!f) return undefined;
  const used = parseSize(sizeOnly(f.usedSpace));
  const total = parseSize(sizeOnly(f.totalSpace));
  const percent = parsePercent(f.usedSpace) ?? (used !== undefined && total ? (used / total) * 100 : undefined);
  return { type: f.storageType, used: sizeOnly(f.usedSpace), total: sizeOnly(f.totalSpace), free: sizeOnly(f.freeSpace), percent };
}

export type RepoUsageRow = {
  key: string;
  type?: string;
  packageType?: string;
  files?: number;
  folders?: number;
  items?: number;
  size: string;
  bytes: number;
  /** Share of the used space of all repositories. */
  percent?: number;
};

/** Per-repository usage without the TOTAL row, largest first. */
export function repoUsageRows(info: StorageInfo | undefined): RepoUsageRow[] {
  const list = (info?.repositoriesSummaryList ?? []).filter((r: StorageRepositorySummary) => r.repoKey && r.repoKey !== "TOTAL");
  const rows = list.map((r) => {
    const bytes = r.usedSpaceInBytes ?? parseSize(r.usedSpace) ?? 0;
    return {
      key: r.repoKey,
      type: r.repoType && r.repoType !== "NA" ? r.repoType : undefined,
      packageType: r.packageType && r.packageType !== "NA" ? r.packageType : undefined,
      files: r.filesCount,
      folders: r.foldersCount,
      items: r.itemsCount,
      size: r.usedSpace ?? "0 bytes",
      bytes,
      percent: parsePercent(r.percentage),
    };
  });
  const sum = rows.reduce((n, r) => n + r.bytes, 0);
  for (const r of rows) if (r.percent === undefined && sum > 0) r.percent = (r.bytes / sum) * 100;
  return rows.sort((a, b) => b.bytes - a.bytes || a.key.localeCompare(b.key));
}

/** Storage optimisation: given by the server, or the share saved by storing each binary once. */
export function optimisation(info: StorageInfo | undefined): number | undefined {
  const b = info?.binariesSummary;
  const given = parsePercent(b?.optimization);
  if (given !== undefined) return given;
  const bins = parseSize(b?.binariesSize);
  const arts = parseSize(b?.artifactsSize);
  return bins !== undefined && arts ? Math.max(0, (1 - bins / arts) * 100) : undefined;
}

/** Tone of a usage bar: warning from 75%, critical from 90%. */
export function usageTone(percent: number | undefined): "success" | "warning" | "critical" | "default" {
  if (percent === undefined) return "default";
  if (percent >= 90) return "critical";
  if (percent >= 75) return "warning";
  return "success";
}

/** A percentage for display: one decimal under 10, whole numbers above. */
export function formatPercent(p: number | undefined): string {
  if (p === undefined) return "—";
  return `${p < 10 ? Math.round(p * 10) / 10 : Math.round(p)}%`;
}

