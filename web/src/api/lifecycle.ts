/** `/lifecycle/api/v2/...` — release bundles (v2) and their promotions. */
import { request, upload } from "./http";
import type {
  PromotionAnswer,
  PromotionRecords,
  PromotionRequest,
  PromotionStatus,
  ReleaseBundleArtifacts,
  ReleaseBundleCreateAnswer,
  ReleaseBundleCreateRequest,
  ReleaseBundleExportRequest,
  ReleaseBundleExportStatus,
  ReleaseBundleImportAnswer,
  ReleaseBundleGroups,
  ReleaseBundleNames,
  ReleaseBundleRecord,
  ReleaseBundleRecords,
  ReleaseBundlePatch,
  ReleaseBundleSignature,
  ReleaseBundleStatus,
  ReleaseBundleVersion,
} from "./types";

const LC = "/lifecycle/api/v2";
const name = (n: string) => encodeURIComponent(n);

export const lifecycle = {
  /** Release bundle (v2) names created here, optionally of one project. */
  releaseBundleNames: (project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleNames>(`${LC}/release_bundle/names`, { query: { project }, signal }).then(
      (r) => r?.release_bundles ?? [],
    ),
  /** Release bundles received from other sites, optionally of one project. */
  receivedBundles: (project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleNames>(`${LC}/release_bundle/received`, { query: { project }, signal }).then(
      (r) => r?.release_bundles ?? [],
    ),
  /** Per-bundle summary: number of versions, stages and statuses. */
  bundleGroups: (project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleGroups>(`${LC}/release_bundle/groups`, { query: { project }, signal }).then(
      (r) => r?.release_bundles ?? r?.groups ?? [],
    ),
  /** The versions of one bundle. */
  bundleRecords: (bundle: string, project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleRecords>(`${LC}/release_bundle/records/${name(bundle)}`, { query: { project }, signal }).then((r) => ({
      versions: r?.release_bundles ?? [],
      total: r?.total ?? r?.release_bundles?.length ?? 0,
    })),
  /** The latest version of one bundle. */
  latestRecord: (bundle: string, project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleRecord>(`${LC}/release_bundle/records/${name(bundle)}/latest`, { query: { project }, signal }),
  /**
   * Creates a release bundle version (`async=true`: the server answers at once
   * and the version shows as processing). The signing key travels in the
   * `X-JFrog-Signing-Key-Name` header; none = the server's default key.
   */
  createBundle: (body: ReleaseBundleCreateRequest, opts: { project?: string; signingKey?: string } = {}) =>
    request<ReleaseBundleCreateAnswer>(`${LC}/release_bundle`, {
      method: "POST",
      query: { project: opts.project, async: "true" },
      body,
      headers: opts.signingKey ? { "X-JFrog-Signing-Key-Name": opts.signingKey } : undefined,
    }),
  /** Promotions of a bundle, or of one version (newest first is not guaranteed). */
  promotionRecords: (bundle: string, version?: string, project?: string, signal?: AbortSignal) =>
    request<PromotionRecords>(`${LC}/promotion/records/${name(bundle)}${version ? `/${name(version)}` : ""}`, { query: { project }, signal }).then(
      (r) => r?.promotions ?? [],
    ),
  /** One version with its creation spec, properties and files (task 8.3). */
  bundleVersion: (bundle: string, version: string, project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleVersion>(`${LC}/release_bundle/records/${name(bundle)}/${name(version)}`, { query: { project }, signal }),
  /** Creation status of one version. */
  versionStatus: (bundle: string, version: string, project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleStatus>(`${LC}/release_bundle/statuses/${name(bundle)}/${name(version)}`, { query: { project }, signal }),
  /** Signature of one version. */
  versionSignature: (bundle: string, version: string, project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleSignature>(`${LC}/release_bundle/signatures/${name(bundle)}/${name(version)}`, { query: { project }, signal }),
  /** Files of a version received from another site. */
  receivedArtifacts: (bundle: string, version: string, project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleArtifacts>(`${LC}/release_bundle/received/${name(bundle)}/${name(version)}/artifacts`, { query: { project }, signal }).then(
      (r) => r?.artifacts ?? [],
    ),
  /** Sets the tag of a version; `deleteTag` removes it. */
  setTag: (bundle: string, version: string, tag: string, project?: string) =>
    request<unknown>(`${LC}/release_bundle/records/${name(bundle)}/${name(version)}/tag`, { method: "PUT", query: { project }, body: { tag } }),
  deleteTag: (bundle: string, version: string, project?: string) =>
    request<unknown>(`${LC}/release_bundle/records/${name(bundle)}/${name(version)}/tag`, { method: "DELETE", query: { project } }),
  /** Sets or deletes properties of a version. */
  patchVersion: (body: ReleaseBundlePatch, project?: string) =>
    request<unknown>(`${LC}/release_bundle`, { method: "PATCH", query: { project }, body }),
  /** Deletes a version (synchronously, so the page can leave once it is gone). */
  deleteVersion: (bundle: string, version: string, project?: string) =>
    request<unknown>(`${LC}/release_bundle/records/${name(bundle)}/${name(version)}`, { method: "DELETE", query: { project, async: "false" } }),
  /** Undoes the version's latest promotion: it returns to the stage it was in before `from`. */
  rollback: (bundle: string, version: string, from: string, project?: string) =>
    request<unknown>(`${LC}/promotion/rollback/${name(bundle)}/${name(version)}`, { method: "POST", query: { project }, body: { from_environment: from } }),
  /**
   * Promotes a version to a stage (task 8.4): `operation` copy or move,
   * `async=true` (follow it with `promotionStatus`), the signing key in the
   * `X-JFrog-Signing-Key-Name` header; none = the server's default key.
   */
  promote: (
    bundle: string,
    version: string,
    body: PromotionRequest,
    opts: { project?: string; operation?: "copy" | "move"; signingKey?: string } = {},
  ) =>
    request<PromotionAnswer>(`${LC}/promotion/records/${name(bundle)}/${name(version)}`, {
      method: "POST",
      query: { project: opts.project, operation: opts.operation ?? "copy", async: "true" },
      body,
      headers: opts.signingKey ? { "X-JFrog-Signing-Key-Name": opts.signingKey } : undefined,
    }),
  /** Status of one promotion, identified by its `created_millis`. */
  promotionStatus: (bundle: string, version: string, id: string, project?: string, signal?: AbortSignal) =>
    request<PromotionStatus>(`${LC}/promotion/statuses/${name(bundle)}/${name(version)}/${encodeURIComponent(id)}`, { query: { project }, signal }),
  bundlesByEnvironment: (environment: string, signal?: AbortSignal) =>
    request<unknown>(`${LC}/promotion/release-bundles-by-environment/${encodeURIComponent(environment)}`, { signal }),
  /** Starts the export of a version to a zip archive (task 8.5), optionally with path mappings; follow it with `exportStatus`. */
  exportVersion: (bundle: string, version: string, body: ReleaseBundleExportRequest, project?: string) =>
    request<ReleaseBundleExportStatus>(`${LC}/release_bundle/export/${name(bundle)}/${name(version)}`, { method: "POST", query: { project }, body }),
  /** State of the version's export and, once completed, where its archive is. */
  exportStatus: (bundle: string, version: string, project?: string, signal?: AbortSignal) =>
    request<ReleaseBundleExportStatus>(`${LC}/release_bundle/export/${name(bundle)}/${name(version)}/status`, { query: { project }, signal }),
  /** Deletes the version's export archive. */
  deleteExport: (bundle: string, version: string, project?: string) =>
    request<unknown>(`${LC}/release_bundle/export/${name(bundle)}/${name(version)}`, { method: "DELETE", query: { project } }),
  /** Imports an exported archive (zip) from another site, with upload progress. */
  importArchive: (file: Blob, opts: { project?: string; onProgress?: (fraction: number) => void; signal?: AbortSignal } = {}) =>
    upload<ReleaseBundleImportAnswer>(`${LC}/release_bundle/import${opts.project ? `?project=${encodeURIComponent(opts.project)}` : ""}`, file, {
      method: "POST",
      headers: { "Content-Type": "application/zip" },
      onProgress: opts.onProgress,
      signal: opts.signal,
    }).then((r) => r.data),
};
