/** Projects (task 6.1): `/access/api/v1/projects`. */
import { ApiError, request } from "./http";
import type {
  ConnectableReposAnswer,
  GlobalRole,
  Project,
  ProjectBody,
  ProjectMember,
  ProjectMemberKind,
  ProjectMemberList,
  ProjectScopedConsumersAnswer,
  RepositoryProject,
} from "./types";

const PROJECTS = "/access/api/v1/projects";
const one = (key: string) => `${PROJECTS}/${encodeURIComponent(key)}`;
const enc = encodeURIComponent;
const ADMIN = "/artifactory/api/admin";

export const projects = {
  list: (signal?: AbortSignal) => request<Project[]>(PROJECTS, { signal }).then((r) => r ?? []),
  get: (key: string, signal?: AbortSignal) => request<Project>(one(key), { signal }),
  create: (body: ProjectBody) => request<Project>(PROJECTS, { method: "POST", body }),
  update: (key: string, body: ProjectBody) => request<Project>(one(key), { method: "PUT", body }),
  remove: (key: string) => request<unknown>(one(key), { method: "DELETE", text: true }),
  /** Users or groups of a project with their roles (task 6.2). */
  members: (key: string, kind: ProjectMemberKind, signal?: AbortSignal) =>
    request<ProjectMemberList>(`${one(key)}/${kind}`, { signal }).then((r): ProjectMember[] => (Array.isArray(r) ? r : (r?.members ?? []))),
  /** Adds a member or replaces its roles. */
  setMember: (key: string, kind: ProjectMemberKind, name: string, roles: string[]) =>
    request<unknown>(`${one(key)}/${kind}/${encodeURIComponent(name)}`, { method: "PUT", body: { name, roles }, text: true }),
  removeMember: (key: string, kind: ProjectMemberKind, name: string) =>
    request<unknown>(`${one(key)}/${kind}/${encodeURIComponent(name)}`, { method: "DELETE", text: true }),
  /** Every role usable in a project: global ones (predefined, custom global) and the project's own (`CUSTOM`). */
  roles: (key: string, signal?: AbortSignal) => request<GlobalRole[]>(`${one(key)}/roles`, { signal }).then((r) => r ?? []),
  role: (key: string, name: string, signal?: AbortSignal) => request<GlobalRole>(`${one(key)}/roles/${encodeURIComponent(name)}`, { signal }),
  createRole: (key: string, body: GlobalRole) => request<GlobalRole>(`${one(key)}/roles`, { method: "POST", body }),
  updateRole: (key: string, name: string, body: GlobalRole) =>
    request<GlobalRole>(`${one(key)}/roles/${encodeURIComponent(name)}`, { method: "PUT", body }),
  removeRole: (key: string, name: string) => request<unknown>(`${one(key)}/roles/${encodeURIComponent(name)}`, { method: "DELETE", text: true }),
  /** The project a repository is assigned to; `undefined` when it has none (404 or an empty answer). */
  repositoryProject: async (repo: string, signal?: AbortSignal): Promise<string | undefined> => {
    try {
      const r = await request<RepositoryProject | string>(`${PROJECTS}/_/repositories/${encodeURIComponent(repo)}`, { signal });
      if (typeof r === "string") return r.trim() || undefined;
      return r?.project_key || r?.projectKey || undefined;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return undefined;
      throw e;
    }
  },
  /** Assigns a repository to a project (task 6.3). */
  attachRepository: (repo: string, project: string) =>
    request<unknown>(`${PROJECTS}/_/attach/repositories/${enc(repo)}/${enc(project)}`, { method: "PUT", text: true }),
  /** Takes a repository out of its project (task 6.3). */
  detachRepository: (repo: string) => request<unknown>(`${PROJECTS}/_/attach/repositories/${enc(repo)}`, { method: "DELETE", text: true }),
  /** Shares a repository with one project, read only (`readOnly=true`) or read and annotate (task 6.3). */
  shareRepository: (repo: string, project: string, readOnly: boolean) =>
    request<unknown>(`${PROJECTS}/_/share/repositories/${enc(repo)}/${enc(project)}`, {
      method: "PUT",
      text: true,
      ...(readOnly ? { query: { readOnly: true } } : {}),
    }),
  /** Stops sharing a repository with one project (task 6.3). */
  unshareRepository: (repo: string, project: string) =>
    request<unknown>(`${PROJECTS}/_/share/repositories/${enc(repo)}/${enc(project)}`, { method: "DELETE", text: true }),
  /** Repositories other projects share into `key` (task 6.3). */
  connectableRepos: (key: string, signal?: AbortSignal) =>
    request<ConnectableReposAnswer>(`${ADMIN}/projects/${enc(key)}/connectableRepos`, { signal }),
  /** Projects a repository is shared with (task 6.3). */
  projectScopedConsumers: (repo: string, signal?: AbortSignal) =>
    request<ProjectScopedConsumersAnswer>(`${ADMIN}/repositories/${enc(repo)}/projectScopedConsumers`, { signal }),
};
