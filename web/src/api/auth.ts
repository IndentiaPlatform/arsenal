/**
 * Login/session through the fork's native auth endpoints
 * (backend/src/api/handlers/auth.rs, mounted at /api/v1/auth). The backend sets
 * httpOnly session cookies on login, so the UI never stores tokens itself.
 */
import { request } from "./http";
import type { CurrentUser, LoginRequest, LoginResponse } from "./types";

const AUTH = "/api/v1/auth";

export const authPaths = {
  login: `${AUTH}/login`,
  logout: `${AUTH}/logout`,
  refresh: `${AUTH}/refresh`,
  me: `${AUTH}/me`,
  /** Session for the user the Indentia gateway signed in (404 when not behind it). */
  gate: `${AUTH}/sso/gate`,
  /** Second factor: exchanges the pending `totp_token` and a code for a session. */
  totpVerify: `${AUTH}/totp/verify`,
} as const;

export const auth = {
  login: (body: LoginRequest) =>
    request<LoginResponse>(authPaths.login, { method: "POST", body, noAuthRetry: true }),
  logout: () => request<void>(authPaths.logout, { method: "POST", noAuthRetry: true }),
  refresh: () => request<LoginResponse>(authPaths.refresh, { method: "POST", body: {}, noAuthRetry: true }),
  me: (signal?: AbortSignal) => request<CurrentUser>(authPaths.me, { signal }),
  gate: () => request<LoginResponse>(authPaths.gate, { method: "POST", body: {}, noAuthRetry: true }),
  totpVerify: (body: { totp_token: string; code: string }) =>
    request<LoginResponse>(authPaths.totpVerify, { method: "POST", body, noAuthRetry: true }),
};
