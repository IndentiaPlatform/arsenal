/**
 * Create release bundle version wizard (task 8.2): checks of the details,
 * the picked builds, bundle versions or artifacts, and the request body.
 */
import type { BuildInfo, ReleaseBundleCreateRequest } from "../api/types";
import type { CreateSource } from "./model";

/** Where the contents come from: the three sources of the menu, artifacts split into a path list or an AQL query. */
export type ArtifactMode = "paths" | "aql";

export const NAME_MAX = 128;
export const VERSION_MAX = 32;
const NAME_RE = /^[A-Za-z0-9][A-Za-z0-9._:-]*$/;

export type NameProblem = "required" | "chars" | "length";

/** Format problem of a bundle name or version, if any. */
export function nameProblem(value: string, max: number): NameProblem | undefined {
  const v = value.trim();
  if (!v) return "required";
  if (v.length > max) return "length";
  if (!NAME_RE.test(v)) return "chars";
  return undefined;
}

export const isCreateSource = (s: string | null | undefined): s is CreateSource =>
  s === "builds" || s === "release_bundles" || s === "artifacts";

/** A picked build run. */
export type PickedRun = { name: string; number: string };
export const runId = (r: PickedRun) => `${r.name}\u0000${r.number}`;

/** A picked version of another release bundle. */
export type PickedVersion = { name: string; version: string; repository?: string };
export const versionId = (v: PickedVersion) => `${v.name}\u0000${v.version}`;

/** The runs a link from the builds pages names (`?build=&numbers=1,2`). */
export function runsFromQuery(build: string | null, numbers: string | null): PickedRun[] {
  const name = (build ?? "").trim();
  if (!name) return [];
  const list = [...new Set((numbers ?? "").split(",").map((n) => n.trim()).filter(Boolean))];
  return list.map((number) => ({ name, number }));
}

/** Adds or removes `items` from a picked list, keeping the order of first pick. */
export function toggled<T>(list: T[], items: T[], on: boolean, id: (t: T) => string): T[] {
  const ids = new Set(items.map(id));
  if (!on) return list.filter((t) => !ids.has(id(t)));
  const have = new Set(list.map(id));
  return [...list, ...items.filter((t) => !have.has(id(t)))];
}

/**
 * One artifact path per line, `repo/path/to/file`. Blank lines are skipped;
 * a line without a repository and a file part, or with a wildcard, is
 * returned as invalid (wildcards belong in an AQL query).
 */
export function parsePaths(text: string): { paths: string[]; invalid: string[] } {
  const lines = [...new Set(text.split(/\r?\n/).map((l) => l.trim().replace(/^\/+/, "")).filter(Boolean))];
  const invalid = lines.filter((l) => !/^[^/\s*?]+\/[^*?]*[^/*?]$/.test(l));
  return { paths: lines.filter((l) => !invalid.includes(l)), invalid };
}

/** A query of AQL items: `items.find(...)` with anything after it. */
export const isItemsQuery = (q: string) => /^items\.find\s*\(/.test(q.trim());

export type Draft = {
  name: string;
  version: string;
  source: CreateSource;
  runs: PickedRun[];
  includeDependencies: boolean;
  versions: PickedVersion[];
  artifactMode: ArtifactMode;
  paths: string;
  aql: string;
};

/** Whether the selection step has something to create from. */
export function selectionReady(d: Draft): boolean {
  if (d.source === "builds") return d.runs.length > 0;
  if (d.source === "release_bundles") return d.versions.length > 0;
  if (d.artifactMode === "aql") return isItemsQuery(d.aql);
  const { paths, invalid } = parsePaths(d.paths);
  return paths.length > 0 && invalid.length === 0;
}

/** The `POST /lifecycle/api/v2/release_bundle` body of a draft. */
export function createBody(d: Draft, project?: string): ReleaseBundleCreateRequest {
  const base = { release_bundle_name: d.name.trim(), release_bundle_version: d.version.trim() };
  if (d.source === "builds") {
    return {
      ...base,
      source_type: "builds",
      source: {
        builds: d.runs.map((r) => ({
          build_name: r.name,
          build_number: r.number,
          include_dependencies: d.includeDependencies,
          ...(project ? { build_repository: `${project}-build-info` } : {}),
        })),
      },
    };
  }
  if (d.source === "release_bundles") {
    return {
      ...base,
      source_type: "release_bundles",
      source: {
        release_bundles: d.versions.map((v) => ({
          release_bundle_name: v.name,
          release_bundle_version: v.version,
          ...(project ? { project_key: project } : {}),
          ...(v.repository ? { repository_key: v.repository } : {}),
        })),
      },
    };
  }
  if (d.artifactMode === "aql") return { ...base, source_type: "aql", source: { aql: d.aql.trim() } };
  return { ...base, source_type: "artifacts", source: { artifacts: parsePaths(d.paths).paths.map((path) => ({ path })) } };
}

/** Modules of a run with the files a release bundle takes from it (dependencies only when asked for). */
export function runModules(info: Pick<BuildInfo, "modules"> | undefined, includeDependencies: boolean) {
  return (info?.modules ?? []).map((m, i) => ({
    id: m.id || `module-${i + 1}`,
    artifacts: (m.artifacts ?? []).map((a) => a.name || a.id || a.path || "").filter(Boolean),
    dependencies: includeDependencies ? (m.dependencies ?? []).map((d) => d.id || d.name || "").filter(Boolean) : [],
  }));
}
