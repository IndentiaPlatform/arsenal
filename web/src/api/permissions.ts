/**
 * Permissions (task 5.3): `/access/api/v2/permissions/...`, with the
 * read-only name list `GET /artifactory/api/v2/security/permissions` as a
 * fallback when the access service does not serve permissions.
 */
import { request } from "./http";
import type { AccessPermission, LegacyPermissionRef, PermissionListResponse, PermissionResource, PermissionResourceType } from "./types";

const PERMISSIONS = "/access/api/v2/permissions";
const one = (name: string) => `${PERMISSIONS}/${encodeURIComponent(name)}`;
/** At most this many cursor pages are read. */
const MAX_PAGES = 50;

export const permissions = {
  /** Every permission name: follows the list's `cursor` until the server gives none. */
  list: async (signal?: AbortSignal): Promise<string[]> => {
    const all: string[] = [];
    let cursor: string | undefined;
    for (let i = 0; i < MAX_PAGES; i++) {
      const page = await request<PermissionListResponse>(PERMISSIONS, { signal, query: cursor ? { cursor } : undefined });
      all.push(...(page?.permissions ?? []).map((p) => p.name));
      cursor = page?.cursor || undefined;
      if (!cursor) break;
    }
    return all;
  },
  /** Names from the content service's v2 security API (read-only fallback). */
  legacyList: (signal?: AbortSignal) =>
    request<LegacyPermissionRef[]>("/artifactory/api/v2/security/permissions", { signal }).then((r) => (r ?? []).map((p) => p.name)),
  get: (name: string, signal?: AbortSignal) => request<AccessPermission>(one(name), { signal }),
  create: (body: AccessPermission) => request<AccessPermission>(PERMISSIONS, { method: "POST", body }),
  putResource: (name: string, type: PermissionResourceType, body: PermissionResource) =>
    request<unknown>(`${one(name)}/${type}`, { method: "PUT", body, text: true }),
  removeResource: (name: string, type: PermissionResourceType) => request<unknown>(`${one(name)}/${type}`, { method: "DELETE", text: true }),
  remove: (name: string) => request<unknown>(one(name), { method: "DELETE", text: true }),
};
