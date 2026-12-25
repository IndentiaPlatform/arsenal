/**
 * Recent searches and opened results for the command palette, kept on this
 * device (localStorage), newest first.
 */
import { SEARCH_SCOPES, type SearchScope } from "./model";

export const RECENT_KEY = "arsenal.search.recent";
export const RECENT_MAX = 8;

/** `query` entries re-run a search (of one type or everything); `item` entries reopen a result. */
export type RecentEntry = { kind: "query" | "item"; type: SearchScope; label: string; to: string };

function valid(e: unknown): e is RecentEntry {
  if (!e || typeof e !== "object") return false;
  const r = e as Record<string, unknown>;
  return (
    (r.kind === "query" || r.kind === "item") &&
    (SEARCH_SCOPES as readonly unknown[]).includes(r.type) &&
    typeof r.label === "string" &&
    typeof r.to === "string" &&
    r.to.startsWith("/")
  );
}

export function readRecent(): RecentEntry[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter(valid).slice(0, RECENT_MAX) : [];
  } catch {
    return [];
  }
}

export function pushRecent(entry: RecentEntry): RecentEntry[] {
  const next = [entry, ...readRecent().filter((e) => !(e.kind === entry.kind && e.to === entry.to))].slice(0, RECENT_MAX);
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    /* storage full or disabled: recent items are a convenience */
  }
  return next;
}

export function clearRecent() {
  try {
    localStorage.removeItem(RECENT_KEY);
  } catch {
    /* ignore */
  }
}
