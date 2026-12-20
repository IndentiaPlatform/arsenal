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
export type RepoGroup = {
  id: string;
  label: string;
  bytes: number;
  files: number;
  /** Whether any repository in it has figures. */
  counted: boolean;
  /** Latest change in any of its repositories. */
  modified?: string;
  repos: RepoEntry[];
};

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

export type SortKey = "name" | "files" | "bytes" | "modified";
export type Sort = { key: SortKey; desc: boolean };
export const SORT_KEYS: SortKey[] = ["bytes", "files", "name", "modified"];

/** The direction a key sorts in when first picked: figures largest and newest first, names A to Z. */
export const firstDirection = (key: SortKey) => key !== "name";

/** Anything sortable by name and figures. */
type Sortable = { name: string; files?: number; bytes?: number; modified?: string };

/** Compare by `sort` (unknown values last, whatever the direction), then by name. */
export function compareBy(sort: Sort): (a: Sortable, b: Sortable) => number {
  const dir = sort.desc ? -1 : 1;
  const value = (r: Sortable): number | string | undefined => {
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
  return (a, b) => {
    const va = value(a);
    const vb = value(b);
    if (va === undefined && vb !== undefined) return 1;
    if (vb === undefined && va !== undefined) return -1;
    if (va !== undefined && vb !== undefined && va !== vb) return (va < vb ? -1 : 1) * dir;
    return a.name.localeCompare(b.name);
  };
}

/** `sort` as a URL value (`bytes-desc`), and back; a bad value is `undefined`. */
export const formatSort = (sort: Sort) => `${sort.key}-${sort.desc ? "desc" : "asc"}`;
export function parseSort(value: string | null): Sort | undefined {
  const [key, dir] = (value ?? "").split("-");
  if (!SORT_KEYS.includes(key as SortKey) || (dir !== "asc" && dir !== "desc")) return undefined;
  return { key: key as SortKey, desc: dir === "desc" };
}

/** How the tree shows the repositories. */
export type TreeView = {
  sort: Sort;
  /** One group per package type, or one list of every repository. */
  grouped: boolean;
  /** Leave out the repositories known to hold nothing. */
  hideEmpty: boolean;
  /** A repository kept whatever the filters (the one being browsed). */
  keep?: string;
};

/** The tree's order: largest first when the server counts, else by name. */
export const defaultTreeSort = (counted: boolean): Sort => (counted ? { key: "bytes", desc: true } : { key: "name", desc: false });

export const ALL_GROUP = "__all__";

const sortableRepo = (e: RepoEntry): Sortable => ({
  name: e.repo.key,
  files: e.figures?.files,
  bytes: e.figures?.bytes,
  modified: e.figures?.modified,
});
const sortableGroup = (g: RepoGroup): Sortable => ({
  name: g.label,
  files: g.counted ? g.files : undefined,
  bytes: g.counted ? g.bytes : undefined,
  modified: g.modified,
});
const later = (a: string | undefined, b: string | undefined) => (!a ? b : !b ? a : Date.parse(a) >= Date.parse(b) ? a : b);

/**
 * Repositories grouped by package type for the tree (or, with
 * `view.grouped` off, in one group {@link ALL_GROUP} labelled `allLabel`),
 * groups and the repositories in them ordered by `view.sort` (by default
 * largest first). When `splitEmpty`, every repository known to hold nothing
 * goes in one trailing group ({@link EMPTY_GROUP}) so the ones with content
 * lead; with `view.hideEmpty` they are left out.
 */
export function groupRepos(
  repos: RepositorySummary[],
  rollup: StorageTreeNode[] | undefined,
  splitEmpty: boolean,
  emptyLabel: string,
  view: Partial<TreeView> & { allLabel?: string } = {},
): RepoGroup[] {
  const sort = view.sort ?? { key: "bytes", desc: true };
  const grouped = view.grouped ?? true;
  const byKey = new Map((rollup ?? []).map((n) => [n.name, n]));
  const all: RepoEntry[] = repos.map((repo) => ({ repo, cls: repoClass(repo), figures: figuresFor(repo, byKey.get(repo.key)) }));
  const entries = view.hideEmpty ? all.filter((e) => !isEmptyRepo(e) || e.repo.key === view.keep) : all;
  const cmpRepo = compareBy(sort);
  const byOrder = (a: RepoEntry, b: RepoEntry) => cmpRepo(sortableRepo(a), sortableRepo(b));
  const empty = splitEmpty ? entries.filter((e) => isEmptyRepo(e) && e.repo.key !== view.keep) : [];
  const groups = new Map<string, RepoGroup>();
  for (const e of entries) {
    if (empty.includes(e)) continue;
    const label = grouped ? e.repo.packageType : (view.allLabel ?? "");
    const id = grouped ? label.toLowerCase() : ALL_GROUP;
    const g = groups.get(id) ?? { id, label, bytes: 0, files: 0, counted: false, repos: [] };
    g.bytes += e.figures?.bytes ?? 0;
    g.files += e.figures?.files ?? 0;
    g.counted ||= e.figures !== undefined;
    g.modified = later(g.modified, e.figures?.modified);
    g.repos.push(e);
    groups.set(id, g);
  }
  const cmpGroup = compareBy(sort);
  const out = [...groups.values()].sort((a, b) => cmpGroup(sortableGroup(a), sortableGroup(b)));
  for (const g of out) g.repos.sort(byOrder);
  if (empty.length > 0) {
    out.push({ id: EMPTY_GROUP, label: emptyLabel, bytes: 0, files: 0, counted: false, repos: empty.sort(byOrder) });
  }
  return out;
}

/** Repositories of each class among `repos`. */
export function countClasses(repos: RepositorySummary[]): Record<RepoClassName, number> {
  const out: Record<RepoClassName, number> = { local: 0, remote: 0, virtual: 0, federated: 0 };
  for (const r of repos) out[repoClass(r)] += 1;
  return out;
}

/** The repositories whose key holds `needle` and whose class is in `classes` (all when empty). */
export function filterRepos(repos: RepositorySummary[], needle: string, classes: RepoClassName[]): RepositorySummary[] {
  const n = needle.trim().toLowerCase();
  return repos.filter((r) => (!n || r.key.toLowerCase().includes(n)) && (classes.length === 0 || classes.includes(repoClass(r))));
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

/** Folders before files; within each, by `sort` (unknown values last), then by name. */
export function sortRows(rows: Row[], sort: Sort): Row[] {
  const cmp = compareBy(sort);
  return [...rows].sort((a, b) => (a.folder !== b.folder ? (a.folder ? -1 : 1) : cmp(a, b)));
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
