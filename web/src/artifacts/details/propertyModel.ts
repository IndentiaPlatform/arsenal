/** Pure helpers of the Properties tab. */

/** Characters a property name may not contain (they break the matrix parameter or are reserved). */
const FORBIDDEN_KEY = /[\s()[\]{}*+^$/~`!@#%&<>;=,|\\]/;

export type KeyProblem = "required" | "invalid" | undefined;

export function keyProblem(key: string): KeyProblem {
  const k = key.trim();
  if (!k) return "required";
  return FORBIDDEN_KEY.test(k) ? "invalid" : undefined;
}

/** Values typed as a comma-separated list: trimmed, blanks dropped, duplicates removed. */
export function parseValues(input: string): string[] {
  return [...new Set(input.split(",").map((v) => v.trim()).filter(Boolean))];
}

export type PropertyRow = { key: string; values: string[] };

/** Rows sorted by key, values in the order the server gave them. */
export function propertyRows(props: Record<string, string[]>): PropertyRow[] {
  return Object.entries(props)
    .map(([key, values]) => ({ key, values: values ?? [] }))
    .sort((a, b) => a.key.localeCompare(b.key));
}
