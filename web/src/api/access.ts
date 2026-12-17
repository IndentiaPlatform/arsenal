/** `/access/api/v1/...` — access tokens (REQ-SECURITY-034..039) and projects. */
import { request } from "./http";
import type { AccessToken, CreateTokenRequest, CreateTokenResponse, Project, TokenDefaultExpiry } from "./types";

const ACCESS = "/access/api/v1";

export const access = {
  listProjects: (signal?: AbortSignal) => request<Project[]>(`${ACCESS}/projects`, { signal }).then((r) => r ?? []),
  listTokens: (signal?: AbortSignal) =>
    request<{ tokens: AccessToken[] }>(`${ACCESS}/tokens`, { signal }).then((r) => r?.tokens ?? []),
  /** The signed-in user's own tokens (task 5.5). */
  listOwnTokens: (signal?: AbortSignal) =>
    request<{ tokens: AccessToken[] }>(`${ACCESS}/tokens`, { signal, query: { subject: "me" } }).then((r) => r?.tokens ?? []),
  createToken: (body: CreateTokenRequest) =>
    request<CreateTokenResponse>(`${ACCESS}/tokens`, { method: "POST", body }),
  revokeToken: (tokenId: string) =>
    request<unknown>(`${ACCESS}/tokens/${encodeURIComponent(tokenId)}`, { method: "DELETE", text: true }),
  /** Revokes a token by its value (the id is not needed). */
  revokeTokenByValue: (token: string) =>
    request<unknown>(`${ACCESS}/tokens/revoke`, { method: "DELETE", body: { token }, text: true }),
  /** Default lifetime of new tokens in seconds; `0` = they never expire. */
  tokenDefaultExpiry: (signal?: AbortSignal) =>
    request<TokenDefaultExpiry>(`${ACCESS}/config/token/default_expiry`, { signal }).then((r) => r?.default_expiry ?? 0),
};
