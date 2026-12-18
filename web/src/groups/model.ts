/** Pure helpers of group administration (task 5.2). */
import type { AccessGroup, GroupCreate, GroupPatch } from "../api/types";

export type GroupRow = {
  name: string;
  description: string;
  autoJoin: boolean;
  admin: boolean;
  /** Provider of an external group (`ldap`, `saml`, …); empty for internal groups. */
  externalRealm: string;
  /** Number of members; `undefined` while the details load or when they could not be read. */
  members?: number;
  /** The group's details could not be read. */
  failed: boolean;
};

/** The realm a group is synchronised from, or "" for an internal group. */
export function externalRealmOf(g: Pick<AccessGroup, "realm" | "external_id">): string {
  const realm = (g.realm ?? "").trim();
  if (realm && realm.toLowerCase() !== "internal") return realm;
  return g.external_id ? "external" : "";
}

/** One row per group name, filled from its details when they are known. */
export function buildGroupRow(name: string, detail: AccessGroup | undefined, failed = false): GroupRow {
  return {
    name,
    description: detail?.description ?? "",
    autoJoin: detail?.auto_join === true,
    admin: detail?.admin_privileges === true,
    externalRealm: detail ? externalRealmOf(detail) : "",
    members: detail ? (detail.members ?? []).length : undefined,
    failed,
  };
}

/** Partial, case-insensitive match on group name or description. */
export function matchesGroup(row: Pick<GroupRow, "name" | "description">, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || row.name.toLowerCase().includes(q) || row.description.toLowerCase().includes(q);
}

export type GroupDraft = {
  name: string;
  description: string;
  autoJoin: boolean;
  admin: boolean;
  members: string[];
};

export const emptyGroupDraft = (): GroupDraft => ({ name: "", description: "", autoJoin: false, admin: false, members: [] });

export function groupDraftOf(g: AccessGroup): GroupDraft {
  return {
    name: g.name,
    description: g.description ?? "",
    autoJoin: g.auto_join === true,
    admin: g.admin_privileges === true,
    members: [...(g.members ?? [])],
  };
}

export type GroupProblems = Partial<Record<"name" | "autoJoin", "required" | "invalid" | "adminAutoJoin">>;

/**
 * Problems of a draft: a new group needs a name without slashes or colons, and
 * an administrators group cannot add every new user automatically.
 */
export function groupProblems(d: GroupDraft, creating: boolean): GroupProblems {
  const p: GroupProblems = {};
  if (creating) {
    if (!d.name.trim()) p.name = "required";
    else if (/[/\\:]/.test(d.name)) p.name = "invalid";
  }
  if (d.autoJoin && d.admin) p.autoJoin = "adminAutoJoin";
  return p;
}

/** `POST` body of a new group. */
export function groupCreateBody(d: GroupDraft): GroupCreate {
  return { name: d.name.trim(), description: d.description.trim(), auto_join: d.autoJoin, admin_privileges: d.admin, members: d.members };
}

/** `PATCH` body with only the fields that changed, or `undefined` when none did. */
export function groupPatch(before: GroupDraft, after: GroupDraft): GroupPatch | undefined {
  const p: GroupPatch = {};
  if (after.description.trim() !== before.description) p.description = after.description.trim();
  if (after.autoJoin !== before.autoJoin) p.auto_join = after.autoJoin;
  if (after.admin !== before.admin) p.admin_privileges = after.admin;
  return Object.keys(p).length ? p : undefined;
}
