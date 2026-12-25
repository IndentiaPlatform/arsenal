/**
 * Environments (task 6.4): global ones under `/access/api/v1/environments`,
 * a project's own under `/access/api/v1/projects/{key}/environments`.
 */
import { request } from "./http";
import type { EnvironmentListAnswer } from "./types";

const enc = encodeURIComponent;
/** The environments root of the global list (`project` undefined) or of one project. */
const base = (project?: string) => (project ? `/access/api/v1/projects/${enc(project)}/environments` : "/access/api/v1/environments");

export const environments = {
  list: (project?: string, signal?: AbortSignal) => request<EnvironmentListAnswer>(base(project), { signal }),
  create: (name: string, project?: string) => request<unknown>(base(project), { method: "POST", body: { name }, text: true }),
  rename: (name: string, newName: string, project?: string) =>
    request<unknown>(`${base(project)}/${enc(name)}/rename`, { method: "POST", body: { new_name: newName }, text: true }),
  remove: (name: string, project?: string) => request<unknown>(`${base(project)}/${enc(name)}`, { method: "DELETE", text: true }),
};
