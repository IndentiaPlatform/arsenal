/**
 * AQL query page model (task 4.3): domain of a query, example queries,
 * result columns generated from the returned fields and cell text.
 */

export const AQL_DOMAINS = ["items", "builds", "entries", "archives"] as const;
export type AqlDomain = (typeof AQL_DOMAINS)[number];

/** One example per domain; `include`, `sort`, `offset` and `limit` are part of the query text. */
export const AQL_EXAMPLES: Record<AqlDomain, string> = {
  items: 'items.find({"repo":"libs-release-local","name":{"$match":"*.jar"}})\n  .include("repo","path","name","size","modified")\n  .sort({"$desc":["modified"]})\n  .limit(50)',
  builds: 'builds.find({"name":{"$match":"*"}})\n  .include("name","number","created")\n  .sort({"$desc":["created"]})\n  .limit(20)',
  entries: 'entries.find({"name":{"$match":"*.class"}})\n  .include("name","path")\n  .limit(50)',
  archives: 'archives.find({"item.repo":"libs-release-local"})\n  .limit(20)',
};

/** Domain named at the start of the query (`items.find(...)`), if it is one we know. */
export function aqlDomain(query: string): AqlDomain | undefined {
  const m = /^\s*([a-z_.]+?)\.find\s*\(/i.exec(query);
  const name = m?.[1]?.toLowerCase();
  return (AQL_DOMAINS as readonly string[]).includes(name ?? "") ? (name as AqlDomain) : undefined;
}

/** Field names of the rows in first-seen order: the result table's columns. */
export function aqlColumns(rows: unknown[]): string[] {
  const seen = new Set<string>();
  for (const row of rows) {
    if (row && typeof row === "object" && !Array.isArray(row)) for (const k of Object.keys(row)) seen.add(k);
  }
  return [...seen];
}

/** Text of one cell: scalars as is, `[{key,value}]` property lists as `key=value`, other objects as compact JSON. */
export function aqlCell(value: unknown): string {
  if (value === undefined || value === null || value === "") return "—";
  if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") return String(value);
  if (Array.isArray(value) && value.every((v) => v && typeof v === "object" && "key" in v)) {
    return value.map((v: { key: unknown; value?: unknown }) => (v.value === undefined ? String(v.key) : `${String(v.key)}=${String(v.value)}`)).join(", ");
  }
  return JSON.stringify(value);
}

/** Whether a server error is a query (parse or validation) error rather than an outage. */
export function isQueryError(status: number | undefined): boolean {
  return status === 400 || status === 422;
}
