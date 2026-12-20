/**
 * Shared helpers of the artifact browser: repository class, the cache
 * repository of a remote, package icons, path forms and the folder-listing
 * timeout.
 */
import type { LucideIcon } from "lucide-react";
import { Archive, Box, Coffee, Container, Package, Ship } from "lucide-react";
import type { RepositorySummary } from "../api";

export type RepoClassName = "local" | "remote" | "virtual" | "federated";

export const repoClass = (r: Pick<RepositorySummary, "type">): RepoClassName => {
  const c = r.type.toLowerCase();
  return c === "remote" || c === "virtual" || c === "federated" ? c : "local";
};

/** Storage repository that holds what a remote has cached. */
export const cacheRepo = (key: string) => `${key}-cache`;

const ICONS: Record<string, LucideIcon> = {
  docker: Container,
  oci: Container,
  helm: Ship,
  maven: Coffee,
  gradle: Coffee,
  ivy: Coffee,
  sbt: Coffee,
  generic: Archive,
  npm: Box,
};

export const packageIcon = (packageType: string): LucideIcon => ICONS[packageType.toLowerCase()] ?? Package;

/** "/a/b/" or "a/b" → "a/b". */
export const trimSlashes = (p: string) => p.replace(/^\/+|\/+$/g, "");

/** How long one folder listing may take before the browser shows an error with a retry. */
export const LIST_TIMEOUT_MS = 45_000;

/** A folder listing that did not answer within {@link LIST_TIMEOUT_MS}. */
export class ListTimeoutError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ListTimeoutError";
  }
}

/**
 * Run `call` with a signal that aborts after `ms`. A call cut off that way
 * rejects with a {@link ListTimeoutError} carrying `message`, so the browser
 * shows its error state (with a retry) instead of loading rows forever.
 */
export async function withTimeout<T>(call: (signal: AbortSignal) => Promise<T>, ms: number, message: string): Promise<T> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), ms);
  try {
    return await call(controller.signal);
  } catch (e) {
    if (controller.signal.aborted) throw new ListTimeoutError(message);
    throw e;
  } finally {
    clearTimeout(timer);
  }
}
