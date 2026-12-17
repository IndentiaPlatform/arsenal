/**
 * Repository assignment and sharing (task 6.3): reading the sharing answers,
 * the repositories without a project, and the Project sharing draft with the
 * share and unshare calls it needs.
 */
import type { ConnectableRepo, ConnectableReposAnswer, ProjectScopedConsumer, ProjectScopedConsumersAnswer } from "../api/types";
import type { ProjectRepositories, RepoUsage } from "./model";

/** What a project may do with a repository shared into it. */
export type SharePermission = "read" | "annotate";

/** A repository shared into a project. */
export type SharedRepo = {
  key: string;
  /** `local`, `remote`, … (lower case), or "". */
  type: string;
  packageType: string;
  /** Project that owns it. */
  owner?: string;
  /** ISO date, or `undefined` when not given. */
  sharedAt?: string;
  permission?: SharePermission;
  internalRemote: boolean;
};

/** A project a repository is shared with. */
export type Consumer = { project: string; permission: SharePermission };

const text = (...values: unknown[]) => values.find((v): v is string => typeof v === "string" && v.trim() !== "")?.trim();
const bool = (...values: unknown[]) => values.find((v): v is boolean => typeof v === "boolean");

function dateOf(...values: unknown[]): string | undefined {
  for (const v of values) {
    if (typeof v === "number" && Number.isFinite(v)) return new Date(v).toISOString();
    if (typeof v === "string" && v.trim()) {
      const d = new Date(/^\d+$/.test(v.trim()) ? Number(v) : v);
      if (!Number.isNaN(d.getTime())) return d.toISOString();
    }
  }
  return undefined;
}

/** `readOnly` wins; else a permission name or action list that mentions annotate. */
function permissionOf(e: { readOnly?: unknown; read_only?: unknown; permission?: unknown; permissions?: unknown }): SharePermission | undefined {
  const ro = bool(e.readOnly, e.read_only);
  if (ro !== undefined) return ro ? "read" : "annotate";
  const names = [e.permission, ...(Array.isArray(e.permissions) ? e.permissions : [])].filter((v): v is string => typeof v === "string");
  if (!names.length) return undefined;
  return names.some((n) => /annotate/i.test(n)) ? "annotate" : "read";
}

function listOf<T>(answer: T[] | Record<string, unknown> | null | undefined, ...fields: string[]): T[] {
  if (Array.isArray(answer)) return answer;
  for (const f of fields) {
    const v = answer?.[f];
    if (Array.isArray(v)) return v as T[];
  }
  return [];
}

/** Repositories shared into `project`, sorted by key; the project's own repositories are left out. */
export function sharedReposOf(answer: ConnectableReposAnswer | null | undefined, project: string): SharedRepo[] {
  return listOf<ConnectableRepo>(answer as ConnectableRepo[] | Record<string, unknown>, "repositories", "repos")
    .map((e): SharedRepo | undefined => {
      if (!e || typeof e !== "object") return undefined;
      const key = text(e.repoKey, e.key);
      if (!key) return undefined;
      return {
        key,
        type: (text(e.repoType, e.rclass, e.type) ?? "").toLowerCase(),
        packageType: (text(e.packageType) ?? "").toLowerCase(),
        owner: text(e.sourceProjectKey, e.projectKey, e.project_key),
        sharedAt: dateOf(e.sharedDate, e.sharedAt, e.shared_date),
        permission: permissionOf(e),
        internalRemote: bool(e.internalRemote, e.internal_remote) === true,
      };
    })
    .filter((r): r is SharedRepo => !!r && r.owner !== project)
    .sort((a, b) => a.key.localeCompare(b.key));
}

/** Projects a repository is shared with, sorted, once each; a share without a permission counts as read only. */
export function consumersOf(answer: ProjectScopedConsumersAnswer | null | undefined): Consumer[] {
  const seen = new Map<string, Consumer>();
  for (const e of listOf<ProjectScopedConsumer>(answer as ProjectScopedConsumer[] | Record<string, unknown>, "consumers", "projects")) {
    const project = typeof e === "string" ? e.trim() : e && typeof e === "object" ? text(e.projectKey, e.project_key, e.key) : undefined;
    if (!project || seen.has(project)) continue;
    seen.set(project, { project, permission: (typeof e === "object" && permissionOf(e)) || "read" });
  }
  return [...seen.values()].sort((a, b) => a.project.localeCompare(b.project));
}

/** Partial, case-insensitive match on key, package type or owner. */
export function matchesShared(r: SharedRepo, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || [r.key, r.packageType, r.owner].some((v) => v?.toLowerCase().includes(q));
}

// --- unassigned ---

/** Repository kinds of the Unassigned tab. */
export const REPO_KINDS = ["local", "remote", "virtual", "federated", "releaseBundles"] as const;
export type RepoKind = (typeof REPO_KINDS)[number];

/** The kind of a storage-summary type (`local`, `release_bundles`, …); `undefined` when unknown. */
export function repoKindOf(type: string): RepoKind | undefined {
  const t = type.toLowerCase().replace(/[^a-z]/g, "");
  if (t.startsWith("releasebundle")) return "releaseBundles";
  return (REPO_KINDS as readonly string[]).includes(t) ? (t as RepoKind) : undefined;
}

export const isRepoKind = (v: string | null): v is RepoKind => !!v && (REPO_KINDS as readonly string[]).includes(v);

/** Repositories without a project (a failed lookup is not "without"), optionally of one kind, sorted by key. */
export function unassignedRepos(data: ProjectRepositories | undefined, kind?: RepoKind): RepoUsage[] {
  const failed = new Set(data?.failed ?? []);
  return (data?.repos ?? [])
    .filter((r) => !r.project && !failed.has(r.key) && (!kind || repoKindOf(r.type) === kind))
    .sort((a, b) => a.key.localeCompare(b.key));
}

/** Count of unassigned repositories per kind. */
export function unassignedCounts(data: ProjectRepositories | undefined): Record<RepoKind | "all", number> {
  const all = unassignedRepos(data);
  const out = { all: all.length } as Record<RepoKind | "all", number>;
  for (const k of REPO_KINDS) out[k] = all.filter((r) => repoKindOf(r.type) === k).length;
  return out;
}

// --- Project sharing draft ---

export type SharingDraft = {
  permission: SharePermission;
  /** Share with every project (but the owner) or only the picked ones. */
  scope: "all" | "some";
  projects: string[];
};

/** The draft as the repository is shared now: the picked projects and the permission most of them have. */
export function sharingDraftOf(current: Consumer[], targets: string[]): SharingDraft {
  const annotate = current.filter((c) => c.permission === "annotate").length;
  const everywhere = targets.length > 0 && targets.every((p) => current.some((c) => c.project === p));
  return {
    permission: current.length && annotate * 2 >= current.length ? "annotate" : "read",
    scope: everywhere ? "all" : "some",
    projects: current.map((c) => c.project).sort(),
  };
}

export function toggleProject(list: string[], project: string, on: boolean): string[] {
  const rest = list.filter((p) => p !== project);
  return on ? [...rest, project].sort() : rest;
}

/** Projects the repository can be shared with: every project but its owner, sorted. */
export const sharingTargets = (projects: string[], owner: string | undefined) => projects.filter((p) => p !== owner).sort();

/** The projects the draft shares with. */
export const draftProjects = (d: SharingDraft, targets: string[]) => (d.scope === "all" ? targets : d.projects.filter((p) => targets.includes(p)));

/** "required": no project picked while the repository is shared with none (nothing to share and nothing to stop). */
export function sharingProblem(d: SharingDraft, targets: string[], current: Consumer[]): "required" | "noTargets" | undefined {
  if (!targets.length) return "noTargets";
  if (!draftProjects(d, targets).length && !current.length) return "required";
  return undefined;
}

export type SharingCall = { kind: "share"; project: string; readOnly: boolean } | { kind: "unshare"; project: string };

/** The calls that take the repository from `current` to the draft: shares (new or with another permission) first, then unshares. */
export function sharingCalls(d: SharingDraft, targets: string[], current: Consumer[]): SharingCall[] {
  const wanted = draftProjects(d, targets);
  const shares = wanted
    .filter((p) => current.find((c) => c.project === p)?.permission !== d.permission)
    .map((project): SharingCall => ({ kind: "share", project, readOnly: d.permission === "read" }));
  const unshares = current.filter((c) => !wanted.includes(c.project)).map((c): SharingCall => ({ kind: "unshare", project: c.project }));
  return [...shares, ...unshares];
}
