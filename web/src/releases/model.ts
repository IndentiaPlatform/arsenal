/** Release Lifecycle (task 8.1): rows of the bundle list and the versions tab. */
import type { StatusBadgeVariant } from "@indentia/ui/ops/kpi";
import type { ReleaseBundleGroup, ReleaseBundleName, ReleaseBundleRecord } from "../api/types";

export type BundleSource = "created" | "received";
export const BUNDLE_SOURCES: BundleSource[] = ["created", "received"];

export type BundleRow = { name: string; project?: string; source: BundleSource; latest?: string; repository?: string };

/** Key of a bundle across projects. */
export const bundleKey = (r: { name: string; project?: string }) => `${r.project ?? ""}\u0000${r.name}`;

const rowsOf = (list: ReleaseBundleName[], source: BundleSource): BundleRow[] =>
  list
    .filter((b) => b.release_bundle_name)
    .map((b) => ({
      name: b.release_bundle_name,
      project: b.project_key || undefined,
      source,
      latest: b.release_bundle_version_latest || undefined,
      repository: b.repository_key,
    }));

/** One row per bundle and project: bundles created here first, then received ones not created here, by name. */
export function bundleRows(created: ReleaseBundleName[], received: ReleaseBundleName[] = []): BundleRow[] {
  const seen = new Set<string>();
  return [...rowsOf(created, "created"), ...rowsOf(received, "received")]
    .filter((r) => {
      const k = bundleKey(r);
      if (seen.has(k)) return false;
      seen.add(k);
      return true;
    })
    .sort((a, b) => a.name.localeCompare(b.name) || (a.project ?? "").localeCompare(b.project ?? ""));
}

/** The summaries by bundle key; a summary without a project also matches a bundle in the default project. */
export function groupIndex(groups: ReleaseBundleGroup[]): (row: BundleRow) => ReleaseBundleGroup | undefined {
  const map = new Map(groups.map((g) => [bundleKey({ name: g.release_bundle_name, project: g.project_key || undefined }), g]));
  return (row) => map.get(bundleKey(row)) ?? map.get(bundleKey({ name: row.name }));
}

export type BundleFilter = { q: string; source?: string; stage?: string; status?: string };

/** Partial, case-insensitive name search plus the source, stage and status filters. */
export function matchesBundle(row: BundleRow, group: ReleaseBundleGroup | undefined, f: BundleFilter): boolean {
  if (!row.name.toLowerCase().includes(f.q.trim().toLowerCase())) return false;
  if (f.source && row.source !== f.source) return false;
  if (f.stage && !(group?.stages ?? []).includes(f.stage)) return false;
  if (f.status && !(group?.statuses ?? []).map((s) => s.toUpperCase()).includes(f.status.toUpperCase())) return false;
  return true;
}

/** Distinct values of the summaries, sorted (filter options). */
export const distinct = (groups: ReleaseBundleGroup[], pick: (g: ReleaseBundleGroup) => string[] | undefined) =>
  [...new Set(groups.flatMap((g) => pick(g) ?? []).filter(Boolean))].sort((a, b) => a.localeCompare(b));

export const KNOWN_STATUSES = ["COMPLETED", "PROCESSING", "STARTED", "FAILED", "DELETING"] as const;
export type KnownStatus = (typeof KNOWN_STATUSES)[number];
export const isKnownStatus = (s: string | undefined): s is KnownStatus => KNOWN_STATUSES.includes((s ?? "").toUpperCase() as KnownStatus);

export function statusVariant(status: string | undefined): StatusBadgeVariant {
  switch ((status ?? "").toUpperCase()) {
    case "COMPLETED":
      return "success";
    case "PROCESSING":
    case "STARTED":
    case "DELETING":
      return "pending";
    case "FAILED":
      return "critical";
    default:
      return "neutral";
  }
}

/** Last activity of a version: its own time, else its creation. */
export const lastActivity = (v: ReleaseBundleRecord) => v.last_activity_time || v.created;

/** Newest activity first (unknown times last), then by version. */
export const byLastActivity = (a: ReleaseBundleRecord, b: ReleaseBundleRecord) =>
  (Date.parse(lastActivity(b) ?? "") || 0) - (Date.parse(lastActivity(a) ?? "") || 0) ||
  b.release_bundle_version.localeCompare(a.release_bundle_version, undefined, { numeric: true });

/** Partial, case-insensitive search on version, tag and stage. */
export const matchesVersion = (v: ReleaseBundleRecord, q: string) => {
  const n = q.trim().toLowerCase();
  return [v.release_bundle_version, v.tag, v.current_stage].some((s) => (s ?? "").toLowerCase().includes(n));
};

/** Path of a bundle page, or of one of its versions (task 8.3). */
export const bundlePath = (name: string, version?: string) =>
  `/release-bundles/${encodeURIComponent(name)}${version === undefined ? "" : `/${encodeURIComponent(version)}`}`;

export type CreateSource = "builds" | "release_bundles" | "artifacts";
export const CREATE_SOURCES: CreateSource[] = ["builds", "release_bundles", "artifacts"];

/** The create wizard (task 8.2) for a source, optionally a new version of `bundle`. */
export function createPath(source: CreateSource | undefined, bundle?: string): string {
  const p = new URLSearchParams();
  if (source) p.set("source", source);
  if (bundle) p.set("name", bundle);
  const qs = p.toString();
  return `/release-bundles/new${qs ? `?${qs}` : ""}`;
}
