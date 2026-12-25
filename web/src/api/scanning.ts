import { request, requestBlob } from "./http";

export const pageSize = 25;
export type Scan = {
  id: string;
  artifact_id: string;
  repository_id: string;
  artifact_name?: string;
  artifact_version?: string;
  status: string;
  scan_type: string;
  findings_count: number;
  critical_count: number;
  high_count: number;
  error_message?: string;
};
export type Finding = {
  id: string;
  severity: string;
  title: string;
  cve_id?: string;
  description?: string;
  affected_component?: string;
  affected_version?: string;
  fixed_version?: string;
  is_acknowledged: boolean;
  acknowledged_reason?: string;
};
export type Bill = {
  id: string;
  artifact_id: string;
  format: string;
  component_count: number;
  license_count: number;
  generated_at: string;
};
export type Policy = { name: string; type: string; description?: string; rules: unknown[] };
export type Watch = {
  general_data: { name: string; description?: string; active: boolean };
  project_resources: { resources: unknown[] };
  assigned_policies: { name: string; type: string }[];
};
export type ExceptionRule = { notes: string; expires_at?: string; ignore_filters: Record<string, unknown[]> };
export type Violation = { issue_id: string; watch_name: string; severity: string; description?: string };
export type Staged = { id: string; package_name: string; version: string; status: string; attestation_state: string };
export type ScanRepository = { id: string; key: string; name?: string; repo_type?: string; format?: string };
export type ScanArtifact = { id: string; name?: string; path?: string; repository_key?: string; version?: string };
type Results<T> = { items: T[]; total: number };
export type Report = {
  id: number;
  name: string;
  report_type: string;
  status: string;
  number_of_rows: number;
  total_artifacts: number;
  num_of_processed_artifacts: number;
};
export const reportKinds = ["vulnerabilities", "licenses", "operationalRisks", "violations"] as const;
const reports = "/xray/api/v1/reports";
const scans = "/api/v1/security/scans";
const bills = "/api/v1/sbom";
const policies = "/xray/api/v2/policies";
const watches = "/xray/api/v2/watches";
const exceptions = "/xray/api/v1/ignore_rules";
const packages = "/api/v1/curation/packages";
const segment = (key: string) => {
  if (!key || key === "." || key === "..") throw new Error("Invalid identifier");
  return "/" + encodeURIComponent(key);
};
const ack = (id: string) => "/api/v1/security/findings" + segment(id) + "/acknowledge";

export const scanning = {
  reports: (page: number) =>
    request<{ reports: Report[]; total_reports: number }>(reports, {
      method: "POST",
      query: { page_num: page, num_of_rows: pageSize, direction: "desc" },
    }),
  report: (kind: (typeof reportKinds)[number], name: string, repo: string) =>
    request<{ report_id: number }>(reports + segment(kind), {
      method: "POST",
      body: { name, resources: { repositories: [{ name: repo }] } },
    }),
  exportReport: (id: number, format: string) =>
    requestBlob(reports + "/export/" + encodeURIComponent(id), { query: { format, file_name: "arsenal-" + id } }),
  abortReport: (id: number) => request(reports + "/abort/" + encodeURIComponent(id), { method: "POST" }),
  deleteReport: (id: number) => request(reports + "/" + encodeURIComponent(id), { method: "DELETE" }),
  scans: (page: number) => request<Results<Scan>>(scans, { query: { page, per_page: pageSize } }),
  repositories: () =>
    request<{ items?: ScanRepository[] }>("/api/v1/repositories", { query: { per_page: 200 } }).then(
      (r) => r?.items ?? [],
    ),
  artifacts: (search: string) =>
    request<{ results?: ScanArtifact[] }>("/api/v1/search/quick", { query: { q: search, limit: 25 } }).then(
      (r) => r?.results ?? [],
    ),
  start: (body: { artifact_id: string } | { repository_id: string }) =>
    request<{ artifacts_queued: number; message: string }>("/api/v1/security/scan", { method: "POST", body }),
  findings: (id: string, page: number) =>
    request<Results<Finding>>(scans + segment(id) + "/findings", { query: { page, per_page: pageSize } }),
  accept: (id: string, reason: string, expires_at?: string) =>
    request(ack(id), { method: "POST", body: { reason, expires_at } }),
  revoke: (id: string) => request(ack(id), { method: "DELETE" }),
  bills: () => request<Bill[]>(bills),
  bill: (id: string) => request<{ content: unknown }>(bills + segment(id)),
  generate: (artifact_id: string, format: string) =>
    request<Bill>(bills, { method: "POST", body: { artifact_id, format } }),
  policies: (projectKey?: string) =>
    request<{ result: Policy[] }>(policies, { query: { projectKey } }).then((d) => d.result),
  createPolicy: (body: Policy, projectKey?: string) =>
    request(policies, { method: "POST", body, query: { projectKey } }),
  updatePolicy: (body: Policy, projectKey?: string) =>
    request(policies + segment(body.name), { method: "PUT", body, query: { projectKey } }),
  deletePolicy: (name: string, projectKey?: string) =>
    request(policies + segment(name), { method: "DELETE", query: { projectKey } }),
  watches: (projectKey?: string) => request<Watch[]>(watches, { query: { projectKey } }),
  createWatch: (body: Watch, projectKey?: string) => request(watches, { method: "POST", body, query: { projectKey } }),
  updateWatch: (body: Watch, projectKey?: string) =>
    request(watches + segment(body.general_data.name), { method: "PUT", body, query: { projectKey } }),
  deleteWatch: (name: string, projectKey?: string) =>
    request(watches + segment(name), { method: "DELETE", query: { projectKey } }),
  violations: (page: number, watch?: string) =>
    request<{ total_violations: number; violations: Violation[] }>("/xray/api/v1/violations", {
      method: "POST",
      body: { filters: { watch_name: watch, include_details: true }, pagination: { limit: pageSize, offset: page } },
    }),
  exceptions: (page: number) =>
    request<{ data: (ExceptionRule & { id: string; is_expired: boolean })[]; total_count: number }>(exceptions, {
      query: { page_num: page, num_of_rows: pageSize },
    }),
  except: (body: ExceptionRule) => request(exceptions, { method: "POST", body }),
  deleteException: (id: string) => request(exceptions + segment(id), { method: "DELETE" }),
  staged: (staging_repo_id: string, page: number) =>
    request<Staged[]>(packages, { query: { staging_repo_id, limit: pageSize, offset: (page - 1) * pageSize } }),
  approve: (id: string) => request(packages + segment(id) + "/approve", { method: "POST" }),
  block: (id: string) => request(packages + segment(id) + "/block", { method: "POST" }),
};
