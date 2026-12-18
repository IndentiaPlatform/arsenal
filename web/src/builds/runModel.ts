/** Build run detail (task 7.2): reading a run's build-info for the tabs, the diff and the promotion form. */
import type { BuildDiff, BuildDiffEntry, BuildFile, BuildInfo, BuildIssue, BuildModule, BuildStatus, BuildVcs } from "../api/types";

/** `1h 2m 3s`, `4m 5s` or `6s`; undefined for an unknown duration. */
export function formatDuration(ms: number | undefined): string | undefined {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms < 0) return undefined;
  const total = Math.round(ms / 1000);
  const [h, m, s] = [Math.floor(total / 3600), Math.floor((total % 3600) / 60), total % 60];
  if (h) return `${h}h ${m}m ${s}s`;
  if (m) return `${m}m ${s}s`;
  return `${s}s`;
}

/** `name version` of an agent, if it has a name. */
export const agentLabel = (a: { name?: string; version?: string } | undefined) => (a?.name ? [a.name, a.version].filter(Boolean).join(" ") : undefined);

/** A web address that may be linked (http and https only). */
export const webLink = (url: string | undefined) => (url && /^https?:\/\//i.test(url) ? url : undefined);

export type ModuleRow = { id: string; type?: string; artifacts: BuildFile[]; dependencies: BuildFile[] };

/** The run's modules with their artifacts and dependencies (modules without an id get `#n`). */
export const moduleRows = (info: Pick<BuildInfo, "modules"> | undefined): ModuleRow[] =>
  (info?.modules ?? []).map((m: BuildModule, i) => ({
    id: m.id?.trim() || `#${i + 1}`,
    type: m.type,
    artifacts: m.artifacts ?? [],
    dependencies: m.dependencies ?? [],
  }));

export type Variable = { key: string; value: string };

const ENV = "buildInfo.env.";

/** The collected variables: environment ones (`buildInfo.env.*`, prefix removed) and system ones, by name. */
export function variables(info: Pick<BuildInfo, "properties"> | undefined): { env: Variable[]; system: Variable[] } {
  const all = Object.entries(info?.properties ?? {}).map(([key, value]) => ({ key, value: String(value ?? "") }));
  const byKey = (a: Variable, b: Variable) => a.key.localeCompare(b.key);
  return {
    env: all.filter((v) => v.key.startsWith(ENV)).map((v) => ({ key: v.key.slice(ENV.length), value: v.value })).sort(byKey),
    system: all.filter((v) => !v.key.startsWith(ENV)).sort(byKey),
  };
}

/** Partial, case-insensitive search in variable names and values. */
export const matchesVariable = (v: Variable, q: string) => {
  const n = q.trim().toLowerCase();
  return !n || v.key.toLowerCase().includes(n) || v.value.toLowerCase().includes(n);
};

/** VCS entries of the run; older build-info only has `vcsRevision`/`vcsUrl`. */
export function vcsEntries(info: Pick<BuildInfo, "vcs" | "vcsRevision" | "vcsUrl"> | undefined): BuildVcs[] {
  const list = (info?.vcs ?? []).filter((v) => v && (v.revision || v.url || v.branch || v.message));
  if (list.length) return list;
  return info?.vcsRevision || info?.vcsUrl ? [{ revision: info.vcsRevision, url: info.vcsUrl }] : [];
}

export const issueRows = (info: Pick<BuildInfo, "issues"> | undefined): BuildIssue[] => (info?.issues?.affectedIssues ?? []).filter((i) => i?.key);

/** Promotions with a status, newest first. */
export const releaseHistory = (info: Pick<BuildInfo, "statuses"> | undefined): BuildStatus[] =>
  [...(info?.statuses ?? [])].filter((s) => s?.status).sort((a, b) => (Date.parse(b.timestamp ?? "") || 0) - (Date.parse(a.timestamp ?? "") || 0));

export const DIFF_KINDS = ["artifacts", "dependencies", "properties"] as const;
export type DiffKind = (typeof DIFF_KINDS)[number];
export const DIFF_CHANGES = ["new", "updated", "removed"] as const;
export type DiffChange = (typeof DIFF_CHANGES)[number];
export type DiffRow = { id: string; change: DiffChange; label: string; before?: string; after?: string };

/** The changed entries of one kind (unchanged ones are left out). */
export function diffRows(diff: BuildDiff | undefined, kind: DiffKind): DiffRow[] {
  const group = diff?.[kind] ?? {};
  return DIFF_CHANGES.flatMap((change) =>
    (group[change] ?? []).map((e: BuildDiffEntry, i) => {
      const prop = kind === "properties";
      const label = (prop ? e.key : e.name) ?? e.key ?? e.name ?? "—";
      // `diff*` holds the other (older) run's side.
      const now = prop ? e.value : e.sha1;
      const then = prop ? e.diffValue : e.diffSha1;
      return {
        id: `${change}:${label}:${i}`,
        change,
        label,
        before: change === "new" ? undefined : (then ?? (change === "removed" ? now : undefined)),
        after: change === "removed" ? undefined : now,
      };
    }),
  );
}

/** Counts of new, updated and removed entries per kind. */
export const diffCounts = (diff: BuildDiff | undefined, kind: DiffKind) =>
  Object.fromEntries(DIFF_CHANGES.map((c) => [c, diff?.[kind]?.[c]?.length ?? 0])) as Record<DiffChange, number>;

/**
 * Where each published file is stored, by file name, from the build-artifacts
 * search (`<origin>/artifactory/<repo>/<path>`), so the tables can link to the tree.
 */
export function storedFiles(downloadUris: string[]): Map<string, { repo: string; path: string }> {
  const out = new Map<string, { repo: string; path: string }>();
  for (const uri of downloadUris) {
    let pathname: string;
    try {
      pathname = new URL(uri, "http://local").pathname;
    } catch {
      continue;
    }
    const rest = pathname.replace(/^.*?\/artifactory\//, "");
    const [repo, ...segs] = rest.split("/").map((s) => {
      try {
        return decodeURIComponent(s);
      } catch {
        return s;
      }
    });
    const file = segs[segs.length - 1];
    if (repo && file && !out.has(file)) out.set(file, { repo, path: segs.join("/") });
  }
  return out;
}

/** Where a file of the run is stored: its own repository and path, else the search's answer. */
export function fileLocation(file: BuildFile, stored: Map<string, { repo: string; path: string }>): { repo: string; path: string } | undefined {
  if (file.originalDeploymentRepo && file.path) return { repo: file.originalDeploymentRepo, path: file.path.replace(/^\/+/, "") };
  return file.name ? stored.get(file.name) : undefined;
}

export type PromoteDraft = {
  status: string;
  comment: string;
  sourceRepo: string;
  targetRepo: string;
  copy: boolean;
  artifacts: boolean;
  dependencies: boolean;
  dryRun: boolean;
};
export type PromoteProblems = { status?: "required"; targetRepo?: "invalid" | "required"; sourceRepo?: "invalid" };

/** A status is required; repositories are keys (no `/` or spaces); files are only copied or moved into a target. */
export function promoteProblems(d: PromoteDraft): PromoteProblems {
  const p: PromoteProblems = {};
  const key = /^[^\s/]+$/;
  if (!d.status.trim()) p.status = "required";
  if (d.targetRepo.trim() && !key.test(d.targetRepo.trim())) p.targetRepo = "invalid";
  else if (!d.targetRepo.trim() && (d.artifacts || d.dependencies)) p.targetRepo = "required";
  if (d.sourceRepo.trim() && !key.test(d.sourceRepo.trim())) p.sourceRepo = "invalid";
  return p;
}

/** The promotion request of a valid draft. */
export const promoteBody = (d: PromoteDraft) => ({
  status: d.status.trim(),
  comment: d.comment.trim() || undefined,
  dryRun: d.dryRun,
  sourceRepo: d.sourceRepo.trim() || undefined,
  targetRepo: d.targetRepo.trim() || undefined,
  copy: d.copy,
  artifacts: d.artifacts,
  dependencies: d.dependencies,
  failFast: true,
});

/** The tabs of a run page, in order (also the values of `?tab=`). */
export const RUN_TABS = ["modules", "environment", "vcs", "issues", "json", "diff", "history", "evidence"] as const;
export type RunTab = (typeof RUN_TABS)[number];
export const runTab = (raw: string | null): RunTab => (RUN_TABS as readonly string[]).includes(raw ?? "") ? (raw as RunTab) : "modules";
