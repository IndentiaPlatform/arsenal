/** Pure helpers of project members and project roles (task 6.2). */
import type { GlobalRole, ProjectMember, ProjectMemberKind } from "../api/types";
import { isProjectRole } from "../roles/source";
import { addGroup as addName } from "../users/model";

export type MemberRow = { kind: ProjectMemberKind; name: string; roles: string[] };

/** Users and groups in one list, sorted by name (users first on a tie). */
export function memberRows(users: ProjectMember[], groups: ProjectMember[]): MemberRow[] {
  const rows = [
    ...users.map((m) => ({ kind: "users" as const, name: m.name, roles: [...(m.roles ?? [])] })),
    ...groups.map((m) => ({ kind: "groups" as const, name: m.name, roles: [...(m.roles ?? [])] })),
  ];
  return rows.sort((a, b) => a.name.localeCompare(b.name) || (a.kind === b.kind ? 0 : a.kind === "users" ? -1 : 1));
}

export type MemberFilter = { kind: "all" | ProjectMemberKind; query: string };

/** Kind and partial, case-insensitive name or role search. */
export function matchesMember(row: MemberRow, f: MemberFilter): boolean {
  if (f.kind !== "all" && row.kind !== f.kind) return false;
  const q = f.query.trim().toLowerCase();
  return !q || [row.name, ...row.roles].some((s) => s.toLowerCase().includes(q));
}

export type AddMembersDraft = { users: string[]; groups: string[]; roles: string[] };
export const emptyAddMembersDraft = (): AddMembersDraft => ({ users: [], groups: [], roles: [] });

export type AddMembersProblems = Partial<Record<"members" | "roles", "required">>;

/** At least one user or group and at least one role. */
export function addMembersProblems(d: AddMembersDraft): AddMembersProblems {
  const p: AddMembersProblems = {};
  if (d.users.length + d.groups.length === 0) p.members = "required";
  if (d.roles.length === 0) p.roles = "required";
  return p;
}

export type MemberRequest = { kind: ProjectMemberKind; name: string; roles: string[]; existing: boolean };

/**
 * One `PUT` per picked user and group. A `PUT` replaces a member's roles, so
 * someone who is already a member keeps their roles and gains the picked ones.
 */
export function addMembersRequests(d: AddMembersDraft, current: MemberRow[]): MemberRequest[] {
  const of = (kind: ProjectMemberKind) => (name: string): MemberRequest => {
    const now = current.find((m) => m.kind === kind && m.name === name);
    return { kind, name, roles: now ? d.roles.reduce(addName, now.roles) : [...d.roles], existing: Boolean(now) };
  };
  return [...d.users.map(of("users")), ...d.groups.map(of("groups"))];
}

/** Ticks or unticks one role name. */
export const toggleRole = (roles: string[], name: string, on: boolean) => (on ? addName(roles, name) : roles.filter((r) => r !== name));

/** Same roles, order ignored. */
export const sameRoles = (a: string[], b: string[]) => a.length === b.length && [...a].sort().join("\0") === [...b].sort().join("\0");

export type ProjectRoleScope = "project" | "global";

/** A project's own roles (`CUSTOM`) versus the roles every project shares (predefined, admin, custom global). */
export const roleScope = (type: string | undefined): ProjectRoleScope => (isProjectRole(type) ? "project" : "global");

/** Project roles first, then global ones, each by name. */
export function sortRolesForPicking(roles: GlobalRole[]): GlobalRole[] {
  return [...roles].sort((a, b) => (roleScope(a.type) === roleScope(b.type) ? a.name.localeCompare(b.name) : roleScope(a.type) === "project" ? -1 : 1));
}
