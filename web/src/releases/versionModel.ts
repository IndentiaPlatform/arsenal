/** Pure helpers of the release bundle version page (task 8.3). */
import type { ActivityStatus } from "@indentia/ui/ops/data";
import type { PromotionEvaluation, PromotionRecord, ReleaseBundleArtifact, ReleaseBundleVersion } from "../api/types";

export const VERSION_TABS = ["timeline", "content", "graph", "spec", "properties", "evidence"] as const;
export type VersionTab = (typeof VERSION_TABS)[number];
/** A received version has no graph and no creation spec of its own. */
export const RECEIVED_TABS: VersionTab[] = ["timeline", "content", "evidence", "properties"];

export const tabsOf = (received: boolean): readonly VersionTab[] => (received ? RECEIVED_TABS : VERSION_TABS);

/** The tab of `?tab=`; unknown or unavailable ones fall back to the timeline. */
export const versionTab = (raw: string | null, received: boolean): VersionTab =>
  (tabsOf(received) as readonly string[]).includes(raw ?? "") ? (raw as VersionTab) : "timeline";

export const isReceived = (v: Pick<ReleaseBundleVersion, "origin"> | undefined) => v?.origin === "received";

export type TimelineEvent = {
  id: string;
  kind: "created" | "promotion" | "rollback" | "exported" | "exportDeleted";
  time?: string;
  by?: string;
  status?: string;
  /** Stage the version moved to (promotion) or back to (rollback). */
  target?: string;
  /** Stage the version moved from. */
  source?: string;
  comment?: string;
  evaluations: PromotionEvaluation[];
  evidenceId?: string;
  messages: string[];
  /** An export whose archive was deleted afterwards (task 8.5). */
  archiveDeleted?: boolean;
};

const millis = (time: string | undefined) => Date.parse(time ?? "") || 0;

const textsOf = (list: { text?: string; message?: string }[] | undefined) =>
  (list ?? []).map((m) => m?.text || m?.message || "").filter(Boolean);

/** The creation of the version and every promotion and rollback, newest first. */
export function timelineEvents(
  version: ReleaseBundleVersion,
  promotions: PromotionRecord[],
  creationMessages: string[] = [],
  extra: TimelineEvent[] = [],
): TimelineEvent[] {
  const created: TimelineEvent = {
    id: "created",
    kind: "created",
    time: version.created,
    by: version.created_by,
    status: version.status,
    evaluations: [],
    messages: creationMessages,
  };
  const moves = promotions.map(
    (p, i): TimelineEvent => ({
      id: `promotion-${i}`,
      kind: (p.type ?? "").toUpperCase() === "ROLLBACK" ? "rollback" : "promotion",
      time: p.created ?? (p.created_millis ? new Date(p.created_millis).toISOString() : undefined),
      by: p.created_by,
      status: p.status,
      target: p.environment || undefined,
      source: p.source_environment || undefined,
      comment: p.comment || undefined,
      evaluations: (p.evaluations ?? []).filter((e) => e?.name),
      evidenceId: p.evidence_id || undefined,
      messages: textsOf(p.messages),
    }),
  );
  // Newest first; at equal times the later record (and creation last).
  return [created, ...moves, ...extra]
    .map((e, i) => ({ e, i }))
    .sort((a, b) => millis(b.e.time) - millis(a.e.time) || b.i - a.i)
    .map(({ e }) => e);
}

/** Dot colour of an event in the activity feed. */
export function activityStatus(status: string | undefined): ActivityStatus {
  switch ((status ?? "").toUpperCase()) {
    case "FAILED":
    case "REJECTED":
      return "error";
    case "PROCESSING":
    case "STARTED":
    case "DELETING":
      return "running";
    case "PENDING":
      return "queued";
    default:
      return "done";
  }
}

/** A gate decision counts as passed unless it says otherwise. */
export const gatePassed = (e: PromotionEvaluation) => !/^(fail|failed|deny|denied|block|blocked|reject|rejected)$/i.test(e.decision ?? "");

export type ContentSource = { kind: "build"; name: string; number: string } | { kind: "bundle"; name: string; version: string } | { kind: "direct" };

export const sourceOf = (a: ReleaseBundleArtifact): ContentSource =>
  a.source_build?.name
    ? { kind: "build", name: a.source_build.name, number: String(a.source_build.number ?? "") }
    : a.source_release_bundle?.name
      ? { kind: "bundle", name: a.source_release_bundle.name, version: String(a.source_release_bundle.version ?? "") }
      : { kind: "direct" };

const sourceKey = (s: ContentSource) => (s.kind === "build" ? `build:${s.name}/${s.number}` : s.kind === "bundle" ? `bundle:${s.name}/${s.version}` : "direct");

/** Last path segment. */
export const fileName = (path: string) => path.split("/").filter(Boolean).pop() ?? path;

export type Releasable = {
  id: string;
  /** Package name, else the file name. */
  name: string;
  version?: string;
  type?: string;
  source: ContentSource;
  files: ReleaseBundleArtifact[];
  evidence: number;
  verified: boolean;
};

/**
 * The releasables of a version: the files of one package version (from one
 * source) together, files without a package each on their own; by name.
 */
export function releasables(artifacts: ReleaseBundleArtifact[]): Releasable[] {
  const map = new Map<string, Releasable>();
  for (const a of artifacts) {
    if (!a?.path) continue;
    const source = sourceOf(a);
    const pkg = a.package_name ? `${a.package_type ?? ""}:${a.package_name}@${a.package_version ?? ""}` : `file:${a.path}`;
    const id = `${sourceKey(source)}|${pkg}`;
    let r = map.get(id);
    if (!r) {
      r = {
        id,
        name: a.package_name || fileName(a.path),
        version: a.package_name ? a.package_version || undefined : undefined,
        type: a.package_type || undefined,
        source,
        files: [],
        evidence: 0,
        verified: true,
      };
      map.set(id, r);
    }
    r.files.push(a);
    const n = a.evidence_count ?? 0;
    r.evidence += n;
    if (n > 0 && !a.evidence_verified) r.verified = false;
  }
  return [...map.values()]
    .map((r) => (r.evidence ? r : { ...r, verified: false }))
    .sort((a, b) => a.name.localeCompare(b.name) || (a.version ?? "").localeCompare(b.version ?? "", undefined, { numeric: true }));
}

/** Case-insensitive search on name, version, type and source. */
export const matchesReleasable = (r: Releasable, q: string) => {
  const n = q.trim().toLowerCase();
  const src = r.source.kind === "build" ? `${r.source.name} ${r.source.number}` : r.source.kind === "bundle" ? `${r.source.name} ${r.source.version}` : "";
  return [r.name, r.version, r.type, src].some((s) => (s ?? "").toLowerCase().includes(n));
};

export type GraphNode = {
  id: string;
  kind: "bundle" | "build" | "source-bundle" | "direct" | "package" | "evidence";
  label: string;
  source?: ContentSource;
  evidence?: number;
  verified?: boolean;
  /** Evidence nodes: the file (or the folder of the files) the evidence is attached to, for the Evidence tab filter. */
  subject?: string;
  /** Evidence nodes: the releasable's label. */
  owner?: string;
  children: GraphNode[];
};

/** The path the evidence of a releasable's files sits under: the one file with evidence, else their common folder. */
export function evidenceSubject(files: ReleaseBundleArtifact[]): string | undefined {
  const paths = files.filter((f) => (f.evidence_count ?? 0) > 0 && f.path).map((f) => f.path.replace(/^\/+/, ""));
  if (paths.length === 0) return undefined;
  if (paths.length === 1) return paths[0];
  const split = paths.map((p) => p.split("/").slice(0, -1));
  const common: string[] = [];
  for (let i = 0; split.every((s) => i < s.length && s[i] === split[0]![i]); i++) common.push(split[0]![i]!);
  return common.length ? common.join("/") : undefined;
}

/** The content graph as a tree: bundle → sources (build runs, bundles, direct files) → releasables → evidence. */
export function contentGraph(name: string, version: string, items: Releasable[]): GraphNode {
  const sources = new Map<string, GraphNode>();
  for (const r of items) {
    const key = sourceKey(r.source);
    let node = sources.get(key);
    if (!node) {
      const s = r.source;
      node = {
        id: key,
        kind: s.kind === "build" ? "build" : s.kind === "bundle" ? "source-bundle" : "direct",
        label: s.kind === "build" ? `${s.name} #${s.number}` : s.kind === "bundle" ? `${s.name} ${s.version}` : "",
        source: s,
        children: [],
      };
      sources.set(key, node);
    }
    const label = r.version ? `${r.name} ${r.version}` : r.name;
    node.children.push({
      id: r.id,
      kind: "package",
      label,
      evidence: r.evidence,
      verified: r.verified,
      children: r.evidence
        ? [{ id: `${r.id}|evidence`, kind: "evidence", label: "", evidence: r.evidence, verified: r.verified, subject: evidenceSubject(r.files), owner: label, children: [] }]
        : [],
    });
  }
  const order = { build: 0, "source-bundle": 1, direct: 2 } as Record<string, number>;
  return {
    id: "bundle",
    kind: "bundle",
    label: `${name} ${version}`,
    children: [...sources.values()].sort((a, b) => order[a.kind] - order[b.kind] || a.label.localeCompare(b.label)),
  };
}

/** The creation request of a version, as it was sent. */
export const specOf = (v: ReleaseBundleVersion) => ({
  release_bundle_name: v.release_bundle_name,
  release_bundle_version: v.release_bundle_version,
  ...(v.project_key ? { project: v.project_key } : {}),
  source_type: v.source_type,
  source: v.source ?? {},
});

/** Longer specs are offered as a download only. */
export const SPEC_MAX_LINES = 3000;

export type TagProblem = "length" | "spaces" | undefined;
export const TAG_MAX = 128;
/** An empty tag removes the tag; otherwise at most 128 characters without spaces. */
export function tagProblem(tag: string): TagProblem {
  const t = tag.trim();
  if (t.length > TAG_MAX) return "length";
  return /\s/.test(t) ? "spaces" : undefined;
}
