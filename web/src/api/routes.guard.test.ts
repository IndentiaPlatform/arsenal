import { describe, expect, it } from "vitest";
import manifest from "./backend-routes.json";
import { captureCalls } from "./routes.capture";

/**
 * Every method and path the web calls, checked against the routes the backend
 * serves (`backend-routes.json`, probed from a running backend by
 * `scripts/probe-routes.mjs`):
 *
 * - a call missing from the manifest fails: probe the backend again;
 * - a call the backend does not route must be gated in the UI by a
 *   `served("<METHOD> <path>")` check (api/served.ts), so the feature is
 *   hidden instead of failing;
 * - every `"<METHOD> /<path>"` literal in the UI must be a real web call.
 *
 * `ROUTES_CALLS_OUT=<file>` also writes the captured calls, the probe's input.
 */
const ui = import.meta.glob(["../**/*.{ts,tsx}", "!../**/*.test.{ts,tsx}", "!../mocks/**", "!../test/**", "!./routes.capture.ts"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

/** UI sources that can gate a feature: everything but the API modules, which only make the calls. */
const gating = Object.entries(ui).filter(([file]) => !file.startsWith("./") || file === "./served.ts" || file === "./queries.ts");

/**
 * `ROUTES_CALLS_OUT=<file>`: write the captured calls there for the probe.
 * Node's `process` and `fs` are reached untyped: the app's tsconfig has no
 * Node types, and only this test needs them.
 */
async function writeCalls(calls: string[]) {
  const out = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env.ROUTES_CALLS_OUT;
  if (!out) return;
  const fs = (await import(/* @vite-ignore */ ["node", "fs"].join(":"))) as { writeFileSync: (path: string, data: string) => void };
  fs.writeFileSync(out, calls.join("\n") + "\n");
}

const CALL_LITERAL = /"((?:GET|PUT|POST|DELETE|PATCH) \/[^"\s]*)"/g;

describe("web calls against the backend routes", () => {
  it("are all in the probed manifest, and the manifest has no stale entries", async () => {
    const calls = await captureCalls();
    await writeCalls(calls);
    expect(calls.length).toBeGreaterThan(200);
    const probed = new Set([...manifest.served, ...manifest.unserved]);
    expect(calls.filter((c) => !probed.has(c)), "web calls never probed: run scripts/probe-routes.mjs").toEqual([]);
    expect([...probed].filter((c) => !calls.includes(c)), "manifest entries the web no longer calls").toEqual([]);
    expect(manifest.served.filter((c) => manifest.unserved.includes(c))).toEqual([]);
  });

  it("gate every call the backend does not route behind served()", () => {
    expect(gating.length).toBeGreaterThan(50);
    const gated = new Set(gating.flatMap(([, text]) => [...text.matchAll(CALL_LITERAL)].map((m) => m[1])));
    expect(manifest.unserved.filter((c) => !gated.has(c)), "unserved calls the UI still offers").toEqual([]);
  });

  it("name only real web calls in served() checks", async () => {
    const calls = new Set(await captureCalls());
    const named = gating.flatMap(([file, text]) => [...text.matchAll(CALL_LITERAL)].map((m) => `${file}: ${m[1]}`));
    expect(named.length).toBeGreaterThan(0);
    expect(named.filter((n) => !calls.has(n.slice(n.indexOf(": ") + 2)))).toEqual([]);
  });
});
