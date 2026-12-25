/** Pure helpers of user administration (task 5.1). */
import type { AccessUser, UserListEntry, UserPatch, UserWrite } from "../api/types";

export type UserState = "locked" | "expired" | "disabled";
export type UserRow = {
  username: string;
  email: string;
  realm: string;
  admin: boolean;
  /** Badges of the status column; empty = active. */
  states: UserState[];
};

/** Joins the user list with the names of locked-out users. */
export function buildUserRows(list: UserListEntry[], locked: string[]): UserRow[] {
  const lockedSet = new Set(locked);
  return list.map((u) => {
    const states: UserState[] = [];
    if (lockedSet.has(u.username) || u.status === "locked") states.push("locked");
    if (u.status === "password_expired") states.push("expired");
    if (u.status === "disabled") states.push("disabled");
    return { username: u.username, email: u.email ?? "", realm: u.realm ?? "", admin: u.admin === true, states };
  });
}

/** Partial, case-insensitive match on user name or e-mail. */
export function matchesUser(row: Pick<UserRow, "username" | "email">, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || row.username.toLowerCase().includes(q) || row.email.toLowerCase().includes(q);
}

export type UserDraft = {
  username: string;
  email: string;
  password: string;
  admin: boolean;
  disableUiAccess: boolean;
  internalPasswordDisabled: boolean;
  groups: string[];
};

export const emptyDraft = (): UserDraft => ({
  username: "",
  email: "",
  password: "",
  admin: false,
  disableUiAccess: false,
  internalPasswordDisabled: false,
  groups: [],
});

export function draftOf(u: AccessUser): UserDraft {
  return {
    username: u.username,
    email: u.email ?? "",
    password: "",
    admin: u.admin === true,
    disableUiAccess: u.disable_ui_access === true,
    internalPasswordDisabled: u.internal_password_disabled === true,
    groups: [...(u.groups ?? [])],
  };
}

export const MIN_PASSWORD = 8;

export type DraftProblems = Partial<Record<"username" | "email" | "password", "required" | "invalid" | "short">>;

/**
 * Problems of a draft. A new user needs a name without spaces or slashes, an
 * e-mail address and, unless the internal password is disabled, a password;
 * when editing, a blank password leaves it unchanged.
 */
export function draftProblems(d: UserDraft, creating: boolean): DraftProblems {
  const p: DraftProblems = {};
  if (creating) {
    if (!d.username.trim()) p.username = "required";
    else if (/[\s/\\:]/.test(d.username.trim())) p.username = "invalid";
  }
  if (!d.email.trim()) p.email = "required";
  else if (!/^[^\s@]+@[^\s@]+$/.test(d.email.trim())) p.email = "invalid";
  if (d.password) {
    if (d.password.length < MIN_PASSWORD) p.password = "short";
  } else if (creating && !d.internalPasswordDisabled) p.password = "required";
  return p;
}

export const hasProblems = (p: DraftProblems) => Object.keys(p).length > 0;

/** `PUT` body of a new user. */
export function createBody(d: UserDraft): UserWrite {
  return {
    username: d.username.trim(),
    email: d.email.trim(),
    ...(d.password ? { password: d.password } : {}),
    admin: d.admin,
    disable_ui_access: d.disableUiAccess,
    internal_password_disabled: d.internalPasswordDisabled,
    groups: d.groups,
  };
}

/** `PATCH` body with only the fields that changed, or `undefined` when none did. */
export function userPatch(before: UserDraft, after: UserDraft): UserPatch | undefined {
  const p: UserPatch = {};
  if (after.email.trim() !== before.email) p.email = after.email.trim();
  if (after.admin !== before.admin) p.admin = after.admin;
  if (after.disableUiAccess !== before.disableUiAccess) p.disable_ui_access = after.disableUiAccess;
  if (after.internalPasswordDisabled !== before.internalPasswordDisabled) p.internal_password_disabled = after.internalPasswordDisabled;
  return Object.keys(p).length ? p : undefined;
}

/** Groups to add and to remove, or `undefined` when membership is unchanged. */
export function groupChanges(before: string[], after: string[]): { add: string[]; remove: string[] } | undefined {
  const add = after.filter((g) => !before.includes(g));
  const remove = before.filter((g) => !after.includes(g));
  return add.length || remove.length ? { add, remove } : undefined;
}

/** Adds a group name (trimmed, no duplicates, blanks ignored). */
export function addGroup(groups: string[], name: string): string[] {
  const g = name.trim();
  return !g || groups.includes(g) ? groups : [...groups, g];
}
