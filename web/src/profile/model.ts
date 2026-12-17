/**
 * Profile (task 5.5): the password change form and the user's own identity
 * tokens, kept free of React so they can be tested on their own.
 */
import type { AccessToken, ChangePasswordRequest, CreateTokenRequest, PasswordExpirationPolicy } from "../api";
import { buildTokenRows, type TokenRow } from "../tokens/model";

export type PasswordDraft = { current: string; next: string; confirm: string };
export const emptyPasswordDraft = (): PasswordDraft => ({ current: "", next: "", confirm: "" });

export type PasswordProblems = Partial<Record<keyof PasswordDraft, "required" | "same" | "mismatch">>;

/** Checks before the server is asked; the server applies the password policy itself. */
export function passwordProblems(d: PasswordDraft): PasswordProblems {
  const p: PasswordProblems = {};
  if (!d.current) p.current = "required";
  if (!d.next) p.next = "required";
  else if (d.next === d.current) p.next = "same";
  if (!d.confirm) p.confirm = "required";
  else if (d.next && d.confirm !== d.next) p.confirm = "mismatch";
  return p;
}

export function changePasswordRequest(userName: string, d: PasswordDraft): ChangePasswordRequest {
  return { userName, oldPassword: d.current, newPassword1: d.next, newPassword2: d.confirm };
}

/** What the expiration policy means for the user: expiry after N days, or none, or unknown. */
export type ExpiryHint = { kind: "expires"; days: number; notify: boolean } | { kind: "none" } | { kind: "unknown" };

export function expiryHint(policy: PasswordExpirationPolicy | undefined): ExpiryHint {
  if (!policy) return { kind: "unknown" };
  const days = Number(policy.passwordMaxAge);
  if (policy.enabled && Number.isFinite(days) && days > 0) return { kind: "expires", days, notify: policy.notifyByEmail === true };
  return { kind: "none" };
}

/**
 * The user's own tokens. The list is asked for `subject=me`; the rows are
 * still narrowed to `username` so a server that ignores the filter cannot
 * show someone else's tokens here.
 */
export function ownTokenRows(tokens: AccessToken[], username: string): TokenRow[] {
  return buildTokenRows(tokens)
    .filter((r) => r.name === username)
    .sort((a, b) => (b.issued ?? 0) - (a.issued ?? 0));
}

/** `POST /access/api/v1/tokens` body of an identity token: the user's own permissions, server default expiry. */
export function identityTokenRequest(description: string): CreateTokenRequest {
  const body: CreateTokenRequest = { scope: "applied-permissions/user" };
  const d = description.trim();
  if (d) body.description = d;
  return body;
}
