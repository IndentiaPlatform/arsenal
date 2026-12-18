import { request } from "./http";
export type Role = "read" | "write" | "admin";
export interface Activity {
  org: string;
  repo: string;
  actor: string;
  time: number;
  action: string;
  detail: string;
}
export interface Image {
  mediaType: string;
  size: number;
  bytes: number;
  created: number;
  platform: string;
  labels: Record<string, string>;
  layers: string[];
  children: string[];
  subject: string | null;
  artifactType: string | null;
}
export interface Tag {
  digest: string;
  updated: number;
  actor: string;
  expires: number | null;
  locked: boolean;
}
export interface Change {
  tag: string;
  previous: string | null;
  digest: string | null;
  action: string;
  actor: string;
  time: number;
}
export interface Build {
  id: string;
  source: string;
  path: string;
  arch: string;
  executable: boolean;
  tag: string;
  digest: string | null;
  started: number;
  finished: number;
  actor: string;
  status: "failed" | "completed";
  log: string[];
}
export interface Repository {
  role: Role;
  description: string;
  internal: boolean;
  readOnly: boolean;
  archived: boolean;
  paused?: boolean;
  mirror?: { source: string; pattern: string; updated: number; changed: number; skipped: number } | null;
  keep: number;
  bytes: number;
  created: number;
  users: Record<string, Role>;
  teams: Record<string, Role>;
  images: Record<string, Image>;
  tags: Record<string, Tag>;
  history: Change[];
  builds: Build[];
}
export interface Organization {
  name: string;
  description: string;
  version: string;
  owner: boolean;
  quota?: number;
  bytes?: number;
  teams?: Record<string, string[]>;
  members?: Record<string, Role>;
  repos: Record<string, Repository>;
  events: Activity[];
  limited: boolean;
}
export interface Catalog {
  organizations: Record<string, Organization>;
  admin: boolean;
  user: string;
}
export type Command = {
  action: string;
  org: string;
  repo?: string;
  version?: string;
  description?: string;
  quota?: number;
  tag?: string;
  digest?: string;
  expires?: number | null;
  team?: string;
  account?: string;
  role?: string;
  readOnly?: boolean;
  internal?: boolean;
  keep?: number;
  source?: string;
  path?: string;
  arch?: string;
  executable?: boolean;
  from?: string;
};
export const containers = {
  list: () => request<Catalog>("/api/v1/containers"),
  update: (body: Command) => request<{ build?: Build }>("/api/v1/containers", { method: "POST", body }),
  evidence: (org: string, repo: string, digest: string) =>
    request<{
      snapshot: { captured: string; revision: string; status: string };
      components: { package: string; supplier: string; license?: string; issue?: string }[];
      findings: { issue: string }[];
      workloads: { workload: string; environment: string; state: string }[];
    } | null>("/api/v1/containers/evidence", { query: { org, repo, digest } }),
  manifest: (org: string, repo: string, digest: string) =>
    request<Record<string, unknown>>("/api/v1/containers/manifest", { query: { org, repo, digest } }),
};
