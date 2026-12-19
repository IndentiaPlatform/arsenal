/**
 * Pure helpers for the metrics dashboard (`/admin/monitoring/dashboard`):
 * number formatting and the rows the charts draw. Kept out of the page so the
 * arithmetic is tested without rendering.
 */
import type { CurrentMetrics, SeriesPoint } from "../api";

const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

/** Bytes in binary steps with one decimal, `—` when unknown. */
export function formatBytes(n: number | null | undefined): string {
  if (n === null || n === undefined || !Number.isFinite(n)) return "—";
  let value = n;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${unit === 0 ? Math.round(value) : value.toFixed(1)} ${UNITS[unit]}`;
}

/** A count: whole numbers with thousands separators, one decimal under 10 when fractional. */
export function formatCount(n: number | null | undefined, locale = "en-GB"): string {
  if (n === null || n === undefined || !Number.isFinite(n)) return "—";
  const digits = n < 10 && !Number.isInteger(n) ? 1 : 0;
  return n.toLocaleString(locale, { maximumFractionDigits: digits, minimumFractionDigits: digits });
}

/** A duration in seconds as ms under a second, else seconds. */
export function formatSeconds(s: number | null | undefined): string {
  if (s === null || s === undefined || !Number.isFinite(s)) return "—";
  if (s < 1) return `${Math.round(s * 1000)} ms`;
  return `${s < 10 ? s.toFixed(2) : s.toFixed(1)} s`;
}

/** A 0..1 share as a percentage. */
export function formatShare(share: number | null | undefined): string {
  if (share === null || share === undefined || !Number.isFinite(share)) return "—";
  const p = share * 100;
  if (p === 0) return "0%";
  return `${p < 1 ? p.toFixed(2) : p < 10 ? p.toFixed(1) : Math.round(p)}%`;
}

/** Share of the storage quota in use, as a percentage; undefined without a quota. */
export function quotaPercent(c: Pick<CurrentMetrics, "storage_used_bytes" | "storage_quota_bytes">): number | undefined {
  const used = c.storage_used_bytes;
  const quota = c.storage_quota_bytes;
  if (used === null || quota === null || !quota) return undefined;
  return (used / quota) * 100;
}

/** "5 min", "1 h", or seconds when the window is still short. */
export function windowLabel(seconds: number): string {
  if (seconds >= 3600 && seconds % 3600 === 0) return `${seconds / 3600} h`;
  if (seconds >= 60) return `${Math.round(seconds / 60)} min`;
  return `${seconds} s`;
}

/** One row per sampler interval, as the charts draw it. */
export type ChartRow = {
  at: number;
  /** HH:MM local time of the end of the interval. */
  time: string;
  /** Per minute, normalised by the interval's length. */
  requests: number;
  errors5xx: number;
  errors4xx: number;
  p95Ms: number | null;
  downloads: number;
  uploads: number;
  authFailures: number;
  storageBytes: number | null;
};

export function chartRows(series: SeriesPoint[], locale = "en-GB"): ChartRow[] {
  const time = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" });
  return series.map((p) => {
    const perMinute = (n: number) => (p.seconds > 0 ? (n * 60) / p.seconds : n);
    return {
      at: p.at,
      time: time.format(new Date(p.at * 1000)),
      requests: perMinute(p.requests),
      errors5xx: perMinute(p.errors_5xx),
      errors4xx: perMinute(p.errors_4xx),
      p95Ms: p.p95_latency_seconds === null ? null : Math.round(p.p95_latency_seconds * 1000),
      downloads: p.downloads,
      uploads: p.uploads,
      authFailures: p.auth_failures,
      storageBytes: p.storage_used_bytes,
    };
  });
}

/** Whether any row has a non-zero value for `key`: an all-zero chart shows an empty state instead. */
export function hasData(rows: ChartRow[], ...keys: (keyof ChartRow)[]): boolean {
  return rows.some((r) => keys.some((k) => typeof r[k] === "number" && (r[k] as number) > 0));
}

/** Tone of the error-rate tile: above 5% is critical, above 1% a warning. */
export function errorTone(share: number | null): "success" | "warning" | "critical" | "default" {
  if (share === null) return "default";
  if (share > 0.05) return "critical";
  if (share > 0.01) return "warning";
  return "success";
}
