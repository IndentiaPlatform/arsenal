/**
 * Advanced artifact search (task 4.2): the criteria of one search, how they
 * are kept in the URL (`/search?type=artifacts&adv=<kind>&…`), how each one
 * is checked, shown as chips and run against the search API.
 */
import { artifactory } from "../api/artifactory";
import type { ArtifactSearchInfo } from "../api/types";
import type { MessageKey } from "../i18n/messages";
import { infoRows, sortRows, type ArtifactRow } from "./artifactSearch";
import { storageUriToItem } from "./model";

export type ChecksumAlgo = "md5" | "sha1" | "sha256";
export type DateField = "created" | "modified" | "downloaded";
export type Gavc = { g?: string; a?: string; v?: string; c?: string };

export type AdvancedQuery =
  | { kind: "prop"; props: [string, string][] }
  | { kind: "checksum"; algo: ChecksumAlgo; sum: string }
  | { kind: "badChecksum"; algo: "md5" | "sha1" }
  | ({ kind: "gavc" } & Gavc)
  | { kind: "dates"; field: DateField; from?: string; to?: string }
  | { kind: "archive"; entry: string }
  | { kind: "usage"; since: string };

export type AdvancedKind = AdvancedQuery["kind"];
/** The panel's forms; the bad-checksum search lives in the Checksum form. */
export const ADVANCED_TABS = ["prop", "checksum", "gavc", "dates", "archive", "usage"] as const;
export type AdvancedTab = (typeof ADVANCED_TABS)[number];
export const tabOf = (kind: AdvancedKind): AdvancedTab => (kind === "badChecksum" ? "checksum" : kind);

export const CHECKSUM_ALGOS: ChecksumAlgo[] = ["sha256", "sha1", "md5"];
export const DATE_FIELDS: DateField[] = ["created", "modified", "downloaded"];
export const GAVC_KEYS = ["g", "a", "v", "c"] as const;
const HEX_LENGTH: Record<ChecksumAlgo, number> = { md5: 32, sha1: 40, sha256: 64 };

/** URL parameters an advanced search owns; a new search replaces all of them. */
export const ADVANCED_PARAMS = ["adv", "p", "algo", "sum", "g", "a", "v", "c", "field", "from", "to", "entry", "since"];

const isDate = (d: string | undefined): d is string => !!d && /^\d{4}-\d{2}-\d{2}$/.test(d) && !Number.isNaN(Date.parse(d));

/** Reads the search from the URL; `undefined` when there is none. */
export function parseAdvanced(params: URLSearchParams): AdvancedQuery | undefined {
  const get = (k: string) => params.get(k)?.trim() || undefined;
  switch (params.get("adv")) {
    case "prop":
      return {
        kind: "prop",
        props: params.getAll("p").map((p) => {
          const at = p.indexOf("=");
          return (at < 0 ? [p.trim(), ""] : [p.slice(0, at).trim(), p.slice(at + 1).trim()]) as [string, string];
        }),
      };
    case "checksum": {
      const algo = get("algo");
      return { kind: "checksum", algo: algo === "md5" || algo === "sha1" ? algo : "sha256", sum: (get("sum") ?? "").toLowerCase() };
    }
    case "badChecksum":
      return { kind: "badChecksum", algo: get("algo") === "md5" ? "md5" : "sha1" };
    case "gavc":
      return { kind: "gavc", g: get("g"), a: get("a"), v: get("v"), c: get("c") };
    case "dates": {
      const field = get("field");
      return { kind: "dates", field: field === "modified" || field === "downloaded" ? field : "created", from: get("from"), to: get("to") };
    }
    case "archive":
      return { kind: "archive", entry: get("entry") ?? "" };
    case "usage":
      return { kind: "usage", since: get("since") ?? "" };
    default:
      return undefined;
  }
}

/** The URL for a search: the advanced criteria replace the name query, page 1. */
export function advancedParams(query: AdvancedQuery | undefined, base: URLSearchParams): URLSearchParams {
  const next = new URLSearchParams(base);
  // `nl` is a natural-language question (NaturalSearch.tsx): advanced criteria replace it too.
  for (const k of [...ADVANCED_PARAMS, "q", "page", "nl"]) next.delete(k);
  next.set("type", "artifacts");
  if (!query) return next;
  next.set("adv", query.kind);
  const set = (k: string, v: string | undefined) => {
    if (v) next.set(k, v);
  };
  switch (query.kind) {
    case "prop":
      for (const [k, v] of query.props) next.append("p", `${k}=${v}`);
      break;
    case "checksum":
      set("algo", query.algo);
      set("sum", query.sum);
      break;
    case "badChecksum":
      set("algo", query.algo);
      break;
    case "gavc":
      for (const k of GAVC_KEYS) set(k, query[k]);
      break;
    case "dates":
      set("field", query.field);
      set("from", query.from);
      set("to", query.to);
      break;
    case "archive":
      set("entry", query.entry);
      break;
    case "usage":
      set("since", query.since);
      break;
  }
  return next;
}

/** What is wrong with the criteria, or `undefined` when they can run. */
export function validateAdvanced(query: AdvancedQuery): MessageKey | undefined {
  switch (query.kind) {
    case "prop": {
      if (query.props.length === 0) return "search.adv.error.propNone";
      if (query.props.some(([k, v]) => !k || !v)) return "search.adv.error.propEmpty";
      const keys = query.props.map(([k]) => k);
      return new Set(keys).size !== keys.length ? "search.adv.error.propDuplicate" : undefined;
    }
    case "checksum":
      return new RegExp(`^[0-9a-f]{${HEX_LENGTH[query.algo]}}$`).test(query.sum) ? undefined : `search.adv.error.checksum.${query.algo}`;
    case "badChecksum":
      return undefined;
    case "gavc":
      return query.g || query.a ? undefined : "search.adv.error.gavc";
    case "dates":
      if (!query.from && !query.to) return "search.adv.error.datesNone";
      if ((query.from && !isDate(query.from)) || (query.to && !isDate(query.to))) return "search.adv.error.date";
      return query.from && query.to && query.from > query.to ? "search.adv.error.dateOrder" : undefined;
    case "archive":
      return query.entry ? undefined : "search.adv.error.archive";
    case "usage":
      return isDate(query.since) ? undefined : "search.adv.error.date";
  }
}

/** One chip of the shown criteria; `without` is the search with it removed (`undefined`: nothing left). */
export type AdvancedChip = { id: string; label: MessageKey; values: Record<string, string>; without: AdvancedQuery | undefined };

export function advancedChips(query: AdvancedQuery): AdvancedChip[] {
  const keep = (next: AdvancedQuery) => (validateAdvanced(next) ? undefined : next);
  switch (query.kind) {
    case "prop":
      return query.props.map(([key, value], i) => ({
        id: `p${i}`,
        label: "search.adv.chip.prop",
        values: { key, value },
        without: keep({ kind: "prop", props: query.props.filter((_, j) => j !== i) }),
      }));
    case "checksum":
      return [{ id: "sum", label: "search.adv.chip.checksum", values: { algo: ALGO_LABEL[query.algo], sum: shortSum(query.sum) }, without: undefined }];
    case "badChecksum":
      return [{ id: "bad", label: "search.adv.chip.badChecksum", values: { algo: ALGO_LABEL[query.algo] }, without: undefined }];
    case "gavc":
      return GAVC_KEYS.filter((k) => query[k]).map((k) => ({
        id: k,
        label: `search.adv.chip.${k}` as MessageKey,
        values: { value: query[k] ?? "" },
        without: keep({ ...query, [k]: undefined }),
      }));
    case "dates":
      return (["from", "to"] as const)
        .filter((k) => query[k])
        .map((k) => ({
          id: k,
          label: `search.adv.chip.${query.field}.${k}` as MessageKey,
          values: { date: query[k] ?? "" },
          without: keep({ ...query, [k]: undefined }),
        }));
    case "archive":
      return [{ id: "entry", label: "search.adv.chip.archive", values: { entry: query.entry }, without: undefined }];
    case "usage":
      return [{ id: "since", label: "search.adv.chip.usage", values: { date: query.since }, without: undefined }];
  }
}

export const ALGO_LABEL: Record<ChecksumAlgo, string> = { md5: "MD5", sha1: "SHA-1", sha256: "SHA-256" };
const shortSum = (sum: string) => (sum.length > 16 ? `${sum.slice(0, 12)}…` : sum);

/** Local day bounds in epoch milliseconds (`from` at 00:00, `to` at the end of the day). */
export const dayStart = (d: string) => new Date(`${d}T00:00:00`).getTime();
export const dayEnd = (d: string) => new Date(`${d}T23:59:59.999`).getTime();

/** A build that used the searched file, read from `…/api/build/<name>/<number>`. */
export type UsedByBuild = { name: string; number: string };
export function buildFromUri(uri: string): UsedByBuild | undefined {
  const m = /\/api\/build\/([^/]+)\/([^/?#]+)/.exec(uri);
  return m ? { name: decodeURIComponent(m[1]), number: decodeURIComponent(m[2]) } : undefined;
}

export type AdvancedOutcome =
  | { status: "ok"; rows: ArtifactRow[]; builds?: UsedByBuild[] | "error" }
  | { status: "outOfScope" };

/** The file's own row plus what the search matched (archive entry, checksums, last download). */
function withDetail(results: ArtifactSearchInfo[], detail: (r: ArtifactSearchInfo) => string | undefined): ArtifactRow[] {
  return results.flatMap((r) => infoRows([r]).map((row) => ({ ...row, detail: detail(r) })));
}

function badChecksumDetail(algo: "md5" | "sha1") {
  return (r: ArtifactSearchInfo) => {
    const server = algo === "md5" ? r.serverMd5 : r.serverSha1;
    const client = algo === "md5" ? r.clientMd5 : r.clientSha1;
    return server || client ? `${server ?? "—"} ≠ ${client ?? "—"}` : undefined;
  };
}

export async function runAdvancedSearch(query: AdvancedQuery, scope: string[] | undefined, signal?: AbortSignal): Promise<AdvancedOutcome> {
  if (scope && scope.length === 0) return { status: "outOfScope" };
  const repos = scope?.join(",");
  const search = artifactory.searchAdvanced;
  switch (query.kind) {
    case "prop":
      return { status: "ok", rows: sortRows(infoRows(await search("prop", { ...Object.fromEntries(query.props), repos }, signal))) };
    case "checksum": {
      const [found, builds] = await Promise.all([
        search("checksum", { [query.algo]: query.sum, repos }, signal),
        query.algo === "sha1"
          ? artifactory.searchDependency(query.sum, signal).then(
              (r) => r.flatMap((d) => buildFromUri(d.uri) ?? []),
              () => "error" as const,
            )
          : Promise.resolve(undefined),
      ]);
      return { status: "ok", rows: sortRows(infoRows(found)), builds };
    }
    case "badChecksum": {
      const found = await search("badChecksum", { type: query.algo, repos }, signal);
      return { status: "ok", rows: sortRows(withDetail(found, badChecksumDetail(query.algo))) };
    }
    case "gavc":
      return { status: "ok", rows: sortRows(infoRows(await search("gavc", { g: query.g, a: query.a, v: query.v, c: query.c, repos }, signal))) };
    case "dates": {
      const range = { from: query.from ? dayStart(query.from) : undefined, to: query.to ? dayEnd(query.to) : undefined, repos };
      if (query.field === "created") return { status: "ok", rows: sortRows(infoRows(await search("creation", range, signal))) };
      const dateFields = query.field === "modified" ? "lastModified" : "lastDownloaded";
      const found = await search("dates", { ...range, dateFields }, signal);
      return { status: "ok", rows: sortRows(query.field === "downloaded" ? withDetail(found, (r) => r.lastDownloaded) : infoRows(found)) };
    }
    case "archive": {
      const found = await artifactory.searchArchive(query.entry, repos, signal);
      const rows = found.flatMap((e) =>
        (e.archiveUris ?? []).flatMap((uri) => {
          const item = storageUriToItem(uri) ?? archiveItem(uri);
          return item ? infoRows([{ uri, repo: item.repo, path: item.path }]).map((row) => ({ ...row, id: `${row.id}!${e.entry}`, detail: e.entry })) : [];
        }),
      );
      return { status: "ok", rows: sortRows(rows) };
    }
    case "usage": {
      const found = await search("usage", { notUsedSince: dayStart(query.since), repos }, signal);
      return { status: "ok", rows: sortRows(withDetail(found, (r) => r.lastDownloaded)) };
    }
  }
}

/** Archive hits may name the file by its download URL (`…/artifactory/<repo>/<path>`). */
function archiveItem(uri: string): { repo: string; path: string } | undefined {
  const m = /\/artifactory\/(?!api\/)([^/]+)\/(.+)$/.exec(uri);
  return m ? { repo: m[1], path: m[2] } : undefined;
}
