/** react-query options of the evidence calls (task 8.7); every key starts with `evidence`. */
import { queryOptions } from "@tanstack/react-query";
import { evidence, type EvidenceEntity } from "../api/evidence";
import type { EvidenceRecord, EvidenceSearchQuery } from "../api/types";

/** A list call of the Evidence tab. */
export type EvidenceListQuery = { queryKey: readonly unknown[]; queryFn: (ctx: { signal: AbortSignal }) => Promise<EvidenceRecord[]> };

export const subjectEvidence = (repo: string, path: string): EvidenceListQuery => ({
  queryKey: ["evidence", "subject", repo, path],
  queryFn: ({ signal }) => evidence.forSubject(repo, path, signal),
});

export const searchEvidence = (query: EvidenceSearchQuery): EvidenceListQuery => ({
  queryKey: ["evidence", "search", query],
  queryFn: ({ signal }) => evidence.search(query, signal),
});

export const entityEvidence = (type: EvidenceEntity, id: string, project?: string): EvidenceListQuery => ({
  queryKey: ["evidence", "entity", type, id, project ?? ""],
  queryFn: ({ signal }) => evidence.forEntity(type, id, project, signal),
});

export const bundleContentEvidence = (name: string, version: string, project?: string): EvidenceListQuery => ({
  queryKey: ["evidence", "bundle-content", name, version, project ?? ""],
  queryFn: ({ signal }) => evidence.bundleContent(name, version, project, signal),
});

export const evidenceById = (id: string) =>
  queryOptions({ queryKey: ["evidence", "id", id], queryFn: ({ signal }) => evidence.byId(id, signal) });
