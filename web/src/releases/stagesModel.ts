/** Stages board and promotion (task 8.4): the lifecycle's stages, the board's columns and the promotion form checks. */
import type { LifecycleAnswer, LifecycleStageRef, PromotionRecord, ReleaseBundleRecord } from "../api/types";

const stageName = (s: LifecycleStageRef): string => (typeof s === "string" ? s : (s?.name ?? "")).trim();

/** The promotable stages in lifecycle order (the `promote` category; older answers: `promote_stages` + `release_stage`), without blanks or repeats. */
export function lifecycleStages(answer: LifecycleAnswer | undefined): string[] {
  if (!answer) return [];
  let refs: LifecycleStageRef[];
  if (Array.isArray(answer.categories)) {
    refs = answer.categories.filter((c) => (c?.category ?? "promote").toLowerCase() === "promote").flatMap((c) => c?.stages ?? []);
  } else {
    refs = [...(answer.promote_stages ?? []), ...(answer.release_stage ? [answer.release_stage] : [])];
  }
  const names: string[] = [];
  for (const r of refs) {
    const n = stageName(r);
    if (n && !names.includes(n)) names.push(n);
  }
  return names;
}

export const UNASSIGNED = "\u0000unassigned";

export type BoardColumn = {
  /** Stage name, or `UNASSIGNED` for versions never promoted (or rolled back out of every stage). */
  id: string;
  /** A stage a version is in that the lifecycle no longer has. */
  outside: boolean;
  versions: ReleaseBundleRecord[];
};

/** Unassigned first, then one column per lifecycle stage, then stages versions are in that the lifecycle lacks. */
export function boardColumns(versions: ReleaseBundleRecord[], stages: string[]): BoardColumn[] {
  const columns: BoardColumn[] = [{ id: UNASSIGNED, outside: false, versions: [] }, ...stages.map((id) => ({ id, outside: false, versions: [] as ReleaseBundleRecord[] }))];
  const byId = new Map(columns.map((c) => [c.id, c]));
  for (const v of versions) {
    const id = v.current_stage?.trim() || UNASSIGNED;
    let column = byId.get(id);
    if (!column) {
      column = { id, outside: true, versions: [] };
      columns.push(column);
      byId.set(id, column);
    }
    column.versions.push(v);
  }
  return columns;
}

const timeOf = (p: PromotionRecord) => p.created_millis ?? (Date.parse(p.created ?? "") || 0);

/** The latest promotion (not rollback) of each version, by version. */
export function latestPromotions(records: PromotionRecord[]): Map<string, PromotionRecord> {
  const map = new Map<string, PromotionRecord>();
  for (const p of records) {
    const v = p.release_bundle_version;
    if (!v || (p.type ?? "PROMOTION").toUpperCase() !== "PROMOTION") continue;
    const seen = map.get(v);
    if (!seen || timeOf(p) >= timeOf(seen)) map.set(v, p);
  }
  return map;
}

/** The stage after `current` in the lifecycle (the first one when the version is unassigned or outside it). */
export function nextStage(stages: string[], current?: string): string | undefined {
  const i = current ? stages.indexOf(current) : -1;
  return stages[i + 1] ?? undefined;
}

export const canPromote = (v: Pick<ReleaseBundleRecord, "status">) => (v.status ?? "COMPLETED").toUpperCase() === "COMPLETED";

export type PromotionDraft = {
  stage: string;
  signingKey: string;
  operation: "copy" | "move";
  include: string[];
  exclude: string[];
  overwrite: boolean;
};

export type PromotionProblem = { stage?: "required" | "current"; signingKey?: "spaces"; overlap?: string[] };

/** What keeps the promotion from being sent. */
export function promotionProblems(d: PromotionDraft, current?: string): PromotionProblem {
  const p: PromotionProblem = {};
  if (!d.stage) p.stage = "required";
  else if (d.stage === current) p.stage = "current";
  if (/\s/.test(d.signingKey.trim())) p.signingKey = "spaces";
  const overlap = d.include.filter((k) => d.exclude.includes(k));
  if (overlap.length) p.overlap = overlap;
  return p;
}
export const hasProblem = (p: PromotionProblem) => !!(p.stage || p.signingKey || p.overlap);

const DONE = new Set(["COMPLETED", "FAILED", "REJECTED", "ROLLED_BACK"]);
/** A promotion still running (status unknown counts as running until the server says otherwise). */
export const promotionRunning = (status?: string) => !DONE.has((status ?? "PROCESSING").toUpperCase());
export const promotionFailed = (status?: string) => ["FAILED", "REJECTED"].includes((status ?? "").toUpperCase());
