/** Pure helpers of global role administration (task 5.6). */
import type { GlobalRole } from "../api/types";

/** What a role's actions apply to. */
export type RoleResource = "repository" | "build" | "releaseBundle";
/** The verbs of the action grid; not every resource has every verb. */
export type RoleVerb = "read" | "annotate" | "deploy" | "create" | "distribute" | "delete" | "manage";

export const RESOURCES: RoleResource[] = ["repository", "build", "releaseBundle"];
export const VERBS: RoleVerb[] = ["read", "annotate", "deploy", "create", "distribute", "delete", "manage"];

/** The server's action name for a resource and verb, or `undefined` when the pair does not exist. */
export const ACTION_NAMES: Record<RoleResource, Partial<Record<RoleVerb, string>>> = {
  repository: {
    read: "READ_REPOSITORY",
    annotate: "ANNOTATE_REPOSITORY",
    deploy: "DEPLOY_CACHE_REPOSITORY",
    delete: "DELETE_OVERWRITE_REPOSITORY",
    manage: "MANAGE_XRAY_MD_REPOSITORY",
  },
  build: {
    read: "READ_BUILD",
    annotate: "ANNOTATE_BUILD",
    deploy: "DEPLOY_BUILD",
    delete: "DELETE_BUILD",
    manage: "MANAGE_XRAY_MD_BUILD",
  },
  releaseBundle: {
    read: "READ_RELEASE_BUNDLE",
    annotate: "ANNOTATE_RELEASE_BUNDLE",
    create: "CREATE_RELEASE_BUNDLE",
    distribute: "DISTRIBUTE_RELEASE_BUNDLE",
    delete: "DELETE_RELEASE_BUNDLE",
    manage: "MANAGE_XRAY_MD_RELEASE_BUNDLE",
  },
};

/** Verbs that exist for at least one resource, in grid order. */
export const GRID_VERBS: RoleVerb[] = VERBS.filter((v) => RESOURCES.some((r) => ACTION_NAMES[r][v]));

const KNOWN = new Map<string, { resource: RoleResource; verb: RoleVerb }>(
  RESOURCES.flatMap((resource) => VERBS.flatMap((verb) => (ACTION_NAMES[resource][verb] ? [[ACTION_NAMES[resource][verb]!, { resource, verb }] as const] : []))),
);

/** Resource and verb of a known action name. */
export const actionOf = (name: string) => KNOWN.get(name.toUpperCase());

export type RoleKind = "predefined" | "custom";

/** Custom roles can be changed and deleted; predefined and admin roles cannot. */
export function roleKind(type: string | undefined): RoleKind {
  return (type ?? "").toUpperCase().startsWith("CUSTOM") ? "custom" : "predefined";
}

export type RoleRow = {
  name: string;
  description: string;
  type: string;
  kind: RoleKind;
  environments: string[];
  /** Known actions per resource, verbs in grid order. */
  grants: { resource: RoleResource; verbs: RoleVerb[] }[];
  /** Actions this screen does not know; kept as they are. */
  other: string[];
  /** Number of actions. */
  actionCount: number;
};

export function buildRoleRow(r: GlobalRole): RoleRow {
  const actions = [...new Set((r.actions ?? []).map((a) => a.toUpperCase()))];
  const grants = RESOURCES.map((resource) => ({
    resource,
    verbs: VERBS.filter((v) => actions.includes(ACTION_NAMES[resource][v] ?? "\0")),
  })).filter((g) => g.verbs.length > 0);
  return {
    name: r.name,
    description: r.description ?? "",
    type: r.type ?? "",
    kind: roleKind(r.type),
    environments: [...(r.environments ?? [])],
    grants,
    other: actions.filter((a) => !actionOf(a)),
    actionCount: actions.length,
  };
}

export type RoleFilter = { kind: "all" | RoleKind; environment: string; query: string };

/** Kind tab, environment and partial, case-insensitive name/description/action search. */
export function matchesRole(row: RoleRow, f: RoleFilter): boolean {
  if (f.kind !== "all" && row.kind !== f.kind) return false;
  if (f.environment && !row.environments.includes(f.environment)) return false;
  const q = f.query.trim().toLowerCase();
  if (!q) return true;
  const actions = [...row.grants.flatMap((g) => g.verbs.map((v) => ACTION_NAMES[g.resource][v]!)), ...row.other];
  return [row.name, row.description, ...actions].some((s) => s.toLowerCase().includes(q));
}

/** Every environment named by a role, sorted. */
export function environmentsOf(rows: Pick<RoleRow, "environments">[]): string[] {
  return [...new Set(rows.flatMap((r) => r.environments))].sort();
}

export type RoleDraft = {
  name: string;
  description: string;
  environments: string[];
  /** Action names, as the server spells them. */
  actions: string[];
};

export const emptyRoleDraft = (): RoleDraft => ({ name: "", description: "", environments: [], actions: [] });

export function roleDraftOf(r: GlobalRole): RoleDraft {
  return {
    name: r.name,
    description: r.description ?? "",
    environments: [...(r.environments ?? [])],
    actions: [...new Set((r.actions ?? []).map((a) => a.toUpperCase()))],
  };
}

/**
 * Ticks or unticks one action. Ticking anything also ticks Read on the same
 * resource (nothing works without it); unticking Read unticks the rest.
 */
export function toggleRoleAction(actions: string[], resource: RoleResource, verb: RoleVerb, on: boolean): string[] {
  const name = ACTION_NAMES[resource][verb];
  if (!name) return actions;
  const read = ACTION_NAMES[resource].read!;
  const ofResource = new Set(Object.values(ACTION_NAMES[resource]));
  let next = actions.filter((a) => a !== name);
  if (on) {
    next.push(name);
    if (!next.includes(read)) next.push(read);
  } else if (verb === "read") {
    next = next.filter((a) => !ofResource.has(a));
  }
  return next;
}

export type RoleProblems = Partial<Record<"name" | "environments" | "actions", "required" | "invalid" | "taken">>;

/** A new role needs a free name without slashes or colons; every role needs an environment and an action. */
export function roleProblems(d: RoleDraft, creating: boolean, existing: string[] = []): RoleProblems {
  const p: RoleProblems = {};
  if (creating) {
    const name = d.name.trim();
    if (!name) p.name = "required";
    else if (/[/\\:]/.test(name)) p.name = "invalid";
    else if (existing.some((n) => n.toLowerCase() === name.toLowerCase())) p.name = "taken";
  }
  if (d.environments.length === 0) p.environments = "required";
  if (d.actions.length === 0) p.actions = "required";
  return p;
}

/** `POST`/`PUT` body; a new role is a custom global role, an edited one keeps its type. */
export function roleBody(d: RoleDraft, type = "CUSTOM_GLOBAL"): GlobalRole {
  return { name: d.name.trim(), description: d.description.trim(), type, environments: [...d.environments], actions: [...d.actions] };
}

/** Whether a draft differs from the role it was made from (order of lists ignored). */
export function roleChanged(before: RoleDraft, after: RoleDraft): boolean {
  const same = (a: string[], b: string[]) => a.length === b.length && [...a].sort().join("\0") === [...b].sort().join("\0");
  return before.description !== after.description.trim() || !same(before.environments, after.environments) || !same(before.actions, after.actions);
}
