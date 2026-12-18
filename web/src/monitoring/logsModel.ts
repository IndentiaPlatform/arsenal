/** Pure helpers of the system logs and support bundle pages (task 9.6). */
import type { LogConfig, LogData, SupportBundle, SupportBundleRequest } from "../api";

/** Lines kept in the log view; older lines are dropped as new ones arrive. */
export const MAX_LOG_LINES = 2000;
/** Auto-refresh choices in seconds; 0 is off. */
export const REFRESH_CHOICES = [0, 5, 10, 30, 60] as const;
export const DEFAULT_REFRESH = 10;

export type LogView = { text: string; size: number; trimmed: boolean };
export const EMPTY_LOG: LogView = { text: "", size: 0, trimmed: false };

/** The server's suggestion rounded to the nearest choice (never off). */
export function initialRefresh(config: LogConfig | undefined): number {
  const want = config?.refreshRateSecs;
  if (!want || !Number.isFinite(want) || want <= 0) return DEFAULT_REFRESH;
  return REFRESH_CHOICES.filter((c) => c > 0).reduce((best, c) => (Math.abs(c - want) < Math.abs(best - want) ? c : best), DEFAULT_REFRESH);
}

/** Log files without duplicates or blanks, in the server's order. */
export function logFiles(config: LogConfig | undefined): string[] {
  return [...new Set((config?.logs ?? []).map((l) => l.trim()).filter(Boolean))];
}

export function logNodes(config: LogConfig | undefined): string[] {
  return [...new Set((config?.nodes ?? []).map((n) => n.trim()).filter(Boolean))];
}

/**
 * Adds one read to the view. A size below the one read before means the file
 * was rotated: the view starts over with the new content. Only the last
 * `max` lines are kept.
 */
export function appendLog(prev: LogView, data: LogData | undefined, max = MAX_LOG_LINES): LogView {
  const size = typeof data?.fileSize === "number" && data.fileSize >= 0 ? data.fileSize : prev.size;
  const content = data?.logContent ?? "";
  const rotated = size < prev.size;
  const base = rotated ? "" : prev.text;
  let text = base && content && !base.endsWith("\n") ? `${base}\n${content}` : base + content;
  let trimmed = rotated ? false : prev.trimmed;
  const lines = text.split("\n");
  // A trailing newline leaves one empty element that is not a line.
  const count = lines.length - (text.endsWith("\n") ? 1 : 0);
  if (count > max) {
    text = lines.slice(count - max).join("\n");
    trimmed = true;
  }
  return { text, size, trimmed };
}

/** File name for a downloaded log view: the log name plus the node when there are several. */
export function logDownloadName(file: string, node?: string): string {
  const base = file.replace(/[^\w.-]+/g, "_") || "log";
  const withExt = /\.(log|txt)$/i.test(base) ? base : `${base}.log`;
  return node ? withExt.replace(/(\.[^.]+)$/, `-${node.replace(/[^\w.-]+/g, "_")}$1`) : withExt;
}

// --- support bundles -------------------------------------------------------

export type BundleDraft = {
  name: string;
  description: string;
  configuration: boolean;
  system: boolean;
  logs: boolean;
  from: string;
  to: string;
  threadDump: boolean;
};
export type BundleField = "name" | "description" | "dates" | "contents";
export type BundleProblem = "required" | "tooLong" | "taken" | "order" | "future" | "nothing";

export const BUNDLE_NAME_MAX = 64;
export const BUNDLE_DESCRIPTION_MAX = 256;

const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;

/** A new bundle: everything included, logs of the last week up to today. */
export function newBundleDraft(today = new Date()): BundleDraft {
  const from = new Date(today);
  from.setDate(from.getDate() - 7);
  return { name: "", description: "", configuration: true, system: true, logs: true, from: iso(from), to: iso(today), threadDump: true };
}

export function bundleProblems(d: BundleDraft, taken: string[] = [], today = new Date()): Partial<Record<BundleField, BundleProblem>> {
  const out: Partial<Record<BundleField, BundleProblem>> = {};
  const name = d.name.trim();
  if (!name) out.name = "required";
  else if (name.length > BUNDLE_NAME_MAX) out.name = "tooLong";
  else if (taken.includes(name)) out.name = "taken";
  if (d.description.trim().length > BUNDLE_DESCRIPTION_MAX) out.description = "tooLong";
  if (d.logs) {
    if (!d.from || !d.to) out.dates = "required";
    else if (d.from > d.to) out.dates = "order";
    else if (d.to > iso(today)) out.dates = "future";
  }
  if (!d.configuration && !d.system && !d.logs && !d.threadDump) out.contents = "nothing";
  return out;
}

export function bundleRequest(d: BundleDraft): SupportBundleRequest {
  const description = d.description.trim();
  return {
    name: d.name.trim(),
    ...(description ? { description } : {}),
    parameters: {
      configuration: d.configuration,
      system: d.system,
      logs: d.logs ? { include: true, start_date: d.from, end_date: d.to } : { include: false },
      thread_dump: { count: d.threadDump ? 1 : 0, interval: 0 },
    },
  };
}

/** Newest first; bundles without a date last, by name. */
export function sortBundles(list: SupportBundle[] | undefined): SupportBundle[] {
  const time = (b: SupportBundle) => {
    const t = b.created ? Date.parse(b.created) : NaN;
    return Number.isNaN(t) ? -Infinity : t;
  };
  return [...(list ?? [])].sort((a, b) => time(b) - time(a) || (a.name ?? a.id).localeCompare(b.name ?? b.id));
}

export type BundleState = "ready" | "running" | "failed" | "unknown";
export function bundleState(b: SupportBundle): BundleState {
  const s = (b.status ?? "").toLowerCase();
  if (!s) return "ready";
  if (/success|complete|done|ready/.test(s)) return "ready";
  if (/progress|running|pending|creating|queued/.test(s)) return "running";
  if (/fail|error/.test(s)) return "failed";
  return "unknown";
}

export function bundleFileName(b: SupportBundle): string {
  return `${(b.name || b.id).replace(/[^\w.-]+/g, "_")}.zip`;
}
