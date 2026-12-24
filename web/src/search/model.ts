/**
 * Global search: the object types the header search covers, how a query is
 * run for each type and how results map onto app routes. Shared by the header
 * omnibox, the command palette and the `/search` result page.
 */
import { artifactory } from "../api/artifactory";
import { lifecycle } from "../api/lifecycle";
import type { MessageKey } from "../i18n/messages";

export const SEARCH_TYPES = ["artifacts", "packages", "builds", "releaseBundles"] as const;
export type SearchType = (typeof SEARCH_TYPES)[number];
/** What a search covers: one object type, or every type at once (the default). */
export const SEARCH_SCOPES = ["all", ...SEARCH_TYPES] as const;
export type SearchScope = (typeof SEARCH_SCOPES)[number];
export const DEFAULT_SEARCH_SCOPE: SearchScope = "all";

export const TYPE_LABEL: Record<SearchType, MessageKey> = {
  artifacts: "search.type.artifacts",
  packages: "search.type.packages",
  builds: "search.type.builds",
  releaseBundles: "search.type.releaseBundles",
};

export const SCOPE_LABEL: Record<SearchScope, MessageKey> = { all: "search.type.all", ...TYPE_LABEL };

/** `?type=` of the result page; a missing or unknown type searches everything. */
export function parseSearchScope(value: string | null | undefined): SearchScope {
  return (SEARCH_SCOPES as readonly string[]).includes(value ?? "") ? (value as SearchScope) : DEFAULT_SEARCH_SCOPE;
}

/** One search result, already resolved to the in-app page that shows it. */
export type SearchHit = { id: string; type: SearchType; label: string; detail?: string; to: string };

/**
 * Case-insensitive "contains" matcher for a query with `*` / `?` wildcards,
 * the same wildcard syntax the name and pattern searches accept.
 */
export function wildcardMatcher(query: string): (text: string) => boolean {
  const re = wildcardRegExp(query);
  return (text) => re.test(text);
}

/** `*` / `?` wildcard query as a case-insensitive RegExp; `whole` anchors it. */
export function wildcardRegExp(query: string, whole = false): RegExp {
  const source = query
    .trim()
    .split("")
    .map((c) => (c === "*" ? ".*" : c === "?" ? "." : c.replace(/[.+^${}()|[\]\\]/g, "\\$&")))
    .join("");
  return new RegExp(whole ? `^${source}$` : source, "i");
}

/** `.../api/storage/<repo>/<path>` (absolute or relative) → `{repo, path}`. */
export function storageUriToItem(uri: string): { repo: string; path: string } | null {
  let pathname = uri;
  try {
    pathname = new URL(uri, "http://local").pathname;
  } catch {
    /* keep as is */
  }
  const m = /\/api\/storage\/([^/]+)\/?(.*)$/.exec(pathname);
  if (!m) return null;
  return { repo: decodeURIComponent(m[1]), path: m[2].split("/").map(decodeURIComponent).join("/") };
}

const encodeSegments = (path: string) => path.split("/").filter(Boolean).map(encodeURIComponent).join("/");

export function artifactHits(uris: string[]): SearchHit[] {
  return uris.flatMap((uri) => {
    const item = storageUriToItem(uri);
    if (!item) return [];
    const name = item.path.split("/").pop() || item.path;
    return [
      {
        id: `artifacts:${item.repo}/${item.path}`,
        type: "artifacts" as const,
        label: name,
        detail: `${item.repo}/${item.path}`,
        to: `/artifacts/${encodeURIComponent(item.repo)}/${encodeSegments(item.path)}`,
      },
    ];
  });
}

/**
 * Package search runs a pattern search for paths containing the query; a
 * package is the first path segment that matches, so all files of one package
 * collapse into one hit.
 */
export function packageHits(query: string, files: string[]): SearchHit[] {
  const match = wildcardMatcher(query);
  const counts = new Map<string, number>();
  for (const file of files) {
    const name = file.split("/").find((seg) => seg && match(seg));
    if (name) counts.set(name, (counts.get(name) ?? 0) + 1);
  }
  return [...counts.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, count]) => ({
      id: `packages:${name}`,
      type: "packages" as const,
      label: name,
      detail: String(count),
      to: `/packages?q=${encodeURIComponent(name)}`,
    }));
}

export function packagePattern(query: string): string {
  const q = query.trim();
  return `*:**/*${q}*`;
}

/** Run one type's search. The project scope narrows builds and release bundles. */
export async function runSearch(
  type: SearchType,
  query: string,
  project: string | undefined,
  signal?: AbortSignal,
): Promise<SearchHit[]> {
  const q = query.trim();
  if (!q) return [];
  switch (type) {
    case "artifacts": {
      const results = await artifactory.searchArtifact(q.includes("*") || q.includes("?") ? q : `*${q}*`, undefined, signal);
      return artifactHits(results.map((r) => r.uri));
    }
    case "packages": {
      const res = await artifactory.searchPattern(packagePattern(q), signal);
      return packageHits(q, res.files);
    }
    case "builds": {
      const match = wildcardMatcher(q);
      const builds = await artifactory.listBuilds(project, signal);
      return builds
        .map((b) => ({ name: decodeURIComponent(b.uri.replace(/^\//, "")), lastStarted: b.lastStarted }))
        .filter((b) => match(b.name))
        .map((b) => ({
          id: `builds:${b.name}`,
          type: "builds" as const,
          label: b.name,
          detail: b.lastStarted,
          to: `/builds/${encodeURIComponent(b.name)}`,
        }));
    }
    case "releaseBundles": {
      const match = wildcardMatcher(q);
      const bundles = await lifecycle.releaseBundleNames(project, signal);
      return bundles
        .filter((b) => match(b.release_bundle_name))
        .map((b) => ({
          id: `releaseBundles:${b.release_bundle_name}`,
          type: "releaseBundles" as const,
          label: b.release_bundle_name,
          detail: b.release_bundle_version_latest,
          to: `/release-bundles/${encodeURIComponent(b.release_bundle_name)}`,
        }));
    }
  }
}

/** `/search?type=&q=` for a query, keeping the project scope; everything is the default, so it has no `type`. */
export function searchHref(type: SearchScope, query: string, project?: string): string {
  const p = new URLSearchParams(type === DEFAULT_SEARCH_SCOPE ? { q: query.trim() } : { type, q: query.trim() });
  if (project) p.set("project", project);
  return `/search?${p.toString()}`;
}
