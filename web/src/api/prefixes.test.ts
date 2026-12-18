import { describe, expect, it } from "vitest";
import { API_PREFIXES } from "./prefixes";

const sources = import.meta.glob<string>(["./*.ts", "!./*.test.ts", "!./prefixes.ts"], {
  query: "?raw",
  import: "default",
  eager: true,
});

/** Absolute backend paths written in the API modules ("/x/..." or `/x/...`). */
function calledPrefixes(): Map<string, string> {
  const found = new Map<string, string>();
  for (const [f, src] of Object.entries(sources)) {
    for (const m of src.matchAll(/["'`](\/[a-z][a-z0-9-]*)\/(?:api|v\d)\//g)) {
      if (!found.has(m[1])) found.set(m[1], f);
    }
  }
  return found;
}

describe("API prefixes", () => {
  it("covers every backend surface the API modules call", () => {
    const known = new Set<string>(API_PREFIXES);
    const missing = [...calledPrefixes()].filter(([p]) => !known.has(p)).map(([p, f]) => `${p} (${f})`);
    expect(missing).toEqual([]);
  });

  it("finds the surfaces beyond the original four", () => {
    const called = calledPrefixes();
    for (const p of ["/event", "/evidence", "/onemodel"]) expect(called.has(p)).toBe(true);
  });
});
