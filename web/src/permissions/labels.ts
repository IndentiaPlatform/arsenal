/** Message keys of resource types and actions (task 5.3). */
import type { MessageKey } from "../i18n/messages";
import type { Action, ResourceType } from "./model";

export const TYPE_KEYS: Record<ResourceType, MessageKey> = {
  artifact: "perms.type.artifact",
  build: "perms.type.build",
  release_bundle: "perms.type.release_bundle",
  destination: "perms.type.destination",
};

export const ACTION_KEYS: Record<Action, MessageKey> = {
  READ: "perms.action.READ",
  ANNOTATE: "perms.action.ANNOTATE",
  WRITE: "perms.action.WRITE",
  DELETE: "perms.action.DELETE",
  SCAN: "perms.action.SCAN",
  MANAGE: "perms.action.MANAGE",
  DISTRIBUTE: "perms.action.DISTRIBUTE",
};
