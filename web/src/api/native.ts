import { request } from "./http";
import { artifactoryPaths } from "./artifactory";

export type Grant = { repository: string; actions: string[] };
export type Identity = { name: string; admin: boolean; grants: Grant[] };
export type FileRecord = { repository: string; path: string; sha256: string; size: number; quarantine: string };
type Hit = { repository_key: string; path: string; size_bytes: number; quarantine_status: string };
export type ReportKind = "applications" | "licenses" | "rejected" | "rebuilds" | "suppliers";
export type ReportRequest = { revision: string; kind: ReportKind; issue?: string };
export type Task = ReportRequest | { kind: "publish" | "integrity"; repository: string; path: string; sha256: string };
type Page<T> = { items: T[]; more: boolean };
type Job = { id: string; kind: string | null; state: string; createdAt: number; attempts: number };
type Report = { revision: string; capturedAt: string; rows: Record<string, unknown>[] };
type Detail = Omit<Job, "kind" | "id"> & { task?: Task; result?: Record<string, unknown> };

export const registry = {
  identity: () => request<Identity>("/api/v1/me"),
  search: (q: string, repository?: string) =>
    request<{ items?: FileRecord[]; results?: Hit[] }>("/api/v1/search/quick", { query: { q, repository, limit: 50 } }),
  remove: ({ repository, path, sha256 }: Pick<FileRecord, "repository" | "path" | "sha256">) =>
    request<FileRecord>(artifactoryPaths.file(repository, path), {
      method: "DELETE",
      headers: { "X-Checksum-Sha256": sha256 },
    }),
  revisions: (offset: number) => request<Page<string>>("/api/v1/supply-chain", { query: { offset } }),
  report: ({ revision, kind, issue }: ReportRequest) =>
    request<Report>("/api/v1/supply-chain/" + encodeURIComponent(revision) + "/" + encodeURIComponent(kind), {
      query: { issue },
    }),
  enqueue: (task: Task) => request<{ id: string }>("/api/v1/jobs", { method: "POST", body: task }),
  jobs: (offset: number) => request<Page<Job>>("/api/v1/jobs", { query: { offset } }),
  job: (id: string) => request<Detail>("/api/v1/jobs/" + encodeURIComponent(id)),
};
export const myGrants = { queryKey: ["native-grants"], queryFn: registry.identity };
export const allows = (me: Identity | undefined, repo: string, action: string) =>
  me?.admin || !!me?.grants.some((g) => g.repository === repo && g.actions.includes(action));
