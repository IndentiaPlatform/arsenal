/**
 * Own profile (task 5.5): password change and the password expiration policy
 * of `/artifactory/api/security`.
 */
import { request } from "./http";
import type { ChangePasswordRequest, PasswordExpirationPolicy } from "./types";

const SECURITY = "/artifactory/api/security";

export const profile = {
  changePassword: (body: ChangePasswordRequest) =>
    request<unknown>(`${SECURITY}/users/authorization/changePassword`, { method: "POST", body, text: true }),
  passwordExpirationPolicy: (signal?: AbortSignal) =>
    request<PasswordExpirationPolicy>(`${SECURITY}/configuration/passwordExpirationPolicy`, { signal }).then((r) => r ?? {}),
};
