/** Stages and lifecycle administration (task 8.6): stage rows, name checks and the lifecycle editor's moves. */
import type { LifecycleAnswer, Stage } from "../api/types";
import { lifecycleStages } from "../releases/stagesModel";

/** The release stage: always last in every lifecycle, reserved, never moved or detached. */
export const RELEASE_STAGE = "PROD";

export type StageScope = "global" | "project";
export type StageRow = {
  name: string;
  scope: StageScope;
  project?: string;
  category: "promote" | "code";
  repositories: string[];
  environment?: string;
  /** In the lifecycle shown on the page (the current scope's). */
  attached: boolean;
  reserved: boolean;
};

export const releaseStageOf = (answer: LifecycleAnswer | undefined) => answer?.release_stage?.trim() || RELEASE_STAGE;
const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** The promote stages of a lifecycle in order, without the release stage. */
export function promoteStages(answer: LifecycleAnswer | undefined): string[] {
  const release = releaseStageOf(answer);
  return lifecycleStages(answer).filter((n) => !same(n, release));
}

/** Rows for the stages table: promote stages first, then by name; `attached` from the lifecycle's stages. */
export function stageRows(list: Stage[], attached: string[]): StageRow[] {
  const seen = new Set<string>();
  const rows: StageRow[] = [];
  for (const s of list) {
    const name = s.name.trim();
    if (seen.has(name)) continue;
    seen.add(name);
    const scope: StageScope = s.scope === "project" || (!s.scope && !!s.project_key) ? "project" : "global";
    const category = (s.category ?? "promote").toLowerCase() === "code" ? "code" : "promote";
    rows.push({
      name,
      scope,
      project: scope === "project" ? s.project_key : undefined,
      category,
      repositories: Array.isArray(s.repositories) ? s.repositories.filter((r) => typeof r === "string" && r !== "") : [],
      environment: typeof s.environment === "string" && s.environment ? s.environment : category === "promote" ? name : undefined,
      attached: attached.some((a) => same(a, name)),
      reserved: same(name, RELEASE_STAGE),
    });
  }
  const rank = (r: StageRow) => (r.category === "promote" ? 0 : 1);
  return rows.sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
}

export type StageProblem = "required" | "invalid" | "prefix" | "reserved" | "taken";

/** A new stage name: a letter first, letters, digits, `-` and `_`, at most 32; a project's stages start with `<project>-`. */
export function stageProblem(raw: string, existing: string[], project?: string): StageProblem | undefined {
  const name = raw.trim();
  if (!name) return "required";
  if (!/^[A-Za-z][A-Za-z0-9_-]{0,31}$/.test(name)) return "invalid";
  if (project && (!name.startsWith(`${project}-`) || name.length === project.length + 1)) return "prefix";
  if (same(name, RELEASE_STAGE)) return "reserved";
  if (existing.some((e) => same(e, name))) return "taken";
  return undefined;
}

/** The stage at `index` moved one place up (`-1`) or down (`1`); unchanged at the ends. */
export function moveStage(order: string[], index: number, by: -1 | 1): string[] {
  const to = index + by;
  if (index < 0 || index >= order.length || to < 0 || to >= order.length) return order;
  const next = [...order];
  [next[index], next[to]] = [next[to], next[index]];
  return next;
}

/** Promote stages of the scope that are not in the lifecycle yet (the release stage is always in it). */
export function attachable(rows: StageRow[], order: string[]): string[] {
  return rows.filter((r) => r.category === "promote" && !r.reserved && !order.some((o) => same(o, r.name))).map((r) => r.name);
}

export const sameOrder = (a: string[], b: string[]) => a.length === b.length && a.every((n, i) => n === b[i]);

/** Repository keys typed into the stage form: trimmed, no blanks or repeats. */
export const repositoryKeys = (keys: string[]) => [...new Set(keys.map((k) => k.trim()).filter(Boolean))];
