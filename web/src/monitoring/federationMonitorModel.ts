/**
 * Federation monitoring (task 3.6): status filters, ordering and the lag bars
 * of the dashboard. Server states are folded with {@link mirrorState}.
 */
import type { FederationPriority, FederationRepoState } from "../api/types";
import { mirrorState, type MirrorState } from "../repositories/federationModel";

export const STATE_FILTERS = ["healthy", "lagging", "failing", "paused"] as const;
export type StateFilter = (typeof STATE_FILTERS)[number];

export const isStateFilter = (v: string | null | undefined): v is StateFilter => STATE_FILTERS.includes(v as StateFilter);

/** Worst first: failing, lagging, unknown, paused, healthy; then by key. */
const RANK: Record<MirrorState, number> = { failing: 0, lagging: 1, unknown: 2, paused: 3, healthy: 4 };

export function sortStates(rows: FederationRepoState[]): FederationRepoState[] {
  return [...rows].sort((a, b) => RANK[mirrorState(a.status)] - RANK[mirrorState(b.status)] || a.repoKey.localeCompare(b.repoKey));
}

/** Rows whose key contains `q` (case-insensitive) and whose folded state is `status`. */
export function filterStates(rows: FederationRepoState[], q: string, status: StateFilter | undefined): FederationRepoState[] {
  const needle = q.trim().toLowerCase();
  return rows.filter((r) => (!needle || r.repoKey.toLowerCase().includes(needle)) && (!status || mirrorState(r.status) === status));
}

export const isHighPriority = (p: string | undefined) => (p ?? "").toUpperCase() === "HIGH";
export const nextPriority = (p: string | undefined): FederationPriority => (isHighPriority(p) ? "STANDARD" : "HIGH");

/** A lag as a share of the largest one, 0..100, at least 2 so a bar stays visible. */
export function lagShare(lagMs: number, maxMs: number): number {
  if (!(maxMs > 0) || !(lagMs > 0)) return 0;
  return Math.max(2, Math.min(100, Math.round((lagMs / maxMs) * 100)));
}

/** Bar tone of a lag: over an hour critical, over a minute warning. */
export function lagTone(lagMs: number): "success" | "warning" | "critical" {
  if (lagMs >= 3_600_000) return "critical";
  if (lagMs >= 60_000) return "warning";
  return "success";
}
