/**
 * The storage tree of the repository overview: package types, their
 * repositories and each repository's folders, with files and bytes from the
 * server's cached rollup (`GET /artifactory/api/v1/storage/tree`).
 */
import type { StorageTreeNode } from "../api/types";
import type { RepoRow } from "./model";

export type TreeRow = {
  id: string;
  kind: "type" | "repo" | "folder" | "more";
  name: string;
  /** Undefined while the rollup does not know the repository. */
  files?: number;
  bytes?: number;
  /** Distinct stored bytes; repositories and folders only (objects can be shared across repositories). */
  stored?: number;
  /** Folders the limit left out (`kind: "more"`). */
  more?: number;
  children?: TreeRow[];
};

const bySize = (a: TreeRow, b: TreeRow) => (b.bytes ?? -1) - (a.bytes ?? -1) || a.name.localeCompare(b.name);

function folders(node: StorageTreeNode, parent: string): TreeRow[] {
  const out: TreeRow[] = (node.children ?? []).map((c) => {
    const id = `${parent}/${c.name}`;
    return { id, kind: "folder", name: c.name, files: c.files, bytes: c.bytes, stored: c.stored, children: folders(c, id) };
  });
  if (node.more) out.push({ id: `${parent}/…`, kind: "more", name: "", more: node.more });
  return out;
}

/** The rows of `repos` grouped by package type, largest first at every level. */
export function storageTreeRows(repos: RepoRow[], rollup: StorageTreeNode[]): TreeRow[] {
  const known = new Map(rollup.map((n) => [n.name, n]));
  const groups = new Map<string, TreeRow[]>();
  for (const r of repos) {
    const n = known.get(r.key);
    const id = `repo:${r.key}`;
    const row: TreeRow = n
      ? { id, kind: "repo", name: r.key, files: n.files, bytes: n.bytes, stored: n.stored, children: folders(n, id) }
      : { id, kind: "repo", name: r.key };
    const type = r.packageType || "—";
    groups.set(type, [...(groups.get(type) ?? []), row]);
  }
  return [...groups.entries()]
    .map(([type, rows]): TreeRow => {
      const counted = rows.filter((r) => r.files !== undefined);
      return {
        id: `type:${type}`,
        kind: "type",
        name: type,
        files: counted.length ? counted.reduce((s, r) => s + (r.files ?? 0), 0) : undefined,
        bytes: counted.length ? counted.reduce((s, r) => s + (r.bytes ?? 0), 0) : undefined,
        children: rows.sort(bySize),
      };
    })
    .sort(bySize);
}

/** Totals over the repositories of `rows` (the top level of {@link storageTreeRows}). */
export function storageTreeTotals(rows: TreeRow[]) {
  const repos = rows.flatMap((t) => t.children ?? []).filter((r) => r.files !== undefined);
  return {
    repos: repos.length,
    files: repos.reduce((s, r) => s + (r.files ?? 0), 0),
    bytes: repos.reduce((s, r) => s + (r.bytes ?? 0), 0),
    stored: repos.reduce((s, r) => s + (r.stored ?? 0), 0),
  };
}
