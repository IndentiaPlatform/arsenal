import { request } from "./http";

export type BuildPlan = {
  key: string;
  project: number;
  branch: string;
  image: string;
  dockerfile: string;
};

export type RegistryRun = {
  id: number;
  commit: string;
  status: string;
  digest: string | null;
  url: string;
};

export type PlanDetails = {
  head: string;
  hook_configured: boolean;
  hook_enabled: boolean;
  latest: RegistryRun | null;
};

const root = "/api/v1/registry-builds";
const plan = (key: string) => root + "/" + encodeURIComponent(key);

export const registryBuilds = {
  plans: (signal?: AbortSignal) => request<BuildPlan[]>(root, { signal }),
  details: (key: string, signal?: AbortSignal) => request<PlanDetails>(plan(key), { signal }),
  start: (key: string, commit: string) => request<RegistryRun>(plan(key), { method: "POST", body: { commit } }),
  trigger: (key: string, enabled: boolean) =>
    request<{ enabled: boolean }>(plan(key) + "/trigger", { method: "PUT", body: { enabled } }),
};
