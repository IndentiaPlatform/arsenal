/** Export and import of release bundle versions (task 8.5): path mappings, export state and timeline events. */
import type { ExportPathMapping, ReleaseBundleExportRequest, ReleaseBundleExportStatus } from "../api/types";
import type { TimelineEvent } from "./versionModel";

export type MappingRow = ExportPathMapping & { id: number };
export type MappingProblem = "inputRequired" | "outputRequired" | "inputInvalid" | "duplicate";

/** Ready-made mappings the user then edits: move to another repository, add a folder in front, keep only the file name. */
export const MAPPING_TEMPLATES = {
  repository: { input: "^source-repo/(.*)$", output: "target-repo/$1" },
  prefix: { input: "^([^/]+)/(.*)$", output: "$1/prefix/$2" },
  flatten: { input: "^([^/]+)/(?:.*/)?([^/]+)$", output: "$1/$2" },
} as const satisfies Record<string, ExportPathMapping>;
export type MappingTemplate = keyof typeof MAPPING_TEMPLATES;
export const TEMPLATE_NAMES = Object.keys(MAPPING_TEMPLATES) as MappingTemplate[];

const blank = (r: ExportPathMapping) => !r.input.trim() && !r.output.trim();

function validRegExp(source: string) {
  try {
    new RegExp(source);
    return true;
  } catch {
    return false;
  }
}

/** What is wrong with each row (by id); fully blank rows are ignored. */
export function mappingProblems(rows: MappingRow[]): Map<number, MappingProblem> {
  const problems = new Map<number, MappingProblem>();
  const seen = new Set<string>();
  for (const r of rows) {
    if (blank(r)) continue;
    const input = r.input.trim();
    if (!input) problems.set(r.id, "inputRequired");
    else if (!validRegExp(input)) problems.set(r.id, "inputInvalid");
    else if (!r.output.trim()) problems.set(r.id, "outputRequired");
    else if (seen.has(input)) problems.set(r.id, "duplicate");
    else seen.add(input);
  }
  return problems;
}

/** The export request: the non-blank mappings, or none. */
export function exportRequest(rows: MappingRow[]): ReleaseBundleExportRequest {
  const mappings = rows.filter((r) => !blank(r)).map((r) => ({ input: r.input.trim(), output: r.output.trim() }));
  return mappings.length ? { modifications: { mappings } } : {};
}

/** Where an export stands: never exported (or archive deleted), running, done with an archive, or failed. */
export type ExportPhase = "none" | "running" | "done" | "failed";

export function exportPhase(status: ReleaseBundleExportStatus | undefined): ExportPhase {
  switch ((status?.status ?? "").toUpperCase()) {
    case "IN_PROGRESS":
    case "PROCESSING":
    case "STARTED":
    case "PENDING":
      return "running";
    case "COMPLETED":
      return "done";
    case "FAILED":
      return "failed";
    default:
      return "none";
  }
}

/** The archive's address, absolute (for Copy link); `origin` is the page's. */
export function archiveUrl(status: ReleaseBundleExportStatus | undefined, origin: string): string | undefined {
  const raw = status?.download_url || status?.relative_url;
  if (!raw) return undefined;
  try {
    return new URL(raw, origin.endsWith("/") ? origin : `${origin}/`).href;
  } catch {
    return undefined;
  }
}

export const exportMessages = (status: ReleaseBundleExportStatus | undefined) =>
  (status?.messages ?? []).map((m) => m?.text || m?.message || "").filter(Boolean);

/** An archive deleted on this page: the export it came from and when it was deleted. */
export type DeletedExport = { exported?: string; by?: string; at: string };

/**
 * Export events of the timeline: the current export (running, done or failed)
 * and, after Delete archive, that export (marked deleted) plus the deletion.
 */
export function exportEvents(status: ReleaseBundleExportStatus | undefined, deleted: DeletedExport | undefined): TimelineEvent[] {
  const base = { evaluations: [], messages: [] } satisfies Pick<TimelineEvent, "evaluations" | "messages">;
  const events: TimelineEvent[] = [];
  if (deleted) {
    events.push({ ...base, id: "export-deleted-from", kind: "exported", time: deleted.exported, by: deleted.by, status: "COMPLETED", archiveDeleted: true });
    events.push({ ...base, id: "export-deleted", kind: "exportDeleted", time: deleted.at });
  }
  const phase = exportPhase(status);
  if (phase !== "none") {
    events.push({ ...base, id: "export", kind: "exported", time: status?.exported, by: status?.exported_by, status: phase === "running" ? "PROCESSING" : status?.status?.toUpperCase(), messages: exportMessages(status) });
  }
  return events;
}

/** An import archive must be a zip. */
export const isZip = (file: { name: string; type?: string }) => /\.zip$/i.test(file.name) || file.type === "application/zip";
