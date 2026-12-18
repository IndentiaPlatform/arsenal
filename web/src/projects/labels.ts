import type { MessageKey } from "../i18n/messages";
import type { Privilege, QuotaKind } from "./model";

export const PRIVILEGE_KEYS: Record<Privilege, MessageKey> = {
  manage_members: "projects.privilege.manage_members",
  manage_resources: "projects.privilege.manage_resources",
  index_resources: "projects.privilege.index_resources",
};

export const QUOTA_KEYS: Record<QuotaKind, MessageKey> = {
  none: "projects.quota.none",
  ok: "projects.quota.ok",
  near: "projects.quota.near",
  over: "projects.quota.over",
};
