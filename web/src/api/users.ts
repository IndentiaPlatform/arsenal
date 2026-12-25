/**
 * Users (task 5.1): `/access/api/v2/users/...` plus the locked-user calls of
 * `/artifactory/api/security`.
 */
import { request } from "./http";
import type { AccessUser, UserListEntry, UserListResponse, UserPatch, UserWrite } from "./types";

const USERS = "/access/api/v2/users";
const SECURITY = "/artifactory/api/security";
const one = (name: string) => `${USERS}/${encodeURIComponent(name)}`;
/** At most this many cursor pages are read (1000 users each by default). */
const MAX_PAGES = 50;

export const users = {
  /** Every user: follows the list's `cursor` until the server gives none. */
  list: async (signal?: AbortSignal): Promise<UserListEntry[]> => {
    const all: UserListEntry[] = [];
    let cursor: string | undefined;
    for (let i = 0; i < MAX_PAGES; i++) {
      const page = await request<UserListResponse>(USERS, { signal, query: cursor ? { cursor } : undefined });
      all.push(...(page?.users ?? []));
      cursor = page?.cursor || undefined;
      if (!cursor) break;
    }
    return all;
  },
  get: (name: string, signal?: AbortSignal) => request<AccessUser>(one(name), { signal }),
  /** Creates the user (Access API v2 `POST /users`; an existing name is refused). */
  create: (body: UserWrite) => request<AccessUser>(USERS, { method: "POST", body }),
  patch: (name: string, body: UserPatch) => request<AccessUser>(one(name), { method: "PATCH", body }),
  remove: (name: string) => request<unknown>(one(name), { method: "DELETE", text: true }),
  patchGroups: (name: string, add: string[], remove: string[]) =>
    request<unknown>(`${one(name)}/groups`, { method: "PATCH", body: { add, remove } }),
  setPassword: (name: string, password: string) =>
    request<unknown>(`${one(name)}/password`, { method: "PUT", body: { password }, text: true }),
  expirePassword: (name: string) => request<unknown>(`${one(name)}/password/expire`, { method: "POST", text: true }),
  unlock: (name: string) => request<unknown>(`${one(name)}/unlock`, { method: "POST", text: true }),
  expireAllPasswords: () => request<unknown>(`${USERS}/expire_password_for_all_users`, { method: "POST", text: true }),
  unexpireAllPasswords: () => request<unknown>(`${USERS}/unexpire_password_for_all_users`, { method: "POST", text: true }),
  locked: (signal?: AbortSignal) => request<string[]>(`${SECURITY}/lockedUsers`, { signal }).then((r) => r ?? []),
  unlockAll: () => request<unknown>(`${SECURITY}/unlockAllUsers`, { method: "POST", text: true }),
};
