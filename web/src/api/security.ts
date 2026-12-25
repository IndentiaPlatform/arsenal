/**
 * Security settings (task 5.7): the classic security descriptor, the Access
 * password and user lock policies, basic authentication and the password
 * expiration policy.
 */
import { request } from "./http";
import type { AccessUserLockPolicy, ClassicUserLockPolicy, PasswordExpirationPolicy, PasswordPolicy } from "./types";

const ACCESS = "/access/api/v1/config/security";
const SECURITY = "/artifactory/api/security";

export const securitySettings = {
  /** The security descriptor (XML, or JSON on some servers); read only. */
  system: (signal?: AbortSignal) => request<string>("/artifactory/api/system/security", { signal, text: true }).then((r) => r ?? ""),
  passwordPolicy: (signal?: AbortSignal) => request<PasswordPolicy>(`${ACCESS}/password_policy`, { signal }).then((r) => r ?? {}),
  patchPasswordPolicy: (body: PasswordPolicy) => request<unknown>(`${ACCESS}/password_policy`, { method: "PATCH", body, text: true }),
  userLockPolicy: (signal?: AbortSignal) => request<AccessUserLockPolicy>(`${ACCESS}/user_lock_policy`, { signal }).then((r) => r ?? {}),
  classicUserLockPolicy: (signal?: AbortSignal) =>
    request<ClassicUserLockPolicy>(`${SECURITY}/userLockPolicy`, { signal }).then((r) => r ?? {}),
  basicAuthentication: (signal?: AbortSignal) =>
    request<unknown>(`${ACCESS}/authentication/basic_authentication_enabled`, { signal }),
  putPasswordExpirationPolicy: (body: PasswordExpirationPolicy) =>
    request<unknown>(`${SECURITY}/configuration/passwordExpirationPolicy`, { method: "PUT", body, text: true }),
};
