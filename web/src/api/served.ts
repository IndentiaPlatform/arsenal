/**
 * Which backend calls this server routes, from `backend-routes.json`: the
 * manifest `scripts/probe-routes.mjs` writes by probing a running backend for
 * every call the API layer makes. A feature whose call is unserved (501, a
 * body-less 405 or 404 from the router, or the Enterprise Plus refusal) is
 * hidden instead of failing when used.
 *
 * `routes.guard.test.ts` keeps this honest: new calls require a probe or explicit
 * source-only registration in source-routes.json, every unserved call must be gated by a `served(...)` check in the
 * UI, and every `served(...)` argument must be a real web call.
 *
 * Mock mode (`VITE_MOCK=1`) and the unit tests (`VITE_SHOW_UNSERVED=1`, set in
 * vitest.config.ts) show every feature: the mocks serve them all.
 */
import manifest from "./backend-routes.json";

/** `METHOD /path/template` of a backend call, `:p` for a variable segment. */
export type Call = `${"GET" | "PUT" | "POST" | "DELETE" | "PATCH"} /${string}`;

const UNSERVED: ReadonlySet<string> = new Set(manifest.unserved);

/** Every unserved call of the manifest. */
export const unservedCalls = (): readonly string[] => manifest.unserved;

function showAll(): boolean {
  return import.meta.env.VITE_MOCK === "1" || import.meta.env.VITE_SHOW_UNSERVED === "1";
}

/** Whether this server routes `call` (always true in mock mode and unit tests). */
export function served(call: Call): boolean {
  return showAll() || !UNSERVED.has(call);
}

/** Whether this server routes every one of `calls`. */
export function servedAll(...calls: Call[]): boolean {
  return calls.every(served);
}

/** The system configuration document: read, and patched by the descriptor pages. */
export const SYSTEM_CONFIG: Call[] = ["GET /artifactory/api/system/configuration", "PATCH /artifactory/api/system/configuration"];
