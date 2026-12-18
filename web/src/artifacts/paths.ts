/**
 * Artifact browser URLs: `/artifacts/<repo>/<path>`. A folder ends in "/",
 * a file does not; the repository root is `/artifacts/<repo>/`.
 */
import { trimSlashes } from "./adapter";

const segments = (p: string) => trimSlashes(p).split("/").filter(Boolean).map(encodeURIComponent).join("/");

export function artifactsUrl(repo: string, path = "", folder = true, search = ""): string {
  const rel = segments(path);
  const tail = rel ? `${rel}${folder ? "/" : ""}` : "";
  const qs = search && !search.startsWith("?") ? `?${search}` : search;
  return `/artifacts/${encodeURIComponent(repo)}/${tail}${qs}`;
}

/** Splits the route splat into the folder the browser shows and the file, if any. */
export function parseSplat(splat: string): { folder: string; file?: string } {
  if (!splat || splat.endsWith("/")) return { folder: trimSlashes(splat) };
  const t = trimSlashes(splat);
  const at = t.lastIndexOf("/");
  return { folder: at < 0 ? "" : t.slice(0, at), file: t };
}
