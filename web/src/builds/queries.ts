/** react-query options of the build pages (task 7.1). Invalidate `buildKeys.all` after a change. */
import { queryOptions } from "@tanstack/react-query";
import { artifactory } from "../api";
import { builds } from "../api/builds";
import { buildRows } from "./model";

export const buildKeys = {
  all: ["builds"] as const,
  list: (project: string | undefined, projects: string[]) => ["builds", "list", project ?? null, projects] as const,
  runs: (name: string, project?: string) => ["builds", "runs", project ?? null, name] as const,
  run: (name: string, number: string, project?: string) => ["builds", "run", project ?? null, name, number] as const,
};

/**
 * The builds of the header project, or with All projects those of the
 * default build-info repository plus each known project's.
 */
export const buildList = (project: string | undefined, projects: string[]) =>
  queryOptions({
    queryKey: buildKeys.list(project, projects),
    queryFn: async ({ signal }) => {
      if (project) return buildRows([], [[project, await builds.list(project, signal)]]);
      const [own, ...each] = await Promise.all([builds.list(undefined, signal), ...projects.map((p) => builds.list(p, signal))]);
      return buildRows(
        own,
        projects.map((p, i) => [p, each[i]] as [string, typeof own]),
      );
    },
  });

export const recentBuilds = (project: string | undefined, limit: number) =>
  queryOptions({
    queryKey: [...buildKeys.list(project, []), "recent", limit],
    queryFn: async ({ signal }) => {
      const list = await builds.list(project, signal, limit);
      return project ? buildRows([], [[project, list]]) : buildRows(list);
    },
    staleTime: 30_000,
  });

export const buildRuns = (name: string, project?: string) =>
  queryOptions({ queryKey: buildKeys.runs(name, project), queryFn: ({ signal }) => builds.runs(name, project, signal) });

export const buildRun = (name: string, number: string, project?: string) =>
  queryOptions({ queryKey: buildKeys.run(name, number, project), queryFn: ({ signal }) => builds.run(name, number, project, signal) });

/** What changed from run `other` to run `number` (task 7.2). */
export const buildDiff = (name: string, number: string, other: string, project?: string) =>
  queryOptions({
    queryKey: ["builds", "diff", project ?? null, name, number, other] as const,
    queryFn: ({ signal }) => builds.diff(name, number, other, project, signal),
  });

/** Where the run's published files are stored (`POST /artifactory/api/search/buildArtifacts`). */
export const buildFiles = (name: string, number: string) =>
  queryOptions({
    queryKey: ["builds", "files", name, number] as const,
    queryFn: ({ signal }) => artifactory.searchBuildArtifacts({ buildName: name, buildNumber: number }, signal).then((r) => r.map((x) => x.downloadUri)),
  });
