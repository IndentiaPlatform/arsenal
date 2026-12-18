/**
 * Maintenance and backups (task 9.8): pure helpers.
 *
 * Read from the system configuration descriptor (XML):
 * - `<gcConfig><cronExp>`: garbage collection schedule;
 * - `<quotaConfig>` `enabled`, `diskSpaceLimitPercentage`, `diskSpaceWarningPercentage`;
 * - `<cleanupConfig><cronExp>`: cleanup of unused cached remote artifacts;
 * - `<virtualCacheCleanupConfig><cronExp>`: cleanup of virtual repository caches;
 * - `<backups><backup>` `key`, `enabled`, `cronExp`, `dir`, `retentionPeriodHours`,
 *   `createArchive`, `excludedRepositories/repositoryRef`, `excludeNewRepositories`,
 *   `excludeBuilds`, `sendMailOnError`.
 *
 * Saved as YAML merge patches (maps merge by key, `null` removes, lists replace).
 */
import type { PruneStatus, SystemTask } from "../api";
import type { MessageKey } from "../i18n/messages";
import { nameProblem, parseDescriptor, type NameProblem } from "../settings/configModel";
import { cronProblem } from "../repositories/replicationModel";
import { serverPathProblem, type PathProblem } from "../importexport/model";

const kids = (el: Element | undefined, name: string): Element[] => (el ? Array.from(el.children).filter((c) => c.localName === name) : []);
const kid = (el: Element | undefined, name: string) => kids(el, name)[0];
const text = (el: Element | undefined, name: string) => kid(el, name)?.textContent?.trim() ?? "";
const bool = (el: Element | undefined, name: string, fallback = false) => {
  const v = text(el, name).toLowerCase();
  return v === "" ? fallback : v === "true";
};
const int = (el: Element | undefined, name: string, fallback: number) => {
  const v = text(el, name);
  return /^\d+$/.test(v) ? Number(v) : fallback;
};

// --- maintenance settings ---

export type MaintenanceSettings = {
  gcCron: string;
  quotaEnabled: boolean;
  quotaLimit: number;
  quotaWarning: number;
  cleanupCron: string;
  virtualCleanupCron: string;
};

export const MAINTENANCE_DEFAULTS: MaintenanceSettings = {
  gcCron: "0 0 /4 * * ?",
  quotaEnabled: false,
  quotaLimit: 95,
  quotaWarning: 85,
  cleanupCron: "0 12 5 * * ?",
  virtualCleanupCron: "0 12 0 * * ?",
};

/** The maintenance settings of a descriptor (defaults where it has none); `undefined` when the text is not one. */
export function readMaintenance(xml: string | undefined): MaintenanceSettings | undefined {
  const root = parseDescriptor(xml);
  if (!root) return undefined;
  const d = MAINTENANCE_DEFAULTS;
  const quota = kid(root, "quotaConfig");
  return {
    gcCron: text(kid(root, "gcConfig"), "cronExp") || d.gcCron,
    quotaEnabled: bool(quota, "enabled"),
    quotaLimit: int(quota, "diskSpaceLimitPercentage", d.quotaLimit),
    quotaWarning: int(quota, "diskSpaceWarningPercentage", d.quotaWarning),
    cleanupCron: text(kid(root, "cleanupConfig"), "cronExp") || d.cleanupCron,
    virtualCleanupCron: text(kid(root, "virtualCacheCleanupConfig"), "cronExp") || d.virtualCleanupCron,
  };
}

/** What the form edits: percentages as typed text. */
export type MaintenanceDraft = Omit<MaintenanceSettings, "quotaLimit" | "quotaWarning"> & { quotaLimit: string; quotaWarning: string };

export const maintenanceDraft = (s: MaintenanceSettings): MaintenanceDraft => ({
  ...s,
  quotaLimit: String(s.quotaLimit),
  quotaWarning: String(s.quotaWarning),
});

export type MaintenanceField = "gcCron" | "cleanupCron" | "virtualCleanupCron" | "quotaLimit" | "quotaWarning";
export type MaintenanceProblem = "required" | "cron" | "percent" | "warningAboveLimit";
export const MAINTENANCE_PROBLEM_KEYS: Record<MaintenanceProblem, MessageKey> = {
  required: "maint.problem.required",
  cron: "repl.cron.invalid",
  percent: "maint.problem.percent",
  warningAboveLimit: "maint.problem.warning",
};

const percent = (v: string) => (/^\d+$/.test(v.trim()) && Number(v) >= 1 && Number(v) <= 100 ? Number(v) : undefined);

/** Why the draft cannot be saved, per field. The quota is only checked while it is on. */
export function maintenanceProblems(d: MaintenanceDraft): Partial<Record<MaintenanceField, MaintenanceProblem>> {
  const out: Partial<Record<MaintenanceField, MaintenanceProblem>> = {};
  for (const f of ["gcCron", "cleanupCron", "virtualCleanupCron"] as const) {
    const p = cronProblem(d[f]);
    if (p) out[f] = p === "required" ? "required" : "cron";
  }
  if (d.quotaEnabled) {
    const limit = percent(d.quotaLimit);
    const warning = percent(d.quotaWarning);
    if (limit === undefined) out.quotaLimit = "percent";
    if (warning === undefined) out.quotaWarning = "percent";
    else if (limit !== undefined && warning >= limit) out.quotaWarning = "warningAboveLimit";
  }
  return out;
}

/** The merge patch for the changes from `stored` to `draft`, or `undefined` when nothing changed. */
export function maintenancePatch(stored: MaintenanceSettings, d: MaintenanceDraft): Record<string, unknown> | undefined {
  const out: Record<string, unknown> = {};
  const cron = (section: string, before: string, after: string) => {
    if (before !== after.trim()) out[section] = { cronExp: after.trim() };
  };
  cron("gcConfig", stored.gcCron, d.gcCron);
  cron("cleanupConfig", stored.cleanupCron, d.cleanupCron);
  cron("virtualCacheCleanupConfig", stored.virtualCleanupCron, d.virtualCleanupCron);
  const quota: Record<string, unknown> = {};
  if (stored.quotaEnabled !== d.quotaEnabled) quota.enabled = d.quotaEnabled;
  // Percentages only travel while the quota is on (a switched-off draft may hold anything).
  if (d.quotaEnabled) {
    if (stored.quotaLimit !== Number(d.quotaLimit.trim())) quota.diskSpaceLimitPercentage = Number(d.quotaLimit.trim());
    if (stored.quotaWarning !== Number(d.quotaWarning.trim())) quota.diskSpaceWarningPercentage = Number(d.quotaWarning.trim());
  }
  if (Object.keys(quota).length > 0) out.quotaConfig = quota;
  return Object.keys(out).length > 0 ? out : undefined;
}

// --- pruning ---

export type PruneState = "idle" | "running" | "stopping" | "finished" | "stopped" | "failed";

export function pruneState(s: PruneStatus | undefined): PruneState {
  const v = String(s?.status ?? s?.state ?? "").toLowerCase();
  if (v === "running" || v === "started" || v === "in_progress") return "running";
  if (v === "stopping") return "stopping";
  if (v === "finished" || v === "done" || v === "completed") return "finished";
  if (v === "stopped" || v === "canceled" || v === "cancelled") return "stopped";
  if (v === "failed" || v === "error") return "failed";
  return "idle";
}

export const pruneActive = (s: PruneState) => s === "running" || s === "stopping";

// --- tasks ---

/** Maintenance work among the server's background tasks. */
export const isMaintenanceTask = (t: SystemTask) => /garbage|\bgc\b|prune|optimi[sz]|cleanup|backup|quota/i.test(`${t.type} ${t.description ?? ""}`);

/** Imports and exports of the whole system among the server's background tasks. */
export const isSystemTransferTask = (t: SystemTask) => /system.*(import|export)|(import|export).*system/i.test(`${t.type} ${t.description ?? ""}`);

// --- backups ---

export type Backup = {
  key: string;
  enabled: boolean;
  cronExp: string;
  dir: string;
  /** 0 = incremental: one copy kept up to date. */
  retentionPeriodHours: number;
  createArchive: boolean;
  excludedRepositories: string[];
  excludeNewRepositories: boolean;
  excludeBuilds: boolean;
  sendMailOnError: boolean;
};

export function readBackups(xml: string | undefined): Backup[] | undefined {
  const root = parseDescriptor(xml);
  if (!root) return undefined;
  return kids(kid(root, "backups"), "backup").map((b) => ({
    key: text(b, "key"),
    enabled: bool(b, "enabled", true),
    cronExp: text(b, "cronExp"),
    dir: text(b, "dir"),
    retentionPeriodHours: int(b, "retentionPeriodHours", 168),
    createArchive: bool(b, "createArchive"),
    excludedRepositories: kids(kid(b, "excludedRepositories"), "repositoryRef")
      .map((r) => r.textContent?.trim() ?? "")
      .filter(Boolean),
    excludeNewRepositories: bool(b, "excludeNewRepositories"),
    excludeBuilds: bool(b, "excludeBuilds"),
    sendMailOnError: bool(b, "sendMailOnError", true),
  }));
}

/**
 * What the dialog edits. Repositories are chosen positively: **every
 * repository** (nothing excluded, new ones included) or a selection (the rest
 * excluded, new ones left out until added).
 */
export type BackupDraft = {
  key: string;
  enabled: boolean;
  cronExp: string;
  dir: string;
  retentionHours: string;
  createArchive: boolean;
  allRepositories: boolean;
  included: string[];
  excludeBuilds: boolean;
  sendMailOnError: boolean;
};

export const DEFAULT_BACKUP_CRON = "0 0 2 * * ?";

export function backupDraft(b: Backup | undefined, repoKeys: string[]): BackupDraft {
  if (!b)
    return {
      key: "",
      enabled: true,
      cronExp: DEFAULT_BACKUP_CRON,
      dir: "",
      retentionHours: "168",
      createArchive: false,
      allRepositories: true,
      included: [],
      excludeBuilds: false,
      sendMailOnError: true,
    };
  const all = b.excludedRepositories.length === 0 && !b.excludeNewRepositories;
  return {
    key: b.key,
    enabled: b.enabled,
    cronExp: b.cronExp,
    dir: b.dir,
    retentionHours: String(b.retentionPeriodHours),
    createArchive: b.createArchive,
    allRepositories: all,
    included: all ? [] : repoKeys.filter((k) => !b.excludedRepositories.includes(k)),
    excludeBuilds: b.excludeBuilds,
    sendMailOnError: b.sendMailOnError,
  };
}

export type BackupProblems = {
  key?: NameProblem;
  cronExp?: "required" | "invalid";
  dir?: PathProblem;
  retentionHours?: "number" | "archiveIncremental";
  included?: "none";
};

export function backupProblems(d: BackupDraft, others: string[]): BackupProblems {
  const out: BackupProblems = {};
  const key = nameProblem(d.key, others);
  if (key) out.key = key;
  const cron = cronProblem(d.cronExp);
  if (cron) out.cronExp = cron;
  const dir = serverPathProblem(d.dir);
  if (dir) out.dir = dir;
  const r = d.retentionHours.trim();
  if (!/^\d+$/.test(r)) out.retentionHours = "number";
  else if (Number(r) === 0 && d.createArchive) out.retentionHours = "archiveIncremental";
  if (!d.allRepositories && d.included.length === 0) out.included = "none";
  return out;
}

export const backupInvalid = (p: BackupProblems) => Object.values(p).some(Boolean);

export const BACKUP_PROBLEM_KEYS = {
  cronExp: { required: "repl.cron.required", invalid: "repl.cron.invalid" },
  dir: {
    required: "transfer.path.required",
    absolute: "transfer.path.absolute",
    parent: "transfer.path.parent",
  },
  retentionHours: {
    number: "backups.problem.retention",
    archiveIncremental: "backups.problem.archiveIncremental",
  },
  included: { none: "backups.problem.included" },
} as const satisfies Record<Exclude<keyof BackupProblems, "key">, Record<string, MessageKey>>;

/** The full descriptor entry of a draft. */
export function backupFromDraft(d: BackupDraft, repoKeys: string[]): Backup {
  return {
    key: d.key.trim(),
    enabled: d.enabled,
    cronExp: d.cronExp.trim(),
    dir: d.dir.trim(),
    retentionPeriodHours: Number(d.retentionHours.trim()),
    createArchive: d.createArchive,
    excludedRepositories: d.allRepositories ? [] : repoKeys.filter((k) => !d.included.includes(k)),
    excludeNewRepositories: !d.allRepositories,
    excludeBuilds: d.excludeBuilds,
    sendMailOnError: d.sendMailOnError,
  };
}

/** `backups: {<key>: {...}}` with the whole entry (the list of excluded repositories replaces the stored one). */
export function backupPatch(d: BackupDraft, repoKeys: string[]): Record<string, unknown> {
  const { key, ...rest } = backupFromDraft(d, repoKeys);
  return { backups: { [key]: rest } };
}

export const removeBackupPatch = (key: string) => ({
  backups: { [key]: null },
});
