/**
 * Server reads of the artifact browser: the storage rollup per repository
 * and per folder, and a folder's listing (with a timeout, merged with the
 * cache for a remote).
 */
import { queryOptions } from "@tanstack/react-query";
import { ApiError, artifactory } from "../../api";
import { served } from "../../api/served";
import type { FileListEntry, StorageTree } from "../../api/types";
import { cacheRepo, LIST_TIMEOUT_MS, trimSlashes, withTimeout } from "../adapter";
import { mergePages } from "./model";

/** Children asked per rollup page, and the most pages one folder reads. */
export const TREE_PAGE = 500;
const TREE_PAGES = 10;

export const treeServed = () => served("GET /artifactory/api/v1/storage/tree");

/** Refetch shortly while the server recounts in the background. */
const whileRecounting = (data: StorageTree | undefined) => (data?.refreshing ? 5_000 : false);

/** Files, bytes and latest change of every repository the caller may read. */
export const repoFigures = () =>
  queryOptions({
    queryKey: ["storage", "tree", "repos"] as const,
    queryFn: ({ signal }) => artifactory.storageTree({ depth: 0 }, signal),
    enabled: treeServed(),
    staleTime: 60_000,
    refetchInterval: (q) => whileRecounting(q.state.data),
  });

/**
 * One folder of the rollup with all its sub-folders (paged by the server); `null` when it holds
 * no file. The root is asked as "/": an empty `path` is left out of the query, which would ask
 * for the repository list instead.
 */
export const folderFigures = (repo: string, path: string, enabled = true) =>
  queryOptions({
    queryKey: ["storage", "tree", "folder", repo, trimSlashes(path)] as const,
    queryFn: async ({ signal }) => {
      const pages = [];
      let offset = 0;
      for (let i = 0; i < TREE_PAGES; i++) {
        const res = await artifactory.storageTree({ repo, path: trimSlashes(path) || "/", depth: 1, limit: TREE_PAGE, offset }, signal);
        pages.push(res.node);
        if (!res.node?.more) break;
        offset += TREE_PAGE;
      }
      return mergePages(pages);
    },
    enabled: enabled && treeServed(),
    staleTime: 60_000,
  });

const isNotFound = (e: unknown) => e instanceof ApiError && e.status === 404;

/**
 * The one-level listing of a folder. A remote lists its cache merged with
 * what the upstream lists; an entry only the upstream has is `uncached`.
 * A folder that does not exist (404) lists as empty.
 */
export async function listFolder(
  repo: string,
  remote: boolean,
  path: string,
  timeoutMessage: string,
): Promise<(FileListEntry & { uncached?: boolean })[]> {
  const dir = trimSlashes(path);
  const list = (key: string, signal: AbortSignal) =>
    artifactory.fileList(key, dir, signal).then(
      (r) => r.files,
      (e: unknown) => {
        if (isNotFound(e)) return [] as FileListEntry[];
        throw e;
      },
    );
  return withTimeout(
    async (signal) => {
      if (!remote) return list(repo, signal);
      const [cached, upstream] = await Promise.allSettled([list(cacheRepo(repo), signal), list(repo, signal)]);
      if (cached.status === "rejected" && upstream.status === "rejected") throw upstream.reason;
      const out = new Map<string, FileListEntry & { uncached?: boolean }>();
      if (cached.status === "fulfilled") for (const e of cached.value) out.set(e.uri, e);
      if (upstream.status === "fulfilled") {
        for (const e of upstream.value) {
          const known = out.get(e.uri);
          if (known) out.set(e.uri, { ...e, ...known, size: known.size ?? e.size });
          else out.set(e.uri, { ...e, uncached: !e.folder && cached.status === "fulfilled" });
        }
      }
      return [...out.values()];
    },
    LIST_TIMEOUT_MS,
    timeoutMessage,
  );
}

export const folderListing = (repo: string, remote: boolean, path: string, timeoutMessage: string) =>
  queryOptions({
    queryKey: ["storage", repo, trimSlashes(path), "listing"] as const,
    queryFn: () => listFolder(repo, remote, path, timeoutMessage),
    staleTime: 30_000,
    retry: false,
  });
