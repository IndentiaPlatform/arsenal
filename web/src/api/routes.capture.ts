/**
 * Every backend call the API layer can make, as `METHOD /path/template`.
 *
 * Collected at run time rather than parsed from the source: each function the
 * API modules export is called with placeholder arguments while `fetch` and
 * `XMLHttpRequest` record the method and URL. Path segments built from a
 * placeholder become `:p`. Used by `routes.guard.test.ts` (the calls against
 * the probed backend route manifest) and by its probe mode, which writes that
 * manifest. Test-only: nothing in the app imports it.
 */

import { reindexPath } from "../repositories/editorModel";

/** Value every placeholder argument turns into when it ends up in a URL. */
export const PLACEHOLDER = "zz-route-probe";

/**
 * An argument that survives whatever an API function does with it: used as a
 * string or number it is {@link PLACEHOLDER}; a property read gives another
 * placeholder; array helpers see an empty array.
 */
function placeholder(): unknown {
  const target = function () {};
  const handler: ProxyHandler<typeof target> = {
    get(_t, prop) {
      if (prop === Symbol.toPrimitive) return () => PLACEHOLDER;
      if (prop === "toString" || prop === "valueOf" || prop === "toJSON") return () => PLACEHOLDER;
      if (prop === Symbol.iterator) return [][Symbol.iterator].bind([]);
      if (prop === "then") return undefined;
      if (prop === "length" || prop === "size") return 0;
      if (typeof prop === "string" && prop in Array.prototype && typeof (Array.prototype as unknown as Record<string, unknown>)[prop] === "function") {
        return (Array.prototype as unknown as Record<string, (...a: unknown[]) => unknown>)[prop].bind([]);
      }
      if (typeof prop === "string" && prop in String.prototype && typeof (String.prototype as unknown as Record<string, unknown>)[prop] === "function") {
        return (String.prototype as unknown as Record<string, (...a: unknown[]) => unknown>)[prop].bind(PLACEHOLDER);
      }
      return placeholder();
    },
    apply: () => placeholder(),
    has: () => false,
    ownKeys: () => ["prototype"],
  };
  return new Proxy(target, handler);
}

export type Call = { method: string; path: string };

/** `METHOD /template` of a recorded URL: query dropped, placeholder segments as `:p`. */
export function templateOf(method: string, url: string): string {
  const path = new URL(url, "http://ui.invalid").pathname
    .split("/")
    .map((s) => (decodeURIComponent(s).includes(PLACEHOLDER) ? ":p" : s))
    .join("/");
  return `${method.toUpperCase()} ${path}`;
}

type Recorder = { calls: string[]; restore: () => void };

function record(): Recorder {
  const calls: string[] = [];
  const realFetch = Object.getOwnPropertyDescriptor(globalThis, "fetch");
  const realXhr = Object.getOwnPropertyDescriptor(globalThis, "XMLHttpRequest");
  const recordFetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    calls.push(templateOf(init?.method ?? "GET", url));
    return new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } });
  }) as typeof fetch;
  Object.defineProperty(globalThis, "fetch", { value: recordFetch, configurable: true, writable: true });
  class RecordingXhr {
    upload = {} as XMLHttpRequestUpload;
    status = 200;
    responseText = "{}";
    withCredentials = false;
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onabort: (() => void) | null = null;
    open(method: string, url: string) {
      calls.push(templateOf(method, url));
    }
    setRequestHeader() {}
    getAllResponseHeaders() {
      return "";
    }
    abort() {}
    send() {
      queueMicrotask(() => this.onload?.());
    }
  }
  Object.defineProperty(globalThis, "XMLHttpRequest", { value: RecordingXhr, configurable: true, writable: true });
  return {
    calls,
    restore: () => {
      if (realFetch) Object.defineProperty(globalThis, "fetch", realFetch);
      if (realXhr) Object.defineProperty(globalThis, "XMLHttpRequest", realXhr);
    },
  };
}

/** Modules under `src/api` that make no calls of their own. */
const NOT_CALLERS = /\/(http|types|queries|prefixes|index|routes\.[a-z]+)\.ts$/;

const modules = import.meta.glob(["./*.ts", "!./*.test.ts"], { eager: true }) as Record<string, Record<string, unknown>>;

type Named = [name: string, fn: (...a: unknown[]) => unknown];

/** Functions reachable from a module export: the export itself, or the members of an exported object. */
function callables(name: string, value: unknown, depth = 0): Named[] {
  if (typeof value === "function") return [[name, value as (...a: unknown[]) => unknown]];
  if (!value || typeof value !== "object" || depth > 2) return [];
  return Object.entries(value).flatMap(([k, v]) => callables(`${name}.${k}`, v, depth + 1));
}

const P = () => placeholder();
/** Package types whose repositories have a reindex call (`reindexPath`). */
const REINDEX_TYPES = ["debian", "cran", "cargo", "conan", "conda", "gems", "helm", "npm", "nuget", "pypi", "terraform"] as const;
const each = <T,>(values: readonly T[], rest = 3) => values.map((v) => [v, ...Array.from({ length: rest }, P)]);
const POLICY_KINDS = ["packages", "builds", "bundles"] as const;
const MEMBER_KINDS = ["users", "groups"] as const;
const SEARCH_KINDS = ["prop", "checksum", "badChecksum", "gavc", "dates", "creation", "usage"] as const;

/**
 * Argument lists for functions whose argument is a path segment from a fixed
 * set (a union type): a placeholder there would make a path no route serves.
 * Keyed `<module>:<export>.<member>`; each list is one call.
 */
const ARGS: Record<string, unknown[][]> = {
  "scanning:scanning.report": each(["vulnerabilities","licenses","operationalRisks","violations"]),
  "cleanup:cleanup.get": each(POLICY_KINDS),
  "cleanup:cleanup.create": each(POLICY_KINDS),
  "cleanup:cleanup.update": each(POLICY_KINDS),
  "cleanup:cleanup.remove": each(POLICY_KINDS),
  "cleanup:cleanup.enablement": each(POLICY_KINDS),
  "cleanup:cleanup.run": each(POLICY_KINDS),
  "cleanup:cleanupPaths.policy": each(POLICY_KINDS),
  "projects:projects.members": MEMBER_KINDS.map((k) => [P(), k, P()]),
  "projects:projects.setMember": MEMBER_KINDS.map((k) => [P(), k, P(), []]),
  "projects:projects.removeMember": MEMBER_KINDS.map((k) => [P(), k, P()]),
  "artifactory:artifactory.reindex": REINDEX_TYPES.map((t) => [reindexPath(t, PLACEHOLDER)]),
  "artifactory:artifactory.searchAdvanced": SEARCH_KINDS.map((k) => [k, {}, undefined]),
  "hub:hub.discussions.list": ["model", "dataset"].map((k) => [k, P(), P()]),
  "hub:hub.discussions.create": ["model", "dataset"].map((k) => [k, P(), P(), P()]),
  "hub:hub.discussions.get": ["model", "dataset"].map((k) => [k, P(), P(), P()]),
  "hub:hub.discussions.patch": ["model", "dataset"].map((k) => [k, P(), P(), P(), P()]),
  "hub:hub.discussions.comment": ["model", "dataset"].map((k) => [k, P(), P(), P(), P()]),
  "hub:hub.discussions.editComment": ["model", "dataset"].map((k) => [k, P(), P(), P(), P(), P()]),
  "hub:hub.discussions.hideComment": ["model", "dataset"].map((k) => [k, P(), P(), P(), P()]),
  "hub:hub.discussions.merge": ["model", "dataset"].map((k) => [k, P(), P(), P()]),
  "hub:hub.discussions.status": ["model", "dataset"].map((k) => [k, P(), P(), P(), P()]),
  "hub:hub.discussions.title": ["model", "dataset"].map((k) => [k, P(), P(), P(), P()]),
};

/** `<module>:<name>` of every exported API function, mapped to the calls it made. */
export async function captureCallers(): Promise<Map<string, string[]>> {
  const rec = record();
  const out = new Map<string, string[]>();
  try {
    for (const [file, mod] of Object.entries(modules)) {
      if (NOT_CALLERS.test(file)) continue;
      const moduleName = file.replace(/^\.\//, "").replace(/\.ts$/, "");
      for (const [name, fn] of Object.entries(mod).flatMap(([k, v]) => callables(k, v))) {
        const key = `${moduleName}:${name}`;
        const argLists = ARGS[key] ?? [Array.from({ length: Math.max(fn.length, 4) }, P)];
        const from = rec.calls.length;
        for (const args of argLists) {
          try {
            await Promise.resolve(fn(...args)).catch(() => undefined);
          } catch {
            // A pure helper that rejects placeholder input: it makes no call.
          }
        }
        const made = [...new Set(rec.calls.slice(from))];
        if (made.length) out.set(key, made);
      }
    }
  } finally {
    rec.restore();
  }
  return out;
}

/** Every distinct call the API layer makes, sorted. */
export async function captureCalls(): Promise<string[]> {
  return [...new Set([...(await captureCallers()).values()].flat())].sort();
}
