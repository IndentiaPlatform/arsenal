/**
 * Router base. The bundle is served from the static root by default; set
 * `ARSENAL_BASE_PATH` at build time (e.g. `/ui/`) to mount it elsewhere.
 * Vite exposes it as `import.meta.env.BASE_URL`.
 */
export const BASENAME = (import.meta.env.BASE_URL ?? "/").replace(/\/+$/, "") || "/";

/** Prefix an app path with the base, for plain `href`s outside the router. */
export function withBase(path: string): string {
  return BASENAME === "/" ? path : `${BASENAME}${path}`;
}
