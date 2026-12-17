/** Pure helpers of permission administration (task 5.3). */
import type { AccessPermission, PermissionResource, PermissionResourceType } from "../api/types";

export type ResourceType = PermissionResourceType;
export const RESOURCE_TYPES: ResourceType[] = ["artifact", "build", "release_bundle", "destination"];

export type Action = "READ" | "ANNOTATE" | "WRITE" | "DELETE" | "SCAN" | "MANAGE" | "DISTRIBUTE";

/** The actions a resource type offers, in the order of the matrix columns. */
export const ACTIONS: Record<ResourceType, Action[]> = {
  artifact: ["READ", "ANNOTATE", "WRITE", "DELETE", "SCAN", "MANAGE"],
  build: ["READ", "ANNOTATE", "WRITE", "DELETE", "MANAGE"],
  release_bundle: ["READ", "ANNOTATE", "WRITE", "DELETE", "SCAN", "MANAGE"],
  destination: ["DISTRIBUTE", "MANAGE"],
};

/** Actions that come with an action (besides `MANAGE`, which brings every action of its type). */
const IMPLIES: Record<Action, Action[]> = {
  READ: [],
  ANNOTATE: ["READ"],
  WRITE: ["ANNOTATE", "READ"],
  DELETE: ["WRITE", "ANNOTATE", "READ"],
  SCAN: ["READ"],
  MANAGE: [],
  DISTRIBUTE: [],
};

/** Repository pseudo-keys of the artifact resource. */
export const ANY_TARGETS = ["ANY", "ANY LOCAL", "ANY REMOTE"] as const;
/** Targets a resource type starts with when it is switched on. */
export const DEFAULT_TARGETS: Record<ResourceType, string[]> = {
  artifact: [],
  build: ["artifactory-build-info"],
  release_bundle: ["release-bundles-v2"],
  destination: [],
};
/** Destinations have no path patterns. */
export const hasPatterns = (type: ResourceType) => type !== "destination";

/** The effective actions: the given ones plus every action they bring, in matrix order. */
export function effectiveActions(type: ResourceType, actions: readonly string[]): Action[] {
  const offered = ACTIONS[type];
  const set = new Set<Action>();
  for (const a of actions) {
    if (!offered.includes(a as Action)) continue;
    set.add(a as Action);
    if (a === "MANAGE") offered.forEach((x) => set.add(x));
    IMPLIES[a as Action].forEach((x) => offered.includes(x) && set.add(x));
  }
  return offered.filter((a) => set.has(a));
}

/**
 * Tick or untick one action: ticking also ticks what it brings; unticking
 * also unticks every action that would bring it back.
 */
export function toggleAction(type: ResourceType, actions: readonly string[], action: Action, on: boolean): Action[] {
  if (on) return effectiveActions(type, [...actions, action]);
  const kept = actions.filter((a) => a !== action && !effectiveActions(type, [a]).includes(action));
  return effectiveActions(type, kept);
}

export type ResourceDraft = {
  enabled: boolean;
  targets: string[];
  include: string[];
  exclude: string[];
  /** The loaded targets had different patterns; saving gives them all the shown ones. */
  mixedPatterns: boolean;
};
export type PrincipalKind = "users" | "groups";
export type PrincipalDraft = { name: string; actions: Partial<Record<ResourceType, Action[]>> };
export type PermissionDraft = {
  name: string;
  resources: Record<ResourceType, ResourceDraft>;
  users: PrincipalDraft[];
  groups: PrincipalDraft[];
};

const offResource = (type: ResourceType): ResourceDraft => ({
  enabled: false,
  targets: [...DEFAULT_TARGETS[type]],
  include: ["**"],
  exclude: [],
  mixedPatterns: false,
});

export const emptyPermissionDraft = (): PermissionDraft => ({
  name: "",
  resources: {
    artifact: { ...offResource("artifact"), enabled: true },
    build: offResource("build"),
    release_bundle: offResource("release_bundle"),
    destination: offResource("destination"),
  },
  users: [],
  groups: [],
});

const same = (a: readonly string[] = [], b: readonly string[] = []) => a.length === b.length && a.every((x, i) => x === b[i]);

function resourceDraftOf(type: ResourceType, r: PermissionResource | undefined): ResourceDraft {
  if (!r) return offResource(type);
  const targets = Object.entries(r.targets ?? {});
  const first = targets[0]?.[1];
  const include = first?.include_patterns?.length ? [...first.include_patterns] : ["**"];
  const exclude = [...(first?.exclude_patterns ?? [])];
  const mixedPatterns = targets.some(
    ([, t]) => !same(t.include_patterns?.length ? t.include_patterns : ["**"], include) || !same(t.exclude_patterns ?? [], exclude),
  );
  return { enabled: true, targets: targets.map(([k]) => k), include, exclude, mixedPatterns };
}

function principalsOf(p: AccessPermission, kind: PrincipalKind): PrincipalDraft[] {
  const byName = new Map<string, PrincipalDraft>();
  for (const type of RESOURCE_TYPES) {
    for (const [name, actions] of Object.entries(p.resources?.[type]?.actions?.[kind] ?? {})) {
      const d = byName.get(name) ?? { name, actions: {} };
      d.actions[type] = effectiveActions(type, actions.map((a) => a.toUpperCase()));
      byName.set(name, d);
    }
  }
  return [...byName.values()].sort((a, b) => a.name.localeCompare(b.name));
}

export function permissionDraftOf(p: AccessPermission): PermissionDraft {
  return {
    name: p.name,
    resources: {
      artifact: resourceDraftOf("artifact", p.resources?.artifact),
      build: resourceDraftOf("build", p.resources?.build),
      release_bundle: resourceDraftOf("release_bundle", p.resources?.release_bundle),
      destination: resourceDraftOf("destination", p.resources?.destination),
    },
    users: principalsOf(p, "users"),
    groups: principalsOf(p, "groups"),
  };
}

export const enabledTypes = (d: PermissionDraft) => RESOURCE_TYPES.filter((t) => d.resources[t].enabled);

/**
 * Add a principal by name (trimmed), starting with the first action of `type`
 * (read, or distribute for destinations); a name already listed is not added twice.
 */
export function addPrincipal(list: PrincipalDraft[], name: string, type?: ResourceType): PrincipalDraft[] {
  const n = name.trim();
  if (!n || list.some((p) => p.name === n)) return list;
  return [...list, { name: n, actions: type ? { [type]: [ACTIONS[type][0]] } : {} }];
}

/** Add a pattern or target (trimmed) unless it is empty or already there. */
export function addValue(list: string[], value: string): string[] {
  const v = value.trim();
  return !v || list.includes(v) ? list : [...list, v];
}

/** Body of one resource type: the targets with the shared patterns and each principal's actions. */
export function resourceBody(d: PermissionDraft, type: ResourceType): PermissionResource {
  const r = d.resources[type];
  const grants = (list: PrincipalDraft[]) =>
    Object.fromEntries(list.flatMap((p) => {
      const a = effectiveActions(type, p.actions[type] ?? []);
      return a.length ? [[p.name, a]] : [];
    }));
  const target = hasPatterns(type)
    ? { include_patterns: r.include.length ? [...r.include] : ["**"], exclude_patterns: [...r.exclude] }
    : { include_patterns: ["**"], exclude_patterns: [] };
  return {
    actions: { users: grants(d.users), groups: grants(d.groups) },
    targets: Object.fromEntries(r.targets.map((k) => [k, { ...target }])),
  };
}

/** `POST /access/api/v2/permissions` body. */
export function permissionCreateBody(d: PermissionDraft): AccessPermission {
  return { name: d.name.trim(), resources: Object.fromEntries(enabledTypes(d).map((t) => [t, resourceBody(d, t)])) };
}

export type ResourceChange = { type: ResourceType; op: "put"; body: PermissionResource } | { type: ResourceType; op: "delete" };

/** Per resource type, what an edit must send: `PUT` a changed or new type, `DELETE` a switched-off one. */
export function permissionChanges(before: PermissionDraft, after: PermissionDraft): ResourceChange[] {
  return RESOURCE_TYPES.flatMap((type): ResourceChange[] => {
    const was = before.resources[type].enabled;
    const is = after.resources[type].enabled;
    if (!is) return was ? [{ type, op: "delete" }] : [];
    const body = resourceBody(after, type);
    if (was && JSON.stringify(resourceBody(before, type)) === JSON.stringify(body) && !before.resources[type].mixedPatterns) return [];
    return [{ type, op: "put", body }];
  });
}

export type PermissionProblems = {
  name?: "required" | "invalid";
  resources?: "none";
  targets?: Partial<Record<ResourceType, "required">>;
};

export function permissionProblems(d: PermissionDraft, creating: boolean): PermissionProblems {
  const p: PermissionProblems = {};
  if (creating) {
    if (!d.name.trim()) p.name = "required";
    else if (/[/\\:]/.test(d.name)) p.name = "invalid";
  }
  const types = enabledTypes(d);
  if (types.length === 0) p.resources = "none";
  const targets = Object.fromEntries(types.filter((t) => d.resources[t].targets.length === 0).map((t) => [t, "required" as const]));
  if (Object.keys(targets).length) p.targets = targets;
  return p;
}

export const hasProblems = (p: PermissionProblems) => Boolean(p.name || p.resources || p.targets);

export type EffectiveRow = { kind: PrincipalKind; name: string; grants: { type: ResourceType; actions: Action[] }[] };

/** What each principal ends up with on the switched-on resource types; principals with nothing are dropped on save. */
export function effectiveRows(d: PermissionDraft): EffectiveRow[] {
  const types = enabledTypes(d);
  return (["users", "groups"] as const).flatMap((kind) =>
    d[kind].map((p) => ({
      kind,
      name: p.name,
      grants: types.map((type) => ({ type, actions: effectiveActions(type, p.actions[type] ?? []) })).filter((g) => g.actions.length > 0),
    })),
  );
}

export type PermissionRow = {
  name: string;
  types: ResourceType[];
  /** Targets of the artifact resource (repository keys and pseudo-keys). */
  repositories: string[];
  users?: number;
  groups?: number;
  failed: boolean;
};

export function buildPermissionRow(name: string, detail: AccessPermission | undefined, failed = false): PermissionRow {
  const r = detail?.resources ?? {};
  const count = (kind: PrincipalKind) => new Set(RESOURCE_TYPES.flatMap((t) => Object.keys(r[t]?.actions?.[kind] ?? {}))).size;
  return {
    name,
    types: RESOURCE_TYPES.filter((t) => r[t]),
    repositories: Object.keys(r.artifact?.targets ?? {}),
    users: detail ? count("users") : undefined,
    groups: detail ? count("groups") : undefined,
    failed,
  };
}

/** Partial, case-insensitive match on the name or a repository. */
export function matchesPermission(row: Pick<PermissionRow, "name" | "repositories">, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || row.name.toLowerCase().includes(q) || row.repositories.some((k) => k.toLowerCase().includes(q));
}
