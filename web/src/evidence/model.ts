/** Pure helpers of the shared Evidence tab (task 8.7). */
import type { EvidenceDetail, EvidenceRecord } from "../api/types";

/** Evidence files longer than this are offered as a download instead of rendered. */
export const MAX_RENDERED_LINES = 3000;

export type EvidenceRow = {
  id: string;
  /** Short type: the predicate slug, or the last part of the predicate type. */
  type: string;
  predicateType?: string;
  provider?: string;
  /** What the evidence is attached to: a file path or the entity. */
  subject: string;
  created?: string;
  createdBy?: string;
  verified: boolean;
  /** `bundle`: the release bundle version's own; `content`: one of its files. */
  origin?: "bundle" | "content";
};

/** Known providers by predicate type host; anything else shows the host. */
const PROVIDERS: [RegExp, string][] = [
  [/(^|\.)slsa\.dev$/, "SLSA"],
  [/(^|\.)github\.com$/, "GitHub"],
  [/(^|\.)gitlab\.com$/, "GitLab"],
  [/(^|\.)in-toto\.io$/, "in-toto"],
  [/(^|\.)cyclonedx\.org$/, "CycloneDX"],
  [/(^|\.)spdx\.dev$/, "SPDX"],
  [/(^|\.)sigstore\.dev$/, "Sigstore"],
];

export function provider(predicateType?: string): string | undefined {
  if (!predicateType) return undefined;
  let host: string;
  try {
    host = new URL(predicateType).hostname.toLowerCase();
  } catch {
    return undefined;
  }
  return PROVIDERS.find(([re]) => re.test(host))?.[1] ?? host;
}

/** `https://slsa.dev/provenance/v1` → `provenance`; a slug wins. */
export function shortType(e: Pick<EvidenceRecord, "predicate_slug" | "predicate_type" | "name">): string {
  if (e.predicate_slug?.trim()) return e.predicate_slug.trim();
  const type = e.predicate_type?.trim();
  if (type) {
    const parts = type.replace(/[?#].*$/, "").split("/").filter(Boolean);
    const last = parts.at(-1) ?? type;
    // `…/provenance/v1`: skip a trailing version segment.
    return /^v\d+(\.\d+)*$/i.test(last) && parts.length > 1 ? parts.at(-2)! : last;
  }
  return e.name?.trim() || "";
}

export function toRow(e: EvidenceRecord, fallbackSubject: string, origin?: EvidenceRow["origin"]): EvidenceRow {
  return {
    id: e.id,
    type: shortType(e),
    predicateType: e.predicate_type,
    provider: provider(e.predicate_type),
    subject: e.subject?.repo_path?.replace(/^\/+/, "") || e.subject?.entity || fallbackSubject,
    created: e.created_at,
    createdBy: e.created_by,
    verified: e.verified === true,
    origin,
  };
}

/** Rows newest first; the same id listed twice is kept once (the first wins). */
export function evidenceRows(groups: { records: EvidenceRecord[]; subject: string; origin?: EvidenceRow["origin"] }[]): EvidenceRow[] {
  const seen = new Set<string>();
  const rows: EvidenceRow[] = [];
  for (const g of groups) {
    for (const e of g.records) {
      if (seen.has(e.id)) continue;
      seen.add(e.id);
      rows.push(toRow(e, g.subject, g.origin));
    }
  }
  const time = (r: EvidenceRow) => (r.created ? Date.parse(r.created) || 0 : 0);
  return rows.sort((a, b) => time(b) - time(a));
}

/** Rows whose subject is (or lies under) `subject`. */
export function bySubject(rows: EvidenceRow[], subject: string | null | undefined): EvidenceRow[] {
  const s = subject?.replace(/^\/+/, "").trim();
  if (!s) return rows;
  return rows.filter((r) => r.subject === s || r.subject.startsWith(`${s.replace(/\/+$/, "")}/`));
}

export const prettyJson = (v: unknown): string => (typeof v === "string" ? v : JSON.stringify(v ?? null, null, 2));
export const lineCount = (text: string): number => (text === "" ? 0 : text.split("\n").length);

/** What the viewer shows for a document: the text, or only its size when it is too long to render. */
export function viewable(v: unknown, max = MAX_RENDERED_LINES): { text: string; lines: number; tooLong: boolean } {
  const text = prettyJson(v);
  const lines = lineCount(text);
  return { text, lines, tooLong: lines > max };
}

/** File name of a downloaded record: `<type>-<id>.json`, safe characters only. */
export function downloadName(e: Pick<EvidenceDetail, "id" | "predicate_slug" | "predicate_type" | "name">): string {
  const base = [shortType(e), e.id].filter(Boolean).join("-").replace(/[^A-Za-z0-9._-]+/g, "_");
  return `${base || "evidence"}.json`;
}

/** The file saved by Download: the whole record (predicate, specification and signature). */
export const downloadBody = (e: EvidenceDetail): string => JSON.stringify(e, null, 2);
