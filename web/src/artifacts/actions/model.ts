/**
 * Which item actions (download, copy, move, delete, delete versions, delete a
 * multi-arch tag, the folder index, and at a repository root reindex and
 * settings) the browser offers for a selection, and the path rules
 * they share. Pure, so the rules are unit-tested without rendering.
 */
import type { RepositorySummary } from "../../api";
import { repoClass, type RepoClassName } from "../adapter";

export type ActionContext = {
  cls: RepoClassName;
  /** Repository-relative path without leading or trailing slash ("" = repository root). */
  path: string;
  /** The selection is a file (a folder otherwise). */
  isFile: boolean;
  /** The item is stored here: a cached file of a remote, any item of a local, federated or virtual repository. */
  stored: boolean;
  isAdmin: boolean;
  /** The selection is a tag holding an image index (several architectures). */
  multiArch: boolean;
  /** The folder has sub-folders (versions) that "Delete versions" can offer. */
  hasSubfolders: boolean;
};

export type ItemActionSet = {
  download: "file" | "archive" | null;
  copy: boolean;
  move: boolean;
  /** `docker`: through the container API, removing every architecture (admins only). */
  delete: "item" | "docker" | null;
  deleteVersions: boolean;
  /** The server's HTML folder index of a folder or repository root. */
  nativeListing: boolean;
  /** Recalculate the package index of the repository (its root, admins, types with an index). */
  reindex: boolean;
  /** Open the repository's settings (its root, admins). */
  editRepository: boolean;
};

const writable = (cls: RepoClassName) => cls === "local" || cls === "federated";

/**
 * The actions on a selection. Copying its path or URL is always offered and
 * is not part of the set. `reindexable`: the package type has an index the
 * server can rebuild (see `reindexPath`).
 */
export function itemActions(c: ActionContext & { reindexable?: boolean }): ItemActionSet {
  if (!c.path) {
    return {
      download: null,
      copy: false,
      move: false,
      delete: null,
      deleteVersions: false,
      nativeListing: true,
      reindex: c.isAdmin && writable(c.cls) && !!c.reindexable,
      editRepository: c.isAdmin,
    };
  }
  const write = writable(c.cls);
  // A remote's cached files can be copied out of, or evicted from, its cache.
  const cachedRemoteFile = c.cls === "remote" && c.isFile && c.stored;
  let del: ItemActionSet["delete"] = write || cachedRemoteFile ? "item" : null;
  if (del && c.multiArch) del = c.isAdmin ? "docker" : null;
  return {
    download: c.isFile ? "file" : c.cls === "remote" ? null : "archive",
    copy: write || cachedRemoteFile,
    move: write,
    delete: del,
    deleteVersions: write && !c.isFile && c.hasSubfolders,
    nativeListing: !c.isFile,
    reindex: false,
    editRepository: false,
  };
}

/** Repositories a copy or move can target: local and federated ones, the source's package type first. */
export function targetRepositories(repos: RepositorySummary[], packageType: string): RepositorySummary[] {
  const same = (r: RepositorySummary) => (r.packageType.toLowerCase() === packageType.toLowerCase() ? 0 : 1);
  return repos
    .filter((r) => writable(repoClass(r)))
    .sort((a, b) => same(a) - same(b) || a.key.localeCompare(b.key));
}

/** Parent folder of a repository-relative path ("" for a top-level item). */
export const parentOf = (path: string) => {
  const at = path.lastIndexOf("/");
  return at < 0 ? "" : path.slice(0, at);
};

/** Normalised target path: no leading, trailing or doubled slashes, no `.`/`..` segments. */
export function cleanTargetPath(path: string): { path: string; problem?: "required" | "invalid" } {
  const segs = path.split("/").map((s) => s.trim()).filter(Boolean);
  if (segs.length === 0) return { path: "", problem: "required" };
  if (segs.some((s) => s === "." || s === "..")) return { path: segs.join("/"), problem: "invalid" };
  return { path: segs.join("/") };
}
