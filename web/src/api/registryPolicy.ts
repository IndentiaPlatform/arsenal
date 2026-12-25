import { request } from "./http";

export interface RegistryPolicy {
  immutableTags: string[];
  requireSignature: boolean;
  trustedPublicKeys: string[];
}

const route = (key: string) => `/artifactory/api/repositories/${encodeURIComponent(key)}/registry-policy`;
export const registryPolicy = {
  read: (key: string, signal?: AbortSignal) => request<RegistryPolicy>(route(key), { signal }),
  replace: (key: string, body: RegistryPolicy) => request<RegistryPolicy>(route(key), { method: "PUT", body }),
};
