/**
 * Replication (task 3.7): pure helpers for the Replications tab of local and
 * remote repositories and for the admin overview `/admin/replications`.
 */
import type { RepoClass, ReplicationConfig, ReplicationStatus } from "../api";
import type { MessageKey } from "../i18n/messages";
import { memberKey } from "./federationModel";

/** Schedule of a new replication: every day at 02:00. */
export const DEFAULT_CRON = "0 0 2 * * ?";
export const DEFAULT_SOCKET_TIMEOUT = 15000;

/** Push (a local repository copies to targets) or pull (a remote repository copies from its upstream). */
export type Direction = "push" | "pull";
export const directionOf = (rclass: RepoClass | string): Direction | undefined =>
  rclass === "local" ? "push" : rclass === "remote" ? "pull" : undefined;

// --- Cron ---

const FIELD = /^[0-9A-Za-z*?/,\-#]+$/;
const NUM = /^\d+$/;
const ANY = (f: string) => f === "*" || f === "?";
/** `*\/n` or `0/n`: every n units. */
const step = (f: string) => /^(?:\*|0)\/(\d+)$/.exec(f)?.[1];
const RANGES: [number, number][] = [
  [0, 59],
  [0, 59],
  [0, 23],
  [1, 31],
  [1, 12],
  [1, 7],
];

/** A Quartz cron expression: seconds minutes hours day-of-month month day-of-week [year]. */
export function cronProblem(expr: string): "required" | "invalid" | undefined {
  const f = expr.trim().split(/\s+/).filter(Boolean);
  if (f.length === 0) return "required";
  if (f.length < 6 || f.length > 7 || !f.every((x) => FIELD.test(x))) return "invalid";
  // Plain numbers must be in range; `?` only in day-of-month or day-of-week, and not in both.
  for (let i = 0; i < 6; i++) {
    if (NUM.test(f[i]) && (Number(f[i]) < RANGES[i][0] || Number(f[i]) > RANGES[i][1])) return "invalid";
    if (f[i].includes("?") && i !== 3 && i !== 5) return "invalid";
  }
  if (f[3] === "?" && f[5] === "?") return "invalid";
  return undefined;
}

export type CronText = { key: MessageKey; vars?: Record<string, string | number> };

const pad = (n: string) => n.padStart(2, "0");

/** A human-readable reading of the common schedules; anything else is "custom". */
export function describeCron(expr: string): CronText {
  if (cronProblem(expr)) return { key: "repl.cron.invalid" };
  const [s, m, h, dom, mon, dow, year] = expr.trim().split(/\s+/);
  if (year && year !== "*") return { key: "repl.cron.custom" };
  if (!NUM.test(s) || mon !== "*") return { key: "repl.cron.custom" };
  const anyDay = ANY(dom) && ANY(dow);
  const everyMin = step(m);
  if (everyMin && h === "*" && anyDay) return { key: "repl.cron.minutes", vars: { n: Number(everyMin) } };
  if (m === "*" && h === "*" && anyDay) return { key: "repl.cron.minutes", vars: { n: 1 } };
  if (!NUM.test(m)) return { key: "repl.cron.custom" };
  const everyHour = step(h);
  if (everyHour && anyDay) return { key: "repl.cron.hours", vars: { n: Number(everyHour), minute: pad(m) } };
  if (h === "*" && anyDay) return { key: "repl.cron.hours", vars: { n: 1, minute: pad(m) } };
  if (!NUM.test(h)) return { key: "repl.cron.custom" };
  const time = `${pad(h)}:${pad(m)}`;
  if (anyDay) return { key: "repl.cron.daily", vars: { time } };
  if (ANY(dom) && /^[A-Za-z1-7,-]+$/.test(dow)) return { key: "repl.cron.weekly", vars: { days: dow.toUpperCase(), time } };
  if (NUM.test(dom) && ANY(dow)) return { key: "repl.cron.monthly", vars: { day: Number(dom), time } };
  return { key: "repl.cron.custom" };
}

// --- Targets ---

export type UrlProblem = "required" | "invalid" | "duplicate";

/** A push target URL: required, http(s), not yet a target of this repository. */
export function targetUrlProblem(url: string, others: string[]): UrlProblem | undefined {
  const u = url.trim();
  if (!u) return "required";
  try {
    const parsed = new URL(u);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return "invalid";
  } catch {
    return "invalid";
  }
  const norm = (x: string) => x.trim().replace(/\/+$/, "");
  return others.some((o) => norm(o) === norm(u)) ? "duplicate" : undefined;
}

/** Socket timeout in milliseconds: a whole number, at least 1. */
export const timeoutProblem = (raw: string): boolean => !/^\d+$/.test(raw.trim()) || Number(raw) < 1;

/** A replication with the server's defaults filled in, without the (write-only) password. */
export function withReplicationDefaults(r: ReplicationConfig, direction: Direction): ReplicationConfig {
  const { password: _password, ...rest } = r;
  void _password;
  return {
    cronExp: DEFAULT_CRON,
    enabled: true,
    syncDeletes: false,
    syncProperties: true,
    enableEventReplication: false,
    pathPrefix: "",
    ...(direction === "push" ? { url: "", username: "", syncStatistics: false, socketTimeoutMillis: DEFAULT_SOCKET_TIMEOUT } : {}),
    ...rest,
  };
}

/** The body sent for a replication: blanks dropped, an empty password means "keep the stored one". */
export function replicationBody(r: ReplicationConfig, repoKey: string): ReplicationConfig {
  const out: ReplicationConfig = { ...r, repoKey };
  if (!out.password) delete out.password;
  if (!out.username) delete out.username;
  if (out.pathPrefix === "") delete out.pathPrefix;
  return out;
}

// --- Status ---

export type StatusTone = "success" | "warning" | "critical" | "info" | "neutral";
export const STATUSES = ["ok", "inprogress", "incomplete", "failure", "never_run"] as const;
export type KnownStatus = (typeof STATUSES)[number];
export const isKnownStatus = (s: string | null | undefined): s is KnownStatus => STATUSES.includes(s as KnownStatus);

export function statusTone(status: string | undefined): StatusTone {
  switch (status) {
    case "ok":
      return "success";
    case "inprogress":
      return "info";
    case "incomplete":
      return "warning";
    case "failure":
      return "critical";
    default:
      return "neutral";
  }
}

/** Status of one push target, or of the repository for a pull replication. */
export function statusFor(status: ReplicationStatus | undefined, url?: string): { status?: string; lastCompleted?: string } {
  if (!status) return {};
  if (url) {
    const t = status.targets?.find((x) => x.url.replace(/\/+$/, "") === url.replace(/\/+$/, ""));
    if (t) return { status: t.status, lastCompleted: t.lastCompleted };
  }
  return { status: status.status, lastCompleted: status.lastCompleted };
}

// --- Admin overview ---

export type ReplicationRow = {
  id: string;
  source: string;
  direction: Direction;
  /** Target URL (push) or the upstream URL of the remote (pull). */
  url: string;
  /** Repository key at the other end, from the URL (push only). */
  target: string;
  cronExp: string;
  enabled: boolean;
  status?: string;
  lastCompleted?: string;
};

export function replicationRows(
  repos: { key: string; rclass: RepoClass | string; url?: string }[],
  configs: Record<string, ReplicationConfig[] | undefined>,
  statuses: Record<string, ReplicationStatus | undefined>,
): ReplicationRow[] {
  const rows: ReplicationRow[] = [];
  for (const repo of repos) {
    const direction = directionOf(repo.rclass);
    const list = configs[repo.key];
    if (!direction || !list?.length) continue;
    // A local repository's schedule is shared; a target without one uses the first that has it.
    const shared = list.find((r) => r.cronExp)?.cronExp ?? "";
    for (const r of list) {
      const url = direction === "push" ? (r.url ?? "") : (r.url ?? repo.url ?? "");
      const s = statusFor(statuses[repo.key], direction === "push" ? url : undefined);
      rows.push({
        id: `${repo.key} ${url}`,
        source: repo.key,
        direction,
        url,
        target: direction === "push" ? memberKey(url) : "",
        cronExp: r.cronExp ?? shared,
        enabled: r.enabled !== false,
        status: s.status,
        lastCompleted: s.lastCompleted,
      });
    }
  }
  return rows;
}

export type RowFilter = { q?: string; source?: string; target?: string; direction?: string; status?: string };

export function filterRows(rows: ReplicationRow[], f: RowFilter): ReplicationRow[] {
  const q = f.q?.trim().toLowerCase();
  return rows.filter(
    (r) =>
      (!q || r.source.toLowerCase().includes(q) || r.url.toLowerCase().includes(q) || r.target.toLowerCase().includes(q)) &&
      (!f.source || r.source === f.source) &&
      (!f.target || r.target === f.target) &&
      (!f.direction || r.direction === f.direction) &&
      (!f.status || (f.status === "never_run" ? !r.status || r.status === "never_run" : r.status === f.status)),
  );
}

/** Worst first (failure, incomplete, running, never run, ok), then by source. */
export function sortRows(rows: ReplicationRow[]): ReplicationRow[] {
  const rank = (s?: string) => ({ failure: 0, incomplete: 1, inprogress: 2, ok: 4 })[s ?? ""] ?? 3;
  return [...rows].sort((a, b) => rank(a.status) - rank(b.status) || a.source.localeCompare(b.source) || a.url.localeCompare(b.url));
}
