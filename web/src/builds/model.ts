/** Builds (task 7.1): reading the build lists, the rows of the pages and the checks of the dialogs. */
import type { BuildInfo, BuildStatus, BuildSummary } from "../api/types";

/** `/<name>` or `/<number>` of a list answer, decoded. */
export function lastSegment(uri: string | undefined): string {
  const seg = (uri ?? "").replace(/\/+$/, "").split("/").pop() ?? "";
  try {
    return decodeURIComponent(seg);
  } catch {
    return seg;
  }
}

export type BuildRow = { name: string; project?: string; lastStarted?: string };

const rowsOf = (list: BuildSummary[], project?: string): BuildRow[] =>
  list.map((b) => ({ name: lastSegment(b.uri), project, lastStarted: b.lastStarted })).filter((r) => r.name);

/**
 * One row per build. `own` is the default build-info repository's list (no
 * project); `perProject` the lists of each project. A name a project lists is
 * that project's build, also when a server repeats it in the default list.
 */
export function buildRows(own: BuildSummary[], perProject: [string, BuildSummary[]][] = []): BuildRow[] {
  const rows = perProject.flatMap(([key, list]) => rowsOf(list, key));
  const inProject = new Set(rows.map((r) => r.name));
  const seen = new Set<string>();
  return [...rows, ...rowsOf(own).filter((r) => !inProject.has(r.name))].filter((r) => {
    const id = `${r.project ?? ""}\u0000${r.name}`;
    if (seen.has(id)) return false;
    seen.add(id);
    return true;
  });
}

/** Partial, case-insensitive name search. */
export const matchesBuild = (row: Pick<BuildRow, "name">, q: string) => row.name.toLowerCase().includes(q.trim().toLowerCase());

/** Newest first by start time (unknown times last), then by name. */
export const byLastStarted = (a: BuildRow, b: BuildRow) =>
  (Date.parse(b.lastStarted ?? "") || 0) - (Date.parse(a.lastStarted ?? "") || 0) || a.name.localeCompare(b.name);

export type RunRow = { number: string; started?: string };

/** Runs of a run list, in the server's order (newest first). */
export const runRows = (list: { uri: string; started?: string }[]): RunRow[] =>
  list.map((r) => ({ number: lastSegment(r.uri), started: r.started })).filter((r) => r.number);

/** The latest promotion status of a run, if it was promoted. */
export function latestStatus(info: Pick<BuildInfo, "statuses"> | undefined): BuildStatus | undefined {
  const list = (info?.statuses ?? []).filter((s) => s?.status);
  return [...list].sort((a, b) => (Date.parse(b.timestamp ?? "") || 0) - (Date.parse(a.timestamp ?? "") || 0))[0];
}

/** The CI server of a run: agent name and version, and the run's link when it is a web address. */
export function ciServer(info: Pick<BuildInfo, "agent" | "url"> | undefined): { name?: string; url?: string } {
  const agent = info?.agent?.name ? [info.agent.name, info.agent.version].filter(Boolean).join(" ") : undefined;
  const url = info?.url && /^https?:\/\//i.test(info.url) ? info.url : undefined;
  return { name: agent, url };
}

export type BuildInfoProblem = "json" | "name" | "number" | "started";
export type ParsedBuildInfo = { name: string; number: string; text: string };

/** Checks a build-info file before it is published: JSON with `name`, `number` (text) and `started` (REQ-CLI-033). */
export function parseBuildInfo(text: string): { info: ParsedBuildInfo } | { problem: BuildInfoProblem } {
  let doc: unknown;
  try {
    doc = JSON.parse(text);
  } catch {
    return { problem: "json" };
  }
  if (!doc || typeof doc !== "object" || Array.isArray(doc)) return { problem: "json" };
  const d = doc as Record<string, unknown>;
  if (typeof d.name !== "string" || !d.name.trim()) return { problem: "name" };
  if (typeof d.number !== "string" || !d.number.trim()) return { problem: "number" };
  if (typeof d.started !== "string" || Number.isNaN(Date.parse(d.started))) return { problem: "started" };
  return { info: { name: d.name, number: d.number, text } };
}

export type RenameProblem = "required" | "unchanged" | "invalid" | "taken";

/** A new build name: not blank, no `/`, not the current or another listed build's name. */
export function renameProblem(to: string, current: string, existing: string[]): RenameProblem | undefined {
  const n = to.trim();
  if (!n) return "required";
  if (n === current) return "unchanged";
  if (n.includes("/")) return "invalid";
  if (existing.some((e) => e !== current && e === n)) return "taken";
  return undefined;
}

/** The number of runs to keep: a whole number of at least 1. */
export function keepProblem(count: string): "required" | "invalid" | undefined {
  const n = count.trim();
  if (!n) return "required";
  return /^[1-9]\d*$/.test(n) ? undefined : "invalid";
}

/** Path of a build page, or of one of its runs. */
export const buildPath = (name: string, number?: string) =>
  `/builds/${encodeURIComponent(name)}${number === undefined ? "" : `/${encodeURIComponent(number)}`}`;
