/** Pure helpers of the repository import and export page (task 3.9). */
import type { ActivityStatus } from "@indentia/ui/ops/data";
import type { RepositorySummary, SystemTask } from "../api";

export type PathProblem = "required" | "absolute" | "parent";

/**
 * A folder on the server must be absolute (`/data/export`, `C:\export` or a
 * `\\share\path`) and may not climb out with `..`.
 */
export function serverPathProblem(raw: string): PathProblem | undefined {
  const p = raw.trim();
  if (!p) return "required";
  if (!/^(\/|[A-Za-z]:[\\/]|\\\\)/.test(p)) return "absolute";
  if (p.split(/[\\/]/).includes("..")) return "parent";
  return undefined;
}

/** Where an export of `repo` lands: `<folder>/<repo>`, with the folder's own separator. */
export function exportTarget(folder: string, repo: string): string {
  const f = folder.trim();
  const sep = /^[A-Za-z]:\\|^\\\\/.test(f) ? "\\" : "/";
  const base = f.replace(/[\\/]+$/, "");
  return `${base}${sep}${repo}`;
}

/** Repositories that hold their own content and so can be exported to or imported into. */
export function transferRepositories(repos: RepositorySummary[]): RepositorySummary[] {
  return repos.filter((r) => ["LOCAL", "FEDERATED"].includes(r.type.toUpperCase())).sort((a, b) => a.key.localeCompare(b.key));
}

/** Imports and exports among the server's background tasks. */
export const isTransferTask = (t: SystemTask) => /import|export/i.test(`${t.type} ${t.description ?? ""}`);

export type TaskState = "running" | "queued" | "finished" | "failed" | "canceled";

export function taskState(state: string): TaskState {
  const s = state.toLowerCase();
  if (s === "running" || s === "started") return "running";
  if (s === "scheduled" || s === "queued" || s === "paused" || s === "pending") return "queued";
  if (s === "failed" || s === "error") return "failed";
  if (s === "canceled" || s === "cancelled") return "canceled";
  return "finished";
}

export const FEED_STATUS: Record<TaskState, ActivityStatus> = {
  running: "running",
  queued: "queued",
  finished: "done",
  failed: "error",
  canceled: "error",
};

/** Running first, then queued, then the rest; newest start first within each. */
export function sortTasks(tasks: SystemTask[]): SystemTask[] {
  const rank: Record<TaskState, number> = { running: 0, queued: 1, failed: 2, canceled: 3, finished: 4 };
  return [...tasks].sort(
    (a, b) => rank[taskState(a.state)] - rank[taskState(b.state)] || (b.started ?? "").localeCompare(a.started ?? "") || a.id.localeCompare(b.id),
  );
}

/** Keep polling the tasks list while a transfer is running or queued. */
export const transferActive = (tasks: SystemTask[] | undefined) =>
  (tasks ?? []).some((t) => isTransferTask(t) && ["running", "queued"].includes(taskState(t.state)));
