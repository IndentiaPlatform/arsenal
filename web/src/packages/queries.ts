/** react-query options of the packages view. */
import { keepPreviousData, queryOptions } from "@tanstack/react-query";
import { ApiError, artifactory, type PackageIndexQuery } from "../api";
import { sameArtifact } from "../artifacts/details/model";
import { gaOf, isMavenLike, type PackageFile, type PackageSummary, type VersionBuild } from "./model";

/** One page of the server's package index; the previous page stays shown while the next loads. */
export const packageIndex = (q: PackageIndexQuery) =>
  queryOptions({
    queryKey: ["packages", "index", q] as const,
    queryFn: ({ signal }) => artifactory.packageIndex(q, signal),
    placeholderData: keepPreviousData,
    staleTime: 30_000,
  });

export const isNotFound = (e: unknown) => e instanceof ApiError && e.status === 404;

/** One package with its versions and files (`repos`: the project scope). */
export const packageDetail = (type: string, name: string, repos: string[] | undefined) =>
  queryOptions({
    queryKey: ["packages", "detail", type, name, repos ?? null] as const,
    queryFn: async ({ signal }): Promise<PackageSummary> => (await artifactory.packageDetail({ type, name, repos }, signal)).package,
    retry: (failures, e) => !isNotFound(e) && failures < 2,
    staleTime: 30_000,
  });

/** GAVC versions and latest version of a Maven-style package, as the server indexes them. */
export const mavenVersions = (type: string, name: string, repos: string[]) =>
  queryOptions({
    queryKey: ["packages", "gavc", type, name, repos] as const,
    queryFn: async ({ signal }) => {
      const ga = gaOf(name)!;
      const q = { ...ga, repos: repos.join(",") };
      const [versions, latest] = await Promise.all([
        artifactory.searchVersions(q, signal),
        artifactory.latestVersion(q, signal),
      ]);
      return { versions, latest };
    },
    enabled: isMavenLike(type) && gaOf(name) !== undefined && repos.length > 0,
    retry: false,
    staleTime: 30_000,
  });

/** Text of a stored file (readme, SKILL.md). */
export const fileText = (repo: string, path: string) =>
  queryOptions({
    queryKey: ["storage", repo, path, "text"] as const,
    queryFn: ({ signal }) => artifactory.fileText(repo, path, signal),
    staleTime: 60_000,
  });

export type ConfirmedBuild = VersionBuild & { confirmed: number };

/** How many of the version's files each build run's artifacts include (`POST /api/search/buildArtifacts`). */
export const confirmBuilds = (runs: VersionBuild[], files: PackageFile[]) =>
  queryOptions({
    queryKey: ["packages", "builds", runs.map((r) => `${r.name}#${r.number}`), files.map((f) => `${f.repo}/${f.path}`)] as const,
    queryFn: ({ signal }): Promise<ConfirmedBuild[]> =>
      Promise.all(
        runs.map(async (run) => {
          const repos = [...new Set(files.map((f) => f.repo))];
          const found = await artifactory.searchBuildArtifacts({ buildName: run.name, buildNumber: run.number, repos }, signal);
          const confirmed = files.filter((f) => found.some((a) => sameArtifact(a.downloadUri, f.repo, f.path))).length;
          return { ...run, confirmed };
        }),
      ),
    enabled: runs.length > 0,
  });
