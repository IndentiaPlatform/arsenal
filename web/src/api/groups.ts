/**
 * Groups (task 5.2): `/access/api/v2/groups/...`. The permissions that name a
 * group come from `artifactory.groupPermissions`.
 */
import { request } from "./http";
import type { AccessGroup, GroupCreate, GroupListResponse, GroupPatch } from "./types";

const GROUPS = "/access/api/v2/groups";
const one = (name: string) => `${GROUPS}/${encodeURIComponent(name)}`;
/** At most this many cursor pages are read. */
const MAX_PAGES = 50;

export const groups = {
  /** Every group name: follows the list's `cursor` until the server gives none. */
  list: async (signal?: AbortSignal): Promise<string[]> => {
    const all: string[] = [];
    let cursor: string | undefined;
    for (let i = 0; i < MAX_PAGES; i++) {
      const page = await request<GroupListResponse>(GROUPS, { signal, query: cursor ? { cursor } : undefined });
      all.push(...(page?.groups ?? []).map((g) => g.group_name));
      cursor = page?.cursor || undefined;
      if (!cursor) break;
    }
    return all;
  },
  get: (name: string, signal?: AbortSignal) => request<AccessGroup>(one(name), { signal }),
  create: (body: GroupCreate) => request<AccessGroup>(GROUPS, { method: "POST", body }),
  patch: (name: string, body: GroupPatch) => request<AccessGroup>(one(name), { method: "PATCH", body }),
  remove: (name: string) => request<unknown>(one(name), { method: "DELETE", text: true }),
  patchMembers: (name: string, add: string[], remove: string[]) =>
    request<unknown>(`${one(name)}/members`, { method: "PATCH", body: { add, remove } }),
};
