/**
 * Projects (task 6.1): storage usage per project repository, quota status,
 * and the create / edit-settings draft with its checks and request bodies.
 */
import type { Project, ProjectAdminPrivileges, ProjectBody, StorageInfo } from "../api/types";

// --- storage ---

const UNITS: Record<string, number> = { b: 1, byte: 1, bytes: 1, kb: 1024, mb: 1024 ** 2, gb: 1024 ** 3, tb: 1024 ** 4, pb: 1024 ** 5 };

/** Bytes of a human size such as "3.4 MB" or "512 bytes" (comma decimals too); `undefined` when unreadable. */
export function parseSize(text: string | undefined): number | undefined {
  const m = /^\s*([\d.,]+)\s*([a-z]*)\s*$/i.exec(text ?? "");
  if (!m) return undefined;
  const n = Number(m[1].replace(",", "."));
  const unit = UNITS[(m[2] || "b").toLowerCase()];
  return Number.isFinite(n) && unit ? Math.round(n * unit) : undefined;
}

export type RepoUsage = {
  key: string;
  /** `local`, `remote`, … (lower case), or "" when not given. */
  type: string;
  packageType: string;
  /** `undefined` when the size could not be read. */
  bytes?: number;
  files: number;
  /** Project the repository is assigned to; filled in by the lookup. */
  project?: string;
};

/** Rows of the storage summary that are not a repository. */
const NOT_REPOSITORIES = new Set(["TOTAL", "auto-trashcan"]);

/**
 * A remote repository's cache is listed as `<remote>-cache` of type CACHE:
 * the cache belongs to the remote, which is the repository a project holds.
 */
function ownerOf(key: string, type: string): { key: string; type: string } {
  return type === "cache" && key.endsWith("-cache") ? { key: key.slice(0, -"-cache".length), type: "remote" } : { key, type };
}

export function repositoryUsages(info: StorageInfo | undefined): RepoUsage[] {
  return (info?.repositoriesSummaryList ?? [])
    .filter((r) => r?.repoKey && !NOT_REPOSITORIES.has(r.repoKey) && r.repoType?.toUpperCase() !== "NA")
    .map((r) => ({
      ...ownerOf(r.repoKey, (r.repoType ?? "").toLowerCase()),
      packageType: (r.packageType ?? "").toLowerCase(),
      bytes: typeof r.usedSpaceInBytes === "number" ? r.usedSpaceInBytes : parseSize(r.usedSpace),
      files: Number(r.filesCount ?? 0) || 0,
    }))
    .sort((a, b) => a.key.localeCompare(b.key));
}

export type ProjectRepositories = { repos: RepoUsage[]; failed: string[] };

export type ProjectUsage = { repos: RepoUsage[]; bytes: number; files: number };

/** The repositories assigned to `key`, largest first, with their total size. */
export function projectUsage(data: ProjectRepositories | undefined, key: string): ProjectUsage {
  const repos = (data?.repos ?? []).filter((r) => r.project === key).sort((a, b) => (b.bytes ?? 0) - (a.bytes ?? 0) || a.key.localeCompare(b.key));
  return { repos, bytes: repos.reduce((s, r) => s + (r.bytes ?? 0), 0), files: repos.reduce((s, r) => s + r.files, 0) };
}

// --- quota ---

/** The project's quota in bytes; `undefined` when it has none. */
export const quotaOf = (p: Pick<Project, "storage_quota_bytes">): number | undefined =>
  typeof p.storage_quota_bytes === "number" && p.storage_quota_bytes > 0 ? p.storage_quota_bytes : undefined;

export type QuotaKind = "none" | "ok" | "near" | "over";
/** From this share of the quota on, a project is near its quota. */
export const NEAR_QUOTA = 80;

export function quotaStatus(used: number, quota: number | undefined): { kind: QuotaKind; percent: number } {
  if (!quota) return { kind: "none", percent: 0 };
  const percent = Math.round((used / quota) * 100);
  return { kind: used >= quota ? "over" : percent >= NEAR_QUOTA ? "near" : "ok", percent };
}

// --- list ---

export const projectName = (p: Project) => p.display_name?.trim() || p.project_key;

/** Partial, case-insensitive match on key, name or description. */
export function matchesProject(p: Project, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return [p.project_key, p.display_name, p.description].some((v) => v?.toLowerCase().includes(q));
}

export const PRIVILEGES = ["manage_members", "manage_resources", "index_resources"] as const;
export type Privilege = (typeof PRIVILEGES)[number];

export const privilegesOf = (p: Project): Privilege[] => PRIVILEGES.filter((k) => p.admin_privileges?.[k] === true);

// --- draft ---

export type ProjectDraft = {
  name: string;
  key: string;
  /** The key was typed, so it no longer follows the name. */
  keyEdited: boolean;
  description: string;
  /** Quota in GB as typed; "" = no quota. */
  quotaGb: string;
  privileges: Record<Privilege, boolean>;
};

export const KEY_PATTERN = /^[a-z][a-z0-9]{1,31}$/;
const GB = 1024 ** 3;
/** Largest quota accepted, in GB (1 PB). */
export const MAX_QUOTA_GB = 1024 * 1024;

export const emptyProjectDraft = (): ProjectDraft => ({
  name: "",
  key: "",
  keyEdited: false,
  description: "",
  quotaGb: "",
  privileges: { manage_members: true, manage_resources: true, index_resources: false },
});

/** A key proposed from the name: lower-case letters and digits, starting with a letter, at most 32. */
export function keyFromName(name: string): string {
  return name
    .toLowerCase()
    .replace(/[^a-z0-9]/g, "")
    .replace(/^[0-9]+/, "")
    .slice(0, 32);
}

/** GB with at most six decimals, without trailing zeros (small quotas stay above 0). */
const gbText = (bytes: number) => String(Math.round((bytes / GB) * 1e6) / 1e6);
const quotaText = (quotaGb: string) => quotaGb.trim().replace(",", ".");

export function projectDraftOf(p: Project): ProjectDraft {
  const quota = quotaOf(p);
  return {
    name: p.display_name ?? "",
    key: p.project_key,
    keyEdited: true,
    description: p.description ?? "",
    quotaGb: quota ? gbText(quota) : "",
    privileges: Object.fromEntries(PRIVILEGES.map((k) => [k, p.admin_privileges?.[k] === true])) as Record<Privilege, boolean>,
  };
}

/** The draft with a new name; the key follows the name until it was typed. */
export function withName(d: ProjectDraft, name: string): ProjectDraft {
  return { ...d, name, key: d.keyEdited ? d.key : keyFromName(name) };
}

export type ProjectProblems = Partial<Record<"name" | "key" | "quota", "required" | "invalid" | "taken" | "tooLarge">>;

/** `existing`: projects already there (keys and names are unique), not counting the one being edited. */
export function projectProblems(d: ProjectDraft, creating: boolean, existing: Project[] = []): ProjectProblems {
  const out: ProjectProblems = {};
  const name = d.name.trim();
  if (!name) out.name = "required";
  else if (existing.some((p) => p.display_name?.trim().toLowerCase() === name.toLowerCase())) out.name = "taken";
  if (creating) {
    if (!d.key) out.key = "required";
    else if (!KEY_PATTERN.test(d.key)) out.key = "invalid";
    else if (existing.some((p) => p.project_key === d.key)) out.key = "taken";
  }
  const q = quotaText(d.quotaGb);
  if (q) {
    if (!/^\d+(\.\d+)?$/.test(q) || Number(q) <= 0) out.quota = "invalid";
    else if (Number(q) > MAX_QUOTA_GB) out.quota = "tooLarge";
  }
  return out;
}

/** Quota in bytes; `-1` = no quota. */
export function quotaBytes(quotaGb: string): number {
  const q = quotaText(quotaGb);
  return q ? Math.round(Number(q) * GB) : -1;
}

const privilegesBody = (d: ProjectDraft): ProjectAdminPrivileges => ({ ...d.privileges });

/** `POST /access/api/v1/projects` body. */
export function projectBody(d: ProjectDraft): ProjectBody {
  return {
    project_key: d.key,
    display_name: d.name.trim(),
    description: d.description.trim(),
    admin_privileges: privilegesBody(d),
    storage_quota_bytes: quotaBytes(d.quotaGb),
  };
}

/** Only the fields that changed, for `PUT /access/api/v1/projects/{key}`; empty when nothing changed. */
export function projectChanges(before: ProjectDraft, after: ProjectDraft): ProjectBody {
  const out: ProjectBody = {};
  if (before.name.trim() !== after.name.trim()) out.display_name = after.name.trim();
  if (before.description.trim() !== after.description.trim()) out.description = after.description.trim();
  // An untouched quota is kept as it was, even when its GB text is rounded.
  if (quotaText(before.quotaGb) !== quotaText(after.quotaGb) && quotaBytes(before.quotaGb) !== quotaBytes(after.quotaGb)) out.storage_quota_bytes = quotaBytes(after.quotaGb);
  if (PRIVILEGES.some((k) => before.privileges[k] !== after.privileges[k])) out.admin_privileges = privilegesBody(after);
  return out;
}
