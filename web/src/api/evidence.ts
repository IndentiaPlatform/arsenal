/**
 * `/evidence/api/v1/...` (task 8.7): evidence attached to files, package
 * versions, build runs and release bundle versions, and the one GraphQL call
 * that reads the evidence of a release bundle version's contents.
 */
import { ApiError, encodePath, request } from "./http";
import type { EvidenceDetail, EvidenceList, EvidenceRecord, EvidenceSearchQuery, GraphqlAnswer } from "./types";

const EV = "/evidence/api/v1";
const enc = encodeURIComponent;

/** Entity kinds of `GET /evidence/api/v1/entity/{type}/{id}`. */
export type EvidenceEntity = "build" | "release-bundle";

/** The records of a list answer, dropping entries without an id. */
export const evidenceList = (answer: EvidenceList | null | undefined): EvidenceRecord[] =>
  (Array.isArray(answer) ? answer : (answer?.evidence ?? [])).filter((e): e is EvidenceRecord => !!e && typeof e.id === "string" && e.id !== "");

/** GraphQL query for the evidence of the files in a release bundle version (assumed schema). */
export const BUNDLE_CONTENT_EVIDENCE = `query BundleContentEvidence($name: String!, $version: String!, $project: String) {
  releaseBundleVersion {
    getVersion(name: $name, version: $version, projectKey: $project) {
      artifactsConnection {
        edges {
          node {
            path
            evidenceConnection {
              edges { node { id name predicateType predicateSlug createdAt createdBy verified downloadPath } }
            }
          }
        }
      }
    }
  }
}`;

export type GraphEvidenceNode = {
  id?: string;
  name?: string;
  predicateType?: string;
  predicateSlug?: string;
  createdAt?: string;
  createdBy?: string;
  verified?: boolean;
  downloadPath?: string;
};
export type BundleContentEvidence = {
  releaseBundleVersion?: {
    getVersion?: {
      artifactsConnection?: { edges?: { node?: { path?: string; evidenceConnection?: { edges?: { node?: GraphEvidenceNode }[] } } }[] };
    } | null;
  } | null;
};

/** The evidence records of a bundle's files, from the GraphQL answer. */
export function contentEvidence(data: BundleContentEvidence | null | undefined): EvidenceRecord[] {
  const out: EvidenceRecord[] = [];
  for (const edge of data?.releaseBundleVersion?.getVersion?.artifactsConnection?.edges ?? []) {
    const path = edge?.node?.path;
    for (const ev of edge?.node?.evidenceConnection?.edges ?? []) {
      const n = ev?.node;
      if (!n?.id) continue;
      out.push({
        id: n.id,
        name: n.name,
        predicate_type: n.predicateType,
        predicate_slug: n.predicateSlug,
        created_at: n.createdAt,
        created_by: n.createdBy,
        verified: n.verified,
        download_path: n.downloadPath,
        subject: { repo_path: path },
      });
    }
  }
  return out;
}

export const evidence = {
  /** Evidence attached to one stored file. */
  forSubject: (repo: string, path: string, signal?: AbortSignal) =>
    request<EvidenceList>(`${EV}/subject/${enc(repo)}/${encodePath(path)}`, { signal }).then(evidenceList),
  /** Evidence found by package coordinates and repository. */
  search: (query: EvidenceSearchQuery, signal?: AbortSignal) =>
    request<EvidenceList>(`${EV}/evidence-search`, { query, signal }).then(evidenceList),
  /** Evidence attached to a build run (`<name>:<number>`) or a release bundle version (`<name>:<version>`). */
  forEntity: (type: EvidenceEntity, id: string, project?: string, signal?: AbortSignal) =>
    request<EvidenceList>(`${EV}/entity/${type}/${enc(id)}`, { query: { project }, signal }).then(evidenceList),
  /** One record with its predicate, specification and signature. */
  byId: (id: string, signal?: AbortSignal) => request<EvidenceDetail>(`${EV}/evidence-by-id/${enc(id)}`, { signal }),
  remove: (id: string) => request<unknown>(`${EV}/evidence/${enc(id)}`, { method: "DELETE", text: true }),
  /** Evidence of the files in a release bundle version (GraphQL; errors in the answer become an ApiError). */
  bundleContent: async (name: string, version: string, project?: string, signal?: AbortSignal) => {
    const answer = await request<GraphqlAnswer<BundleContentEvidence>>("/onemodel/api/v1/graphql", {
      method: "POST",
      body: { query: BUNDLE_CONTENT_EVIDENCE, variables: { name, version, project: project ?? null } },
      signal,
    });
    const error = answer?.errors?.find((e) => e?.message)?.message;
    if (error && !answer?.data) throw new ApiError(200, error, answer);
    return contentEvidence(answer?.data);
  },
};
