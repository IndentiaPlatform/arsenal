/** Message keys of the role resources and verbs (task 5.6). */
import type { MessageKey } from "../i18n/messages";
import type { RoleResource, RoleVerb } from "./model";

export const RESOURCE_KEYS: Record<RoleResource, MessageKey> = {
  repository: "roles.resource.repository",
  build: "roles.resource.build",
  releaseBundle: "roles.resource.releaseBundle",
};
export const VERB_KEYS: Record<RoleVerb, MessageKey> = {
  read: "roles.verb.read",
  annotate: "roles.verb.annotate",
  deploy: "roles.verb.deploy",
  create: "roles.verb.create",
  distribute: "roles.verb.distribute",
  delete: "roles.verb.delete",
  manage: "roles.verb.manage",
};
