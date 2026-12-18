/**
 * Where a role lives: the global roles (task 5.6) or one project's roles
 * (task 6.2). The role drawer and the delete dialog work against either.
 */
import type { QueryKey } from "@tanstack/react-query";
import { projects, roles, queries, type GlobalRole } from "../api";
import type { MessageKey } from "../i18n/messages";

export type RoleSource = {
  /** Cache key of one role. */
  detailKey: (name: string) => QueryKey;
  get: (name: string, signal?: AbortSignal) => Promise<GlobalRole>;
  create: (body: GlobalRole) => Promise<unknown>;
  update: (name: string, body: GlobalRole) => Promise<unknown>;
  remove: (name: string) => Promise<unknown>;
  /** Invalidated after a change. */
  invalidate: QueryKey;
  /** Type of a new role. */
  newType: string;
  /** Whether a role of this type can be changed and deleted here. */
  editable: (type: string | undefined) => boolean;
  /** Title of the drawer for a new role. */
  newTitle: MessageKey;
};

export const globalRoleSource: RoleSource = {
  detailKey: queries.keys.role,
  get: roles.get,
  create: roles.create,
  update: roles.update,
  remove: roles.remove,
  invalidate: queries.keys.roles,
  newType: "CUSTOM_GLOBAL",
  editable: (type) => (type ?? "").toUpperCase().startsWith("CUSTOM"),
  newTitle: "roles.new.title",
};

/** Only a project's own (`CUSTOM`) roles are changed here; global, predefined and admin roles are read-only. */
export const isProjectRole = (type: string | undefined) => (type ?? "").toUpperCase() === "CUSTOM";

export const projectRoleSource = (key: string): RoleSource => ({
  detailKey: (name) => queries.keys.projectRole(key, name),
  get: (name, signal) => projects.role(key, name, signal),
  create: (body) => projects.createRole(key, body),
  update: (name, body) => projects.updateRole(key, name, body),
  remove: (name) => projects.removeRole(key, name),
  invalidate: queries.keys.projectRoles(key),
  newType: "CUSTOM",
  editable: isProjectRole,
  newTitle: "projectRoles.new.title",
});
