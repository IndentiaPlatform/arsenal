/**
 * `/access/api/v2/stages` and `/access/api/v2/lifecycle`: the stages a scope offers and the
 * ordered stages of the global or a project's lifecycle (read by the stages board, task 8.4;
 * administered in task 8.6).
 */
import { request } from "./http";
import type { LifecycleAnswer, LifecyclePatch, Stage, StageCreateRequest, StagePatch } from "./types";

const V2 = "/access/api/v2";
const enc = encodeURIComponent;

/** The list answer: an array, or `{ stages: [...] }` (assumed). */
const stageList = (answer: Stage[] | { stages?: Stage[] } | null | undefined): Stage[] =>
  (Array.isArray(answer) ? answer : (answer?.stages ?? [])).filter((s): s is Stage => !!s && typeof s.name === "string" && s.name.trim() !== "");

export const stages = {
  lifecycle: (project?: string, signal?: AbortSignal) => request<LifecycleAnswer>(`${V2}/lifecycle`, { query: { project }, signal }),
  updateLifecycle: (body: LifecyclePatch, project?: string) => request<unknown>(`${V2}/lifecycle`, { method: "PATCH", query: { project }, body, text: true }),
  /** Global stages, plus the project's own with `project`. */
  list: (project?: string, signal?: AbortSignal) =>
    request<Stage[] | { stages?: Stage[] }>(`${V2}/stages`, { query: { project }, signal }).then(stageList),
  get: (name: string, project?: string, signal?: AbortSignal) => request<Stage>(`${V2}/stages/${enc(name)}`, { query: { project }, signal }),
  create: (body: StageCreateRequest) => request<unknown>(`${V2}/stages`, { method: "POST", body, text: true }),
  update: (name: string, body: StagePatch, project?: string) =>
    request<unknown>(`${V2}/stages/${enc(name)}`, { method: "PATCH", query: { project }, body, text: true }),
  remove: (name: string, project?: string) => request<unknown>(`${V2}/stages/${enc(name)}`, { method: "DELETE", query: { project }, text: true }),
};
