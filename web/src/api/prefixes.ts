/**
 * Top-level path prefixes of every backend surface the UI calls. The dev
 * server proxies exactly these (vite.config.ts), and a front that mounts the
 * UI under `VITE_API_BASE` must strip that base for each of them.
 * `prefixes.test.ts` fails when an API module calls a path outside this list.
 */
export const API_PREFIXES = [
  "/artifactory",
  "/access",
  "/lifecycle",
  "/event",
  "/evidence",
  "/onemodel",
  "/router",
  "/api",
  "/xray",
] as const;
