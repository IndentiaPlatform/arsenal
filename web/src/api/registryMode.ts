import { request } from "./http";

export type RegistryMode = {
  read_only: boolean;
  multi_node: boolean;
};

const path = "/api/v1/admin/registry-mode";

export const registryMode = {
  status: (signal?: AbortSignal) => request<RegistryMode>(path, { signal }),
  change: (readOnly: boolean) => request<RegistryMode>(path, { method: "PUT", body: { read_only: readOnly } }),
};
