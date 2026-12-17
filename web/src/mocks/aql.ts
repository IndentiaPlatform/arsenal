/**
 * A small AQL evaluator for the msw mock (backend pending): parses
 * `<domain>.find({...})` with optional `.include()`, `.sort()`, `.offset()`
 * and `.limit()`, and matches plain values, `$eq`/`$ne`/`$match`/`$gt`/`$lt`
 * and `$and`/`$or` over the rows it is given.
 */
import { wildcardRegExp } from "../search/model";

export type AqlRow = Record<string, unknown>;
export type ParsedAql = {
  domain: string;
  criteria: unknown;
  include?: string[];
  sort?: { dir: "asc" | "desc"; fields: string[] };
  offset: number;
  limit?: number;
};

export class AqlParseError extends Error {}

/** Index just past the bracket that closes the one at `open` (strings respected). */
function closing(text: string, open: number): number {
  const pairs: Record<string, string> = { "(": ")", "{": "}", "[": "]" };
  const stack: string[] = [];
  let inString = false;
  for (let i = open; i < text.length; i++) {
    const c = text[i];
    if (inString) {
      if (c === "\\") i++;
      else if (c === '"') inString = false;
    } else if (c === '"') inString = true;
    else if (pairs[c]) stack.push(pairs[c]);
    else if (c === stack[stack.length - 1]) {
      stack.pop();
      if (stack.length === 0) return i + 1;
    }
  }
  throw new AqlParseError("Unbalanced brackets");
}

function json(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    throw new AqlParseError(`Invalid JSON: ${text}`);
  }
}

export function parseAql(query: string): ParsedAql {
  const head = /^\s*([a-z_]+)\.find\s*\(/i.exec(query);
  if (!head) throw new AqlParseError("Failed to parse query: expected <domain>.find(...)");
  const parsed: ParsedAql = { domain: head[1].toLowerCase(), criteria: {}, offset: 0 };
  let at = head[0].length - 1;
  let end = closing(query, at);
  const inner = query.slice(at + 1, end - 1).trim();
  parsed.criteria = inner ? json(inner) : {};
  for (;;) {
    const rest = query.slice(end);
    const m = /^\s*\.\s*([a-z]+)\s*\(/i.exec(rest);
    if (!m) {
      if (rest.trim()) throw new AqlParseError(`Unexpected text: ${rest.trim()}`);
      return parsed;
    }
    at = end + m[0].length - 1;
    end = closing(query, at);
    const arg = query.slice(at + 1, end - 1).trim();
    switch (m[1]) {
      case "include":
        parsed.include = arg ? (json(`[${arg}]`) as string[]) : [];
        break;
      case "sort": {
        const s = json(arg) as Record<string, string[]>;
        const dir = "$desc" in s ? "desc" : "asc";
        parsed.sort = { dir, fields: s[`$${dir}`] ?? [] };
        break;
      }
      case "offset":
      case "limit": {
        const n = Number(arg);
        if (!Number.isInteger(n) || n < 0) throw new AqlParseError(`Invalid ${m[1]}: ${arg}`);
        if (m[1] === "offset") parsed.offset = n;
        else parsed.limit = n;
        break;
      }
      default:
        throw new AqlParseError(`Unknown method: ${m[1]}`);
    }
  }
}

function compare(actual: unknown, cond: unknown): boolean {
  if (cond && typeof cond === "object" && !Array.isArray(cond)) {
    return Object.entries(cond).every(([op, v]) => {
      switch (op) {
        case "$eq":
          return actual === v;
        case "$ne":
          return actual !== v;
        case "$match":
          return typeof actual === "string" && wildcardRegExp(String(v), true).test(actual);
        case "$nmatch":
          return typeof actual !== "string" || !wildcardRegExp(String(v), true).test(actual);
        case "$gt":
          return String(actual ?? "") > String(v);
        case "$lt":
          return String(actual ?? "") < String(v);
        default:
          return false;
      }
    });
  }
  return actual === cond;
}

export function matches(row: AqlRow, criteria: unknown): boolean {
  if (Array.isArray(criteria)) return criteria.every((c) => matches(row, c));
  if (!criteria || typeof criteria !== "object") return true;
  return Object.entries(criteria).every(([k, v]) => {
    if (k === "$and") return (v as unknown[]).every((c) => matches(row, c));
    if (k === "$or") return (v as unknown[]).some((c) => matches(row, c));
    return compare(row[k], v);
  });
}

/** Apply a parsed query to the rows of its domain. */
export function runAql(q: ParsedAql, rows: AqlRow[]) {
  let out = rows.filter((r) => matches(r, q.criteria));
  if (q.sort?.fields.length) {
    const { dir, fields } = q.sort;
    out = [...out].sort((a, b) => {
      for (const f of fields) {
        const c = String(a[f] ?? "").localeCompare(String(b[f] ?? ""), undefined, { numeric: true });
        if (c) return dir === "desc" ? -c : c;
      }
      return 0;
    });
  }
  const total = out.length;
  out = out.slice(q.offset, q.limit !== undefined ? q.offset + q.limit : undefined);
  if (q.include?.length) {
    const fields = q.include.map((f) => (f === "property" || f === "property.*" ? "properties" : f));
    out = out.map((r) => Object.fromEntries(fields.filter((f) => f in r).map((f) => [f, r[f]])));
  } else {
    // Without include the property list is left out, like the server does.
    out = out.map(({ properties: _p, ...r }) => r);
  }
  return { results: out, range: { start_pos: q.offset, end_pos: q.offset + out.length, total, ...(q.limit !== undefined ? { limit: q.limit } : {}) } };
}
