/** Environments (task 6.4): reading the lists, the name checks and the rows of the page. */
import type { EnvironmentEntry, EnvironmentListAnswer } from "../api/types";

function nameOf(e: EnvironmentEntry): string {
  if (typeof e === "string") return e.trim();
  if (!e || typeof e !== "object") return "";
  return (e.name ?? e.environment_name ?? e.environmentName ?? "").trim();
}

/** Names of a list answer (bare or wrapped, strings or objects), in the server's order, without blanks or repeats. */
export function environmentNames(answer: EnvironmentListAnswer | undefined): string[] {
  const list = Array.isArray(answer) ? answer : (answer?.environments ?? []);
  const names: string[] = [];
  for (const e of Array.isArray(list) ? list : []) {
    const n = nameOf(e);
    if (n && !names.includes(n)) names.push(n);
  }
  return names;
}

/** A project's own environments: some servers also list the global ones there, which are shown apart. */
export function ownEnvironments(project: string[], global: string[]): string[] {
  const shared = new Set(global.map((g) => g.toLowerCase()));
  return project.filter((n) => !shared.has(n.toLowerCase()));
}

/** Starts with a letter; letters, digits, `-` and `_`; at most 32 characters. */
export const ENVIRONMENT_NAME = /^[A-Za-z][A-Za-z0-9_-]{0,31}$/;
export type EnvironmentProblem = "required" | "invalid" | "taken" | "unchanged";

/** Checks a new name against every environment already listed (case-insensitive); `current` is the one being renamed. */
export function environmentProblem(name: string, existing: string[], current?: string): EnvironmentProblem | undefined {
  const n = name.trim();
  if (!n) return "required";
  if (current !== undefined && n === current) return "unchanged";
  if (!ENVIRONMENT_NAME.test(n)) return "invalid";
  if (existing.some((e) => e !== current && e.toLowerCase() === n.toLowerCase())) return "taken";
  return undefined;
}

/** Project environment names are prefixed with the project key, so a new one starts with it. */
export const projectPrefix = (project: string) => `${project}-`;

export type EnvironmentScope = "global" | "project";
export type EnvironmentRow = { name: string; scope: EnvironmentScope; position: number };

export const rowsOf = (names: string[], scope: EnvironmentScope): EnvironmentRow[] => names.map((name, i) => ({ name, scope, position: i + 1 }));

/** Partial, case-insensitive name search. */
export const matchesEnvironment = (row: Pick<EnvironmentRow, "name">, q: string) => row.name.toLowerCase().includes(q.trim().toLowerCase());
