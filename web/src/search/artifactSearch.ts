/**
 * Artifact result page (task 4.1): how a query becomes a name or pattern
 * search, which repositories it covers (repository filter, header project)
 * and how the hits become table rows.
 */
import { artifactory } from "../api/artifactory";
import type { ArtifactSearchInfo } from "../api/types";
import { storageUriToItem } from "./model";

export const PAGE_SIZE = 25;

/** A query is a name (wildcards allowed) or a `repo:path` pattern. */
export type ArtifactQuery = { kind: "name"; name: string } | { kind: "pattern"; repo: string; path: string };

export function parseArtifactQuery(q: string): ArtifactQuery {
  const query = q.trim();
  const m = /^([^\s:/]+):(\S.*)$/.exec(query);
  if (m) return { kind: "pattern", repo: m[1], path: m[2].replace(/^\/+/, "") };
  const name = query.includes("*") || query.includes("?") ? query : `*${query}*`;
  return { kind: "name", name };
}

export type ArtifactRow = {
  id: string;
  repo: string;
  path: string;
  name: string;
  /** Folder part of the path ("" at the repository root). */
  folder: string;
  size?: number;
  modified?: string;
  /** What an advanced search matched (archive entry, checksums, last download). */
  detail?: string;
};

function row(repo: string, path: string, info?: ArtifactSearchInfo): ArtifactRow {
  const clean = path.replace(/^\/+/, "");
  const at = clean.lastIndexOf("/");
  const size = info?.size !== undefined && info.size !== "" ? Number(info.size) : undefined;
  return {
    id: `${repo}/${clean}`,
    repo,
    path: clean,
    name: at < 0 ? clean : clean.slice(at + 1),
    folder: at < 0 ? "" : clean.slice(0, at),
    size: size !== undefined && Number.isFinite(size) ? size : undefined,
    modified: info?.lastModified ?? info?.created,
  };
}

export function infoRows(results: ArtifactSearchInfo[]): ArtifactRow[] {
  return results.flatMap((r) => {
    const item = r.repo && r.path !== undefined ? { repo: r.repo, path: r.path } : storageUriToItem(r.uri);
    return item ? [row(item.repo, item.path, r)] : [];
  });
}

export function patternRows(repo: string, files: string[]): ArtifactRow[] {
  return files.filter((f) => f && !f.endsWith("/")).map((f) => row(repo, f));
}

/**
 * Repositories one search covers: the picked repository, else the
 * repositories of the header project, else every repository (`undefined`).
 * An empty list means nothing is in scope.
 */
export function searchScope(repo: string | undefined, projectRepos: string[] | undefined): string[] | undefined {
  if (repo) return projectRepos && !projectRepos.includes(repo) ? [] : [repo];
  return projectRepos;
}

export type ArtifactSearchOutcome =
  | { status: "ok"; rows: ArtifactRow[] }
  /** A `*:` pattern without a picked repository. */
  | { status: "needsRepository" }
  /** No repository in scope (project without repositories, or the pattern's repository is outside it). */
  | { status: "outOfScope" };

export async function runArtifactSearch(
  q: string,
  scope: string[] | undefined,
  signal?: AbortSignal,
): Promise<ArtifactSearchOutcome> {
  const query = parseArtifactQuery(q);
  if (query.kind === "name") {
    if (scope && scope.length === 0) return { status: "outOfScope" };
    const results = await artifactory.searchArtifactInfo(query.name, scope?.join(","), signal);
    return { status: "ok", rows: sortRows(infoRows(results)) };
  }
  let repo = query.repo;
  if (repo === "*") {
    if (scope?.length !== 1) return { status: "needsRepository" };
    repo = scope[0];
  } else if (scope && !scope.includes(repo)) {
    return { status: "outOfScope" };
  }
  const res = await artifactory.searchPattern(`${repo}:${query.path}`, signal);
  return { status: "ok", rows: sortRows(patternRows(repo, res.files)) };
}

/** Repository, then path: a stable order for paging. */
export function sortRows(rows: ArtifactRow[]): ArtifactRow[] {
  return [...rows].sort((a, b) => a.repo.localeCompare(b.repo) || a.path.localeCompare(b.path));
}

export function pageCount(total: number): number {
  return Math.max(1, Math.ceil(total / PAGE_SIZE));
}

export function parsePage(value: string | null, pages: number): number {
  const n = Number.parseInt(value ?? "", 10);
  return Number.isFinite(n) && n >= 1 ? Math.min(n, pages) : 1;
}
