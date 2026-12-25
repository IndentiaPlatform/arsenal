/**
 * Build-info (tasks 7.1, 7.2) under `/artifactory/api/build`. Every call takes
 * the project whose build-info repository holds the build (none = default).
 */
import { request, requestBlob } from "./http";
import type {
  BuildArchiveRequest,
  BuildDeleteRequest,
  BuildDiff,
  BuildList,
  BuildPromotionRequest,
  BuildPromotionResult,
  BuildRetentionRequest,
  BuildRunAnswer,
  BuildRuns,
} from "./types";

const B = "/artifactory/api/build";
const enc = encodeURIComponent;

export const builds = {
  /** Build names with their last start, of one project or the default build-info repository. */
  list: (project?: string, signal?: AbortSignal, recent?: number) => request<BuildList>(B, { query: { project, recent }, signal }).then((r) => r?.builds ?? []),
  /** Runs of a build, newest first. */
  runs: (name: string, project?: string, signal?: AbortSignal) =>
    request<BuildRuns>(`${B}/${enc(name)}`, { query: { project }, signal }).then((r) => r?.buildsNumbers ?? []),
  /** The build-info of one run. */
  run: (name: string, number: string, project?: string, signal?: AbortSignal) =>
    request<BuildRunAnswer>(`${B}/${enc(name)}/${enc(number)}`, { query: { project }, signal }).then((r) => r.buildInfo),
  /** Deletes runs (or all of them), optionally with their artifacts. */
  remove: (body: BuildDeleteRequest) => request<unknown>(`${B}/delete`, { method: "POST", body, text: true }),
  /** Publishes a build-info document (the JSON text as read from the file). */
  upload: (json: string, project?: string) =>
    request<unknown>(B, { method: "PUT", query: { project }, body: json, headers: { "Content-Type": "application/json" }, text: true }),
  rename: (name: string, to: string, project?: string) =>
    request<unknown>(`${B}/rename/${enc(name)}`, { method: "POST", query: { to, project }, text: true }),
  /** Keeps the newest `count` runs and discards the others. */
  retention: (name: string, body: BuildRetentionRequest, project?: string) =>
    request<unknown>(`${B}/retention/${enc(name)}`, { method: "POST", query: { async: "false", project }, body, text: true }),
  /** What changed from run `other` to this run: artifacts, dependencies and properties. */
  diff: (name: string, number: string, other: string, project?: string, signal?: AbortSignal) =>
    request<BuildDiff>(`${B}/${enc(name)}/${enc(number)}`, { query: { diff: other, project }, signal }),
  /** Records a promotion status and copies or moves the run's files (dry run changes nothing). */
  promote: (name: string, number: string, body: BuildPromotionRequest, project?: string) =>
    request<BuildPromotionResult>(`${B}/promote/${enc(name)}/${enc(number)}`, { method: "POST", query: { project }, body }),
  /** The run's artifacts as one zip archive. */
  archive: (body: BuildArchiveRequest) => requestBlob("/artifactory/api/archive/buildArtifacts", { method: "POST", body }),
};
