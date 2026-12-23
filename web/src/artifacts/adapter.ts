/**
 * `FileSystemAdapter` over the storage API, one per repository, for the
 * library `FileBrowser`. Folder paths end in "/" (root = "/"), as the browser
 * expects. Files can be downloaded from the browser's context menu; copy,
 * move and delete are the details pane's actions (they need a target dialog
 * and a confirmation the library menu does not offer, see UI-GAPS.md).
 *
 * - local, federated and virtual repositories list `children` of
 *   `GET /artifactory/api/storage/{repo}/{path}`;
 * - remote repositories merge the cached content (`{repo}-cache`) with the
 *   upstream listing `GET /artifactory/api/storage/{repo}/{path}?list&deep=0`;
 *   upstream items that are not cached carry `metadata.uncached`.
 */
import type { LucideIcon } from "lucide-react";
import { Archive, Box, Coffee, Container, Package, Ship, Trash2 } from "lucide-react";
import { READ_ONLY_CAPABILITIES, type FileNode, type FileSystemAdapter } from "@indentia/ui/file-browser";
import { ApiError, artifactory, artifactoryPaths, buildUrl, TRASH_REPO, type RepositorySummary } from "../api";
import { wildcardMatcher } from "../search/model";

export type RepoClassName = "local" | "remote" | "virtual" | "federated";

export const repoClass = (r: Pick<RepositorySummary, "type">): RepoClassName => {
  const c = r.type.toLowerCase();
  return c === "remote" || c === "virtual" || c === "federated" ? c : "local";
};

/** Storage repository that holds what a remote has cached. */
export const cacheRepo = (key: string) => `${key}-cache`;

const ICONS: Record<string, LucideIcon> = {
  docker: Container,
  oci: Container,
  helm: Ship,
  maven: Coffee,
  gradle: Coffee,
  ivy: Coffee,
  sbt: Coffee,
  generic: Archive,
  npm: Box,
};

export const packageIcon = (packageType: string): LucideIcon => ICONS[packageType.toLowerCase()] ?? Package;

/** "/a/b/" or "a/b" → "a/b". */
export const trimSlashes = (p: string) => p.replace(/^\/+|\/+$/g, "");

/** Browser folder path ("/" or "/a/b/") for a storage path. */
export const folderPath = (p: string) => {
  const t = trimSlashes(p);
  return t ? `/${t}/` : "/";
};

const isNotFound = (e: unknown) => e instanceof ApiError && e.status === 404;

function node(repo: string, dir: string, uri: string, folder: boolean, extra: Partial<FileNode> = {}): FileNode {
  const name = trimSlashes(uri).split("/").pop() ?? uri;
  const base = trimSlashes(dir);
  const rel = base ? `${base}/${name}` : name;
  const dot = name.lastIndexOf(".");
  return {
    id: `${repo}:${folder ? `/${rel}/` : `/${rel}`}`,
    name,
    kind: folder ? "folder" : "file",
    path: folder ? `/${rel}/` : `/${rel}`,
    extension: !folder && dot > 0 ? name.slice(dot + 1).toLowerCase() : undefined,
    ...extra,
  };
}

/** How long one folder listing may take before the browser shows an error with a retry. */
export const LIST_TIMEOUT_MS = 45_000;

/** A folder listing that did not answer within {@link LIST_TIMEOUT_MS}. */
export class ListTimeoutError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ListTimeoutError";
  }
}

/**
 * Run `call` with a signal that aborts after `ms`. A call cut off that way
 * rejects with a {@link ListTimeoutError} carrying `message`, so the browser
 * shows its error state (with a retry) instead of loading rows forever.
 */
export async function withTimeout<T>(call: (signal: AbortSignal) => Promise<T>, ms: number, message: string): Promise<T> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), ms);
  try {
    return await call(controller.signal);
  } catch (e) {
    if (controller.signal.aborted) throw new ListTimeoutError(message);
    throw e;
  } finally {
    clearTimeout(timer);
  }
}

async function listStorage(repo: string, dir: string, signal?: AbortSignal): Promise<FileNode[]> {
  const item = await artifactory.storage(repo, trimSlashes(dir), signal);
  return (item.children ?? []).map((c) => node(repo, dir, c.uri, c.folder));
}

async function listRemote(key: string, dir: string, uncachedSuffix: string, signal?: AbortSignal): Promise<FileNode[]> {
  const [cached, upstream] = await Promise.allSettled([
    listStorage(cacheRepo(key), dir, signal),
    artifactory.fileList(key, trimSlashes(dir), signal),
  ]);
  const nodes = new Map<string, FileNode>();
  if (cached.status === "fulfilled") {
    for (const n of cached.value) nodes.set(n.path, { ...n, id: `${key}:${n.path}`, metadata: { cached: true } });
  } else if (!isNotFound(cached.reason)) {
    if (upstream.status === "rejected") throw cached.reason;
  }
  if (upstream.status === "fulfilled") {
    for (const f of upstream.value.files) {
      // `?list&deep=0` uris are relative to the listed folder.
      const n = node(key, dir, f.uri, f.folder, {
        size: f.size,
        modifiedAt: f.lastModified,
      });
      const known = nodes.get(n.path);
      if (known) nodes.set(n.path, { ...known, size: known.size ?? n.size, modifiedAt: known.modifiedAt ?? n.modifiedAt });
      else nodes.set(n.path, { ...n, name: `${n.name} ${uncachedSuffix}`, metadata: { uncached: true } });
    }
  } else if (cached.status === "rejected") {
    // Nothing cached and no upstream listing: an upstream that cannot list
    // (or is offline) shows as empty; anything else is a real error.
    if (!isNotFound(upstream.reason)) throw upstream.reason;
  }
  return [...nodes.values()];
}

export type AdapterLabels = {
  uncached: string;
  /** Error text of a listing that timed out. */
  timeout: string;
};

export function createRepoAdapter(repo: RepositorySummary, labels: AdapterLabels): FileSystemAdapter {
  const remote = repoClass(repo) === "remote";
  const list = (dir: string) =>
    withTimeout(
      (signal) => (remote ? listRemote(repo.key, dir, labels.uncached, signal) : listStorage(repo.key, dir, signal)),
      LIST_TIMEOUT_MS,
      labels.timeout,
    );
  return {
    id: repo.key,
    label: repo.key,
    icon: packageIcon(repo.packageType),
    capabilities: { ...READ_ONLY_CAPABILITIES, search: true, download: true },
    /** The file as the repository serves it (a remote fetches what it has not cached). */
    downloadUrl: (n) => buildUrl(artifactoryPaths.file(repo.key, n.path)),
    list: async (dir) => ({ nodes: await list(dir) }),
    /** Filters the entries of the current folder by name (`*` and `?` wildcards). */
    search: async (query, pathPrefix) => {
      const match = wildcardMatcher(query);
      return (await list(pathPrefix ?? "/")).filter((n) => match(n.name));
    },
  };
}

/**
 * The trash can as the last source of the browser (only added when it
 * exists): browse-only, no download; its actions are in the details pane.
 */
export function createTrashAdapter(label: string): FileSystemAdapter {
  const list = (dir: string) => listStorage(TRASH_REPO, dir);
  return {
    id: TRASH_REPO,
    label,
    icon: Trash2,
    capabilities: { ...READ_ONLY_CAPABILITIES, search: true, download: false },
    list: async (dir) => ({ nodes: await list(dir) }),
    search: async (query, pathPrefix) => {
      const match = wildcardMatcher(query);
      return (await list(pathPrefix ?? "/")).filter((n) => match(n.name));
    },
  };
}
