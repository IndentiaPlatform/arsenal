/** react-query options of the Release Lifecycle pages (task 8.1). Invalidate `bundleKeys.all` after a change. */
import { queryOptions } from "@tanstack/react-query";
import { ApiError, lifecycle, stages } from "../api";
import type { ReleaseBundleExportStatus } from "../api/types";

export const bundleKeys = {
  all: ["release-bundles"] as const,
  names: (project?: string) => ["release-bundles", "names", project ?? null] as const,
  received: (project?: string) => ["release-bundles", "received", project ?? null] as const,
  groups: (project?: string) => ["release-bundles", "groups", project ?? null] as const,
  records: (name: string, project?: string) => ["release-bundles", "records", project ?? null, name] as const,
  latest: (name: string, project?: string) => ["release-bundles", "latest", project ?? null, name] as const,
  promotions: (name: string, project?: string) => ["release-bundles", "promotions", project ?? null, name] as const,
};

/** The promotions of every version of a bundle (stages board, task 8.4). */
export const bundlePromotions = (name: string, project?: string) =>
  queryOptions({ queryKey: bundleKeys.promotions(name, project), queryFn: ({ signal }) => lifecycle.promotionRecords(name, undefined, project, signal) });

/** The lifecycle of the global scope or of one project (task 8.4; edited by task 8.6, which invalidates `["lifecycle"]`). */
export const lifecycleOf = (project?: string) =>
  queryOptions({ queryKey: ["lifecycle", project ?? null] as const, queryFn: ({ signal }) => stages.lifecycle(project, signal) });

export const bundleNames = (project?: string) =>
  queryOptions({ queryKey: bundleKeys.names(project), queryFn: ({ signal }) => lifecycle.releaseBundleNames(project, signal) });

export const receivedBundles = (project?: string) =>
  queryOptions({ queryKey: bundleKeys.received(project), queryFn: ({ signal }) => lifecycle.receivedBundles(project, signal) });

export const bundleGroups = (project?: string) =>
  queryOptions({ queryKey: bundleKeys.groups(project), queryFn: ({ signal }) => lifecycle.bundleGroups(project, signal) });

export const bundleRecords = (name: string, project?: string) =>
  queryOptions({ queryKey: bundleKeys.records(name, project), queryFn: ({ signal }) => lifecycle.bundleRecords(name, project, signal) });

export const latestRecord = (name: string, project?: string) =>
  queryOptions({ queryKey: bundleKeys.latest(name, project), queryFn: ({ signal }) => lifecycle.latestRecord(name, project, signal) });

/** Keys of one version (task 8.3); all start with `bundleKeys.all`, so a bundle change refreshes them. */
export const versionKeys = {
  version: (name: string, version: string, project?: string) => ["release-bundles", "version", project ?? null, name, version] as const,
  part: (part: "status" | "signature" | "promotions" | "received" | "export", name: string, version: string, project?: string) =>
    ["release-bundles", "version", project ?? null, name, version, part] as const,
};

export const bundleVersion = (name: string, version: string, project?: string) =>
  queryOptions({ queryKey: versionKeys.version(name, version, project), queryFn: ({ signal }) => lifecycle.bundleVersion(name, version, project, signal) });

export const versionStatus = (name: string, version: string, project?: string) =>
  queryOptions({ queryKey: versionKeys.part("status", name, version, project), queryFn: ({ signal }) => lifecycle.versionStatus(name, version, project, signal) });

export const versionSignature = (name: string, version: string, project?: string) =>
  queryOptions({ queryKey: versionKeys.part("signature", name, version, project), queryFn: ({ signal }) => lifecycle.versionSignature(name, version, project, signal) });

export const versionPromotions = (name: string, version: string, project?: string) =>
  queryOptions({ queryKey: versionKeys.part("promotions", name, version, project), queryFn: ({ signal }) => lifecycle.promotionRecords(name, version, project, signal) });

export const receivedArtifacts = (name: string, version: string, project?: string) =>
  queryOptions({ queryKey: versionKeys.part("received", name, version, project), queryFn: ({ signal }) => lifecycle.receivedArtifacts(name, version, project, signal) });

/** The version's export (task 8.5); a 404 means it was never exported. */
export const exportStatus = (name: string, version: string, project?: string) =>
  queryOptions({
    queryKey: versionKeys.part("export", name, version, project),
    queryFn: ({ signal }) =>
      lifecycle.exportStatus(name, version, project, signal).catch((e: unknown): ReleaseBundleExportStatus => {
        if (e instanceof ApiError && e.status === 404) return { status: "NOT_TRIGGERED" };
        throw e;
      }),
  });
