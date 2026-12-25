/** Global roles (task 5.6): `/access/api/v1/roles`. */
import { request } from "./http";
import type { GlobalRole } from "./types";

const ROLES = "/access/api/v1/roles";
const one = (name: string) => `${ROLES}/${encodeURIComponent(name)}`;

export const roles = {
  list: (signal?: AbortSignal) => request<GlobalRole[]>(ROLES, { signal }).then((r) => r ?? []),
  get: (name: string, signal?: AbortSignal) => request<GlobalRole>(one(name), { signal }),
  create: (body: GlobalRole) => request<GlobalRole>(ROLES, { method: "POST", body }),
  update: (name: string, body: GlobalRole) => request<GlobalRole>(one(name), { method: "PUT", body }),
  remove: (name: string) => request<unknown>(one(name), { method: "DELETE", text: true }),
};
