/**
 * Pure model of the artifact browser: repositories grouped for the tree,
 * a folder's rows (the storage listing merged with the server's storage
 * rollup), sorting and the search scope. No React, no fetching.
 */
import type { FileListEntry, RepositorySummary, StorageTreeNode } from "../../api/types";
import { repoClass, type RepoClassName } from "../adapter";

/** Figures of one repository or folder from the storage rollup. */
export type Figures = { files: number; bytes: number; stored: number; modified?: string };

export type RepoEntry = {
  repo: RepositorySummary;
  cls: RepoClassName;
  /** Absent when the server does not count (no rollup, or not yet loaded). */
  figures?: Figures;
};

/** One package type of the tree, largest first. */
export type RepoGroup = { id: string; label: string; bytes: number; files: number; repos: RepoEntry[] };

export const EMPTY_GROUP = "__empty__";

const figuresOf = (n: StorageTreeNode): Figures => ({ files: n.files, bytes: n.bytes, stored: n.stored, modified: n.modified });

/**
 * Whether a repository is known to hold nothing. Only a local or federated
 * repository can be: a virtual one shows its members' content, and a
 * remote's cache is not in the rollup (it lives in object storage).
 */
export function isEmptyRepo(e: RepoEntry): boolean {
  return (e.cls === "local" || e.cls === "federated") && e.figures !== undefined && e.figures.files === 0;
}

/** The rollup's figures of a repository, when they mean something (see {@link isEmptyRepo}). */
function figuresFor(repo: RepositorySummary, node: StorageTreeNode | undefined): Figures | undefined {
  if (!node) return undefined;
  const cls = repoClass(repo);
  if (cls === "virtual" || (cls === "remote" && node.files === 0)) return undefined;
  return figuresOf(node);
}

/**
 * Repositories grouped by package type for the tree: groups and the
 * repositories in them largest first (then by key), and, when `splitEmpty`,
 * every repository known to hold nothing in one trailing group
 * ({@link EMPTY_GROUP}) so the ones with content lead. Without figures the
 * order is by key.
 */
export function groupRepos(
  repos: RepositorySummary[],
  rollup: StorageTreeNode[] | undefined,
  splitEmpty: boolean,
  emptyLabel: string,
): RepoGroup[] {
  const byKey = new Map((rollup ?? []).map((n) => [n.name, n]));
  const entries: RepoEntry[] = repos.map((repo) => ({ repo, cls: repoClass(repo), figures: figuresFor(repo, byKey.get(repo.key)) }));
  const bySize = (a: RepoEntry, b: RepoEntry) =>
    (b.figures?.bytes ?? 0) - (a.figures?.bytes ?? 0) || a.repo.key.localeCompare(b.repo.key);
  const empty = splitEmpty ? entries.filter(isEmptyRepo) : [];
  const groups = new Map<string, RepoGroup>();
  for (const e of entries) {
    if (empty.includes(e)) continue;
    const label = e.repo.packageType;
    const id = label.toLowerCase();
    const g = groups.get(id) ?? { id, label, bytes: 0, files: 0, repos: [] };
    g.bytes += e.figures?.bytes ?? 0;
    g.files += e.figures?.files ?? 0;
    g.repos.push(e);
    groups.set(id, g);
  }
  const out = [...groups.values()].sort((a, b) => b.bytes - a.bytes || a.label.localeCompare(b.label));
  for (const g of out) g.repos.sort(bySize);
  if (empty.length > 0) {
    out.push({ id: EMPTY_GROUP, label: emptyLabel, bytes: 0, files: 0, repos: empty.sort(bySize) });
  }
  return out;
}

/** One row of a folder: a sub-folder or a file. */
export type Row = {
  name: string;
  /** Repository-relative path, no leading or trailing slash. */
  path: string;
  folder: boolean;
  /** Files below a folder (rollup); 1 for a file. */
  files?: number;
  bytes?: number;
  modified?: string;
  /** A remote's item the cache does not hold yet. */
  uncached?: boolean;
};

const join = (folder: string, name: string) => (folder ? `${folder}/${name}` : name);
const nameOf = (uri: string) => uri.replace(/^\/+|\/+$/g, "").split("/").pop() ?? uri;

/**
 * The rows of `folder`: its listing (files with size and date, folders)
 * with each sub-folder's files, bytes and latest change from the rollup
 * `node`. A folder the rollup knows but the listing does not (a listing cut
 * short) is added; a folder's size is unknown without the rollup.
 */
export function folderRows(
  folder: string,
  listing: (FileListEntry & { uncached?: boolean })[] | undefined,
  node: StorageTreeNode | null | undefined,
): Row[] {
  const rolled = new Map((node?.children ?? []).map((c) => [c.name, c]));
  const rows = new Map<string, Row>();
  for (const e of listing ?? []) {
    const name = nameOf(e.uri);
    if (!name) continue;
    if (e.folder) {
      const r = rolled.get(name);
      rows.set(name, { name, path: join(folder, name), folder: true, files: r?.files, bytes: r?.bytes, modified: r?.modified });
    } else {
      rows.set(name, {
        name,
        path: join(folder, name),
        folder: false,
        files: 1,
        bytes: e.size !== undefined && e.size >= 0 ? e.size : undefined,
        modified: e.lastModified,
        uncached: e.uncached || undefined,
      });
    }
  }
  for (const [name, r] of rolled) {
    if (!rows.has(name)) rows.set(name, { name, path: join(folder, name), folder: true, files: r.files, bytes: r.bytes, modified: r.modified });
  }
  return [...rows.values()];
}

export type SortKey = "name" | "files" | "bytes" | "modified";
export type Sort = { key: SortKey; desc: boolean };

/** Folders before files; within each, by `sort` (unknown values last), then by name. */
export function sortRows(rows: Row[], sort: Sort): Row[] {
  const dir = sort.desc ? -1 : 1;
  const value = (r: Row): number | string | undefined => {
    switch (sort.key) {
      case "name":
        return r.name.toLowerCase();
      case "files":
        return r.files;
      case "bytes":
        return r.bytes;
      case "modified":
        return r.modified ? Date.parse(r.modified) : undefined;
    }
  };
  return [...rows].sort((a, b) => {
    if (a.folder !== b.folder) return a.folder ? -1 : 1;
    const va = value(a);
    const vb = value(b);
    if (va === undefined && vb !== undefined) return 1;
    if (vb === undefined && va !== undefined) return -1;
    if (va !== undefined && vb !== undefined && va !== vb) return (va < vb ? -1 : 1) * dir;
    return a.name.localeCompare(b.name);
  });
}

/** The default order: by size when the rollup gave sizes, else by name. */
export function defaultSort(rows: Row[]): Sort {
  return rows.some((r) => r.folder && r.bytes !== undefined) ? { key: "bytes", desc: true } : { key: "name", desc: false };
}

/** Share of `part` in `whole` as a percentage (0–100), 0 when unknown. */
export function share(part: number | undefined, whole: number | undefined): number {
  if (!part || !whole || whole <= 0) return 0;
  return Math.min(100, (part / whole) * 100);
}

/** Where a search looks: the open folder (a filter), the open repository, or every repository in scope. */
export type SearchScope = "folder" | "repo" | "all";
export const SEARCH_SCOPES: SearchScope[] = ["folder", "repo", "all"];

export function parseScope(value: string | null): SearchScope {
  return value === "repo" || value === "all" ? value : "folder";
}

/** The repositories a repository or global search covers (`undefined`: all). */
export function scopeRepos(scope: SearchScope, repoKey: string | undefined, projectRepos: string[] | undefined): string[] | undefined {
  if (scope === "repo" && repoKey) return [repoKey];
  return projectRepos;
}

/** Breadcrumb segments of `repo/folder`: label and folder path of each. */
export function crumbs(folder: string): { label: string; path: string }[] {
  const parts = folder.split("/").filter(Boolean);
  return parts.map((label, i) => ({ label, path: parts.slice(0, i + 1).join("/") }));
}

/** Concatenate the children of paged rollup answers of one folder. */
export function mergePages(pages: (StorageTreeNode | null | undefined)[]): StorageTreeNode | null {
  const [first] = pages;
  if (!first) return null;
  const children = pages.flatMap((p) => p?.children ?? []);
  const last = pages[pages.length - 1];
  return { ...first, children, more: last?.more };
}
