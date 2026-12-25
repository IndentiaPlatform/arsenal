/**
 * Login/session through the fork's native auth endpoints
 * (backend/src/api/handlers/auth.rs, mounted at /api/v1/auth). The backend sets
 * httpOnly session cookies on login, so the UI never stores tokens itself.
 */
import { request } from "./http";
import type {
  CurrentUser,
  LoginPageSettings,
  LoginRequest,
  LoginResponse,
  SsoProviderInfo,
  TotpEnableResponse,
  TotpSetupResponse,
} from "./types";

const AUTH = "/api/v1/auth";

export const authPaths = {
  login: `${AUTH}/login`,
  logout: `${AUTH}/logout`,
  refresh: `${AUTH}/refresh`,
  me: `${AUTH}/me`,
  /** Session for the user the Indentia gateway signed in (404 when not behind it). */
  gate: `${AUTH}/sso/gate`,
  /** Public runtime configuration; `ui.login_page` says how /login offers SSO. */
  systemConfig: "/api/v1/system/config",
  /** Enabled SSO providers (OIDC, SAML, LDAP). */
  ssoProviders: `${AUTH}/sso/providers`,
  /** Exchange one-time SSO callback code for session tokens. */
  ssoExchange: `${AUTH}/sso/exchange`,
  /** Second factor: exchanges the pending `totp_token` and a code for a session. */
  totpVerify: `${AUTH}/totp/verify`,
  totpEnrollSetup: `${AUTH}/totp/enroll/setup`,
  totpEnrollComplete: `${AUTH}/totp/enroll/complete`,
  totpSetup: `${AUTH}/totp/setup`,
  totpEnable: `${AUTH}/totp/enable`,
  totpDisable: `${AUTH}/totp/disable`,
  /**
   * The signed-in user's own password change. Reachable while the first-run
   * setup gate is armed, which is what the forced change after login needs.
   */
  changeOwnPassword: "/api/v1/users/me/password",
} as const;

const LOGIN_MODES = ["form", "sso", "sso_redirect"] as const;

/** The sign-in page setting as sent, with anything unknown read as the form. */
export function toLoginPage(value?: Partial<LoginPageSettings> | null): LoginPageSettings {
  const mode = LOGIN_MODES.find((m) => m === value?.mode) ?? "form";
  const provider = typeof value?.sso_provider === "string" && value.sso_provider ? value.sso_provider : null;
  return { mode, sso_provider: provider };
}

export const auth = {
  login: (body: LoginRequest) =>
    request<LoginResponse>(authPaths.login, { method: "POST", body, noAuthRetry: true }),
  changeOwnPassword: (body: { current_password: string; new_password: string }) =>
    request<unknown>(authPaths.changeOwnPassword, { method: "POST", body, text: true, noAuthRetry: true }),
  logout: () => request<void>(authPaths.logout, { method: "POST", noAuthRetry: true }),
  refresh: () => request<LoginResponse>(authPaths.refresh, { method: "POST", body: {}, noAuthRetry: true }),
  me: (signal?: AbortSignal) => request<CurrentUser>(authPaths.me, { signal }),
  gate: () => request<LoginResponse>(authPaths.gate, { method: "POST", body: {}, noAuthRetry: true }),
  loginPage: (signal?: AbortSignal) =>
    request<{ ui?: { login_page?: Partial<LoginPageSettings> } }>(authPaths.systemConfig, {
      signal,
      noAuthRetry: true,
    }).then((config) => toLoginPage(config?.ui?.login_page)),
  ssoProviders: (signal?: AbortSignal) =>
    request<SsoProviderInfo[]>(authPaths.ssoProviders, { signal, noAuthRetry: true }),
  ssoExchange: (code: string) =>
    request<LoginResponse>(authPaths.ssoExchange, { method: "POST", body: { code }, noAuthRetry: true }),
  totpVerify: (body: { totp_token: string; code: string }) =>
    request<LoginResponse>(authPaths.totpVerify, { method: "POST", body, noAuthRetry: true }),
  totpEnrollSetup: (body: { totp_token: string }) =>
    request<TotpSetupResponse>(authPaths.totpEnrollSetup, { method: "POST", body, noAuthRetry: true }),
  totpEnrollComplete: (body: { totp_token: string; code: string }) =>
    request<LoginResponse>(authPaths.totpEnrollComplete, { method: "POST", body, noAuthRetry: true }),
  totpSetup: () => request<TotpSetupResponse>(authPaths.totpSetup, { method: "POST", body: {} }),
  totpEnable: (code: string) =>
    request<TotpEnableResponse>(authPaths.totpEnable, { method: "POST", body: { code } }),
  totpDisable: (code: string) =>
    request<void>(authPaths.totpDisable, { method: "POST", body: { code } }),
};
