/**
 * Repository administration list (task 3.1): rows joined from the list call,
 * the full configurations, the v3 list (last activity) and the storage summary
 * (files and size), plus the "Recently viewed" store and the "Inactive" rules.
 */
import type { RepoClass, RepositoryConfig, RepositoryConfigurations, RepositorySummary, RepositoryV3 } from "../api/types";
import type { RepoUsage } from "../projects/model";

export const CLASSES: RepoClass[] = ["local", "remote", "virtual", "federated"];
export type RepoView = "all" | RepoClass | "recent" | "inactive";
export const VIEWS: RepoView[] = ["all", ...CLASSES, "recent", "inactive"];
export const isView = (v: string | null): v is RepoView => VIEWS.includes(v as RepoView);

export type MultiSite = "federation" | "replication" | "both";
export type InactiveReason = "resolutionOff" | "offline" | "syncPaused";

export type RepoRow = {
  key: string;
  rclass: RepoClass;
  packageType: string;
  description?: string;
  projectKey?: string;
  lastActivity?: string;
  /** Files in the repository, from the storage summary; `undefined` until it is known. */
  files?: number;
  /** Sum of the sizes of those files: a blob that several paths share counts once per path. */
  bytes?: number;
  multiSite?: MultiSite;
  inactive: InactiveReason[];
};

const asClass = (type: string): RepoClass => {
  const c = type.toLowerCase();
  return (CLASSES as string[]).includes(c) ? (c as RepoClass) : "local";
};

/** Federation (a federated repository), Replication (replication targets) or Both. */
export function multiSiteOf(config: RepositoryConfig | undefined): MultiSite | undefined {
  if (!config) return undefined;
  const fed = config.rclass === "federated";
  const rep = Array.isArray(config.replications) && config.replications.length > 0;
  if (fed && rep) return "both";
  if (fed) return "federation";
  return rep ? "replication" : undefined;
}

/** Why a repository counts as inactive: resolution off, an offline remote, or a federation with a paused member. */
export function inactiveReasons(config: RepositoryConfig | undefined): InactiveReason[] {
  if (!config) return [];
  const out: InactiveReason[] = [];
  if (config.blackedOut) out.push("resolutionOff");
  if (config.rclass === "remote" && config.offline) out.push("offline");
  if (config.rclass === "federated" && (config.members ?? []).some((m) => m.enabled === false)) out.push("syncPaused");
  return out;
}

/** Configs keyed by repository key. */
export function configIndex(configs: RepositoryConfigurations | undefined): Map<string, RepositoryConfig> {
  const m = new Map<string, RepositoryConfig>();
  for (const list of Object.values(configs ?? {})) for (const c of list ?? []) m.set(c.key, c);
  return m;
}

/** Files and bytes of one repository, from the storage rollup or the storage summary. */
export type Usage = Pick<RepoUsage, "key" | "files" | "bytes">;

export function buildRows(
  list: RepositorySummary[],
  configs: Map<string, RepositoryConfig>,
  activity: RepositoryV3[] | undefined,
  usage?: Usage[],
): RepoRow[] {
  const last = new Map((activity ?? []).map((a) => [a.key, a.lastActivity]));
  const used = new Map((usage ?? []).map((u) => [u.key, u]));
  return list.map((r) => {
    const c = configs.get(r.key);
    return {
      key: r.key,
      rclass: c?.rclass ?? asClass(r.type),
      packageType: r.packageType,
      description: r.description || c?.description || undefined,
      projectKey: c?.projectKey,
      lastActivity: last.get(r.key),
      files: used.get(r.key)?.files,
      bytes: used.get(r.key)?.bytes,
      multiSite: multiSiteOf(c),
      inactive: inactiveReasons(c),
    };
  });
}

/** Rows of a view (the class tabs are already filtered by the server). */
export function rowsForView(rows: RepoRow[], view: RepoView, recent: string[]): RepoRow[] {
  if (view === "inactive") return rows.filter((r) => r.inactive.length > 0);
  if (view === "recent") {
    const byKey = new Map(rows.map((r) => [r.key, r]));
    return recent.flatMap((k) => byKey.get(k) ?? []);
  }
  return rows;
}

// --- Recently viewed: the 20 repositories most recently created or opened for editing, kept on the device ---

export const RECENT_KEY = "arsenal.repositories.recent";
export const RECENT_MAX = 20;

export function readRecentRepos(): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string").slice(0, RECENT_MAX) : [];
  } catch {
    return [];
  }
}

/** Put `key` first in the recently viewed list (on create and on opening the editor). */
export function recordRecentRepo(key: string): string[] {
  const next = [key, ...readRecentRepos().filter((k) => k !== key)].slice(0, RECENT_MAX);
  localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  return next;
}

/** Editor route of a repository (task 3.2); `tab` opens one of its tabs. */
export const editUrl = (row: Pick<RepoRow, "key" | "rclass">, tab?: string) =>
  `/admin/repositories/${row.rclass}/${encodeURIComponent(row.key)}/edit${tab ? `?tab=${tab}` : ""}`;
