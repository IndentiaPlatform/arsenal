/** react-query options of the packages view. */
import { queryOptions } from "@tanstack/react-query";
import { artifactory, type RepositorySummary } from "../api";
import { sameArtifact } from "../artifacts/details/model";
import { aqlRepos, gaOf, isMavenLike, groupPackages, packagesAql, type PackageFile, type VersionBuild } from "./model";

/** Every package of the given (already project-scoped) repositories. */
export const packages = (repos: RepositorySummary[] | undefined, project: string | undefined) =>
  queryOptions({
    queryKey: ["packages", project ?? null, repos?.map((r) => r.key) ?? null] as const,
    queryFn: async ({ signal }) => {
      const keys = aqlRepos(repos ?? []).map((r) => r.aqlKey);
      if (keys.length === 0) return [];
      const res = await artifactory.aql(packagesAql(keys), signal);
      return groupPackages(res.results, repos ?? []);
    },
    enabled: repos !== undefined,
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
