import { request } from "./http";

export type Source = { name: string; endpoint: string; authenticated: boolean };
export type Sync = { source: string; model: string; revision: string; repository: string };
export type Job = {
  id: string;
  request: Sync;
  state: "running" | "publishing" | "completed" | "failed" | "cancelled";
  completed: number;
  total: number;
  bytes: number;
  error?: string;
  snapshot?: string;
};
export type Model = {
  id: string;
  model: string;
  repository: string;
  commit: string;
  sha256: string;
  state: "review" | "released" | "revoked";
  metadata: {
    license?: string;
    architecture?: string;
    quantization?: string;
    dtype?: string;
    tensorElements: number;
    weights: number;
    scan: string;
  };
  bytes: number;
  files: number;
  created: string;
};
export type Snapshot = Pick<Model, "id" | "sha256" | "state" | "metadata" | "repository"> & {
  imported_by: string;
  manifest: {
    endpoint: string;
    model: string;
    commit: string;
    files: { path: string; size: number; sha256: string }[];
  };
  decisions: { at: string; actor: string; state: "released" | "revoked" }[];
  evidence: { actor: string; profile: string; report_sha256: string }[];
};
const root = "/api/v1/models";
export const models = {
  sources: () => request<Source[]>(root + "/sources"),
  catalog: (repo: string) => request<Model[]>(root + "/catalog/" + encodeURIComponent(repo)),
  start: (body: Sync) => request<Job>(root + "/sync", { method: "POST", body }),
  status: (id: string) => request<Job>(root + "/sync/" + encodeURIComponent(id)),
  cancel: (id: string) => request<void>(root + "/sync/" + encodeURIComponent(id), { method: "DELETE" }),
  snapshot: (id: string) => request<Snapshot>(root + "/snapshots/" + encodeURIComponent(id)),
  evidence: (id: string, sha256: string, profile: string, report_sha256: string) =>
    request<void>(root + "/snapshots/" + encodeURIComponent(id) + "/evidence", {
      method: "POST",
      body: { sha256, profile, report_sha256 },
    }),
  decide: (id: string, sha256: string, expected_decisions: number, state: "released" | "revoked") =>
    request<Model>(root + "/snapshots/" + encodeURIComponent(id) + "/decision", {
      method: "POST",
      body: { sha256, expected_decisions, state },
    }),
};
