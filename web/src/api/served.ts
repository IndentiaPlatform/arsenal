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

/**
 * Calls only the standalone IndentiaDB runtime (`ARSENAL_RUNTIME=indentiadb`)
 * routes. The probe runs against the full registry, which leaves them
 * unserved; on the native runtime (`runtime: "indentiadb"` in `/auth/me`) they
 * are served. The Shell reports the runtime through {@link setNativeRuntime}.
 */
export const NATIVE_CALLS: readonly Call[] = [
  "GET /api/v1/me",
  "GET /api/v1/models/sources",
  "GET /api/v1/models/catalog/:p",
  "POST /api/v1/models/sync",
  "GET /api/v1/models/sync/:p",
  "DELETE /api/v1/models/sync/:p",
  "GET /api/v1/models/snapshots/:p",
  "POST /api/v1/models/snapshots/:p/evidence",
  "POST /api/v1/models/snapshots/:p/decision",
  "GET /api/v1/containers",
  "POST /api/v1/containers",
  "GET /api/v1/containers/evidence",
  "GET /api/v1/containers/manifest",
  "GET /api/v1/jobs",
  "POST /api/v1/jobs",
  "GET /api/v1/jobs/:p",
  "GET /api/v1/supply-chain",
  "GET /api/hub/repos",
  "GET /api/hub/upstreams",
  "GET /api/hub/access-requests",
  "GET /api/collections",
  "GET /api/v1/me/ollama-keys",
  "GET /api/hub/imports",
];
const NATIVE: ReadonlySet<string> = new Set(NATIVE_CALLS);
/** The model hub: the model pages need both. */
export const MODEL_HUB: Call[] = ["GET /api/v1/models/sources", "GET /api/v1/models/catalog/:p"];

let nativeRuntime = false;
/** Record which runtime answered `/auth/me` (the Shell calls this on every render). */
export function setNativeRuntime(native: boolean): void {
  nativeRuntime = native;
}

/** Every unserved call of the manifest. */
export const unservedCalls = (): readonly string[] => manifest.unserved;

function showAll(): boolean {
  return import.meta.env.VITE_MOCK === "1" || import.meta.env.VITE_SHOW_UNSERVED === "1";
}

/** Whether this server routes `call` (always true in mock mode and unit tests). */
export function served(call: Call): boolean {
  if (showAll()) return true;
  return NATIVE.has(call) ? nativeRuntime : !UNSERVED.has(call);
}

/** Whether this server routes every one of `calls`. */
export function servedAll(...calls: Call[]): boolean {
  return calls.every(served);
}

/** The system configuration document: read, and patched by the descriptor pages. */
export const SYSTEM_CONFIG: Call[] = ["GET /artifactory/api/system/configuration", "PATCH /artifactory/api/system/configuration"];
