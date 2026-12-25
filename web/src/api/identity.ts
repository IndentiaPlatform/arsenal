import { request } from "./http";
import { toLoginPage } from "./auth";
import type { LoginPageSettings } from "./types";

export interface OidcSettings {
  name: string;
  issuer_url: string;
  client_id: string;
  scopes: string[];
  is_enabled: boolean;
  auto_create_users: boolean;
  pkce_enabled: boolean;
  map_groups_to_groups: boolean;
  attribute_mapping: Record<string, unknown>;
}
export type Provider = OidcSettings & { id: string; has_secret: boolean };
export type ProviderInput = OidcSettings & { client_secret?: string };
const root = "/api/v1/admin/sso/oidc";
const path = (id: string) => {
  if (!id || id === "." || id === "..") throw new Error("Invalid provider");
  return root + "/" + encodeURIComponent(id);
};
const settings = "/api/v1/admin/settings/system";
type RuntimeSettings = { login_page?: Partial<LoginPageSettings> };
export const identity = {
  /** The sign-in page setting (`login_page` of the runtime system settings). */
  loginPage: () => request<RuntimeSettings>(settings).then((r) => toLoginPage(r?.login_page)),
  saveLoginPage: (login_page: LoginPageSettings) =>
    request<RuntimeSettings>(settings, { method: "PATCH", body: { login_page } }).then((r) => toLoginPage(r?.login_page)),
  list: () => request<Provider[]>(root),
  create: (body: ProviderInput) => request<Provider>(root, { method: "POST", body }),
  update: (id: string, body: ProviderInput) => request<Provider>(path(id), { method: "PUT", body }),
  provisionGroup: (id: string, name: string) =>
    request<{ id: string; name: string; external_provider_id: string }>(path(id) + "/groups", {
      method: "POST",
      body: { name },
    }),
  toggle: (id: string, enabled: boolean) => request<void>(path(id) + "/toggle", { method: "PATCH", body: { enabled } }),
  remove: (id: string) => request<void>(path(id), { method: "DELETE" }),
};
