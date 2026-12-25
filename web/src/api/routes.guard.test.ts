import { describe, expect, it } from "vitest";
import sourceRoutes from "./source-routes.json";
import manifest from "./backend-routes.json";
import { captureCalls } from "./routes.capture";

/**
 * Every method and path the web calls, checked against the routes the backend
 * serves (`backend-routes.json`, probed from a running backend by
 * `scripts/probe-routes.mjs`):
 *
 * - a new call must be probed or directly backed by an Axum registration in this checkout;
 * - a call the backend does not route must be gated in the UI by a
 *   `served("<METHOD> <path>")` check (api/served.ts), so the feature is
 *   hidden instead of failing;
 * - every `"<METHOD> /<path>"` literal in the UI must be a real web call.
 *
 * `ROUTES_CALLS_OUT=<file>` also writes the captured calls, the probe's input.
 */
const ui = import.meta.glob(
  ["../**/*.{ts,tsx}", "!../**/*.test.{ts,tsx}", "!../mocks/**", "!../test/**", "!./routes.capture.ts"],
  {
    query: "?raw",
    import: "default",
    eager: true,
  },
) as Record<string, string>;

/** UI sources that can gate a feature: everything but the API modules, which only make the calls. */
const gating = Object.entries(ui).filter(
  ([file]) => !file.startsWith("./") || file === "./served.ts" || file === "./queries.ts",
);

/**
 * `ROUTES_CALLS_OUT=<file>`: write the captured calls there for the probe.
 * Node's `process` and `fs` are reached untyped: the app's tsconfig has no
 * Node types, and only this test needs them.
 */
async function writeCalls(calls: string[]) {
  const out = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env.ROUTES_CALLS_OUT;
  if (!out) return;
  const fs = (await import(/* @vite-ignore */ ["node", "fs"].join(":"))) as {
    writeFileSync: (path: string, data: string) => void;
  };
  fs.writeFileSync(out, calls.join("\n") + "\n");
}

const CALL_LITERAL = /"((?:GET|PUT|POST|DELETE|PATCH) \/[^"\s]*)"/g;

// Keep the runtime probe intact. For new, explicitly identified modules only,
// verify the HTTP method and template against Axum source until the next probe.
const registrations = [
  "compat/storage_ext/packages",
  "compat/harbor/mod",
  "api/handlers/registry_mode",
  "api/handlers/peers", "compat/repos/mod",
  "api/handlers/registry_distribution",
  ...["security", "sbom", "curation", "sso_admin", "repositories", "registry_builds", "peer_transfers"].map((file) => "api/handlers/" + file),
  ...["policies", "watches", "ignore_rules", "violations", "reports"].map((file) => "compat/xray/" + file),
];
const mounts: Record<string, string> = {
  registry_mode: "/api/v1/admin",
  peers: "/api/v1/peers",
  registry_distribution: "/api/v1/registry-distribution",
  sso_admin: "/api/v1/admin/sso",
  security: "/api/v1/security",
  sbom: "/api/v1/sbom",
  curation: "/api/v1/curation",
  repositories: "/api/v1/repositories",
  registry_builds: "/api/v1/registry-builds",
  peer_transfers: "/api/v1/peers",
};
/** Axum path parameters (`{id}`, `{*rest}`; `:id`, `*rest` before axum 0.8) as `:p`. */
const template = (path: string) => path.replace(/\{\*?\w+\}|[:*]\w+/g, ":p");
async function registeredRoutes() {
  const fs = (await import(/* @vite-ignore */ ["node", "fs"].join(":"))) as {
    readFileSync: (path: string, encoding: string) => string;
  };
  const routes = new Set<string>();
  for (const file of registrations) {
    const text = fs.readFileSync("../backend/src/" + file + ".rs", "utf8");
    const prefix = mounts[file.split("/").pop()!.replace(".rs", "")] ?? "";
    for (const [, part, chain] of text.matchAll(
      /\.route\(\s*"([^"]+)",\s*((?:(?:get|put|post|patch|delete)\([\w:]+\)\.?)+)/g,
    )) {
      const path = template((prefix + part).replace(/\/$/, ""));
      for (const [, method] of chain.matchAll(/(\w+)\(/g)) {
        routes.add(method.toUpperCase() + " " + path);
        // Reports dispatch an operation or report kind in the first segment.
        if (file === "compat/xray/reports" && /[:{]seg\b/.test(part)) {
          for (const op of ["export", "abort", "vulnerabilities", "licenses", "operationalRisks", "violations"]) {
            if (
              (path.endsWith("/:p/:p") &&
                ((method === "get" && op === "export") || (method === "post" && op === "abort"))) ||
              (path.endsWith("reports/:p") && method === "post" && !["abort", "export"].includes(op))
            )
              routes.add(method.toUpperCase() + " " + path.replace(":p", op));
          }
        }
      }
    }
  }
  for (const file of ["mod.rs", "community.rs", "datasets.rs", "discover.rs", "git.rs", "imports.rs", "index.rs", "ollama.rs", "xet.rs"]) {
    const text = fs.readFileSync("../backend/indentiadb/src/hub/" + file, "utf8");
    for (const [, path, chain] of text.matchAll(
      /\.route\(\s*"([^"]+)"\s*,\s*((?:(?:get|put|post|patch|delete|head|any)\([^()]*\)\s*\.?\s*)+)/g,
    )) {
      for (const [, method] of chain.matchAll(/\.?(get|put|post|patch|delete|head|any)\(/g))
        routes.add(method.toUpperCase() + " " + template(path));
    }
  }
  for (const file of ["lib", "models/mod"]) {
    const source = fs.readFileSync("../backend/indentiadb/src/" + file + ".rs", "utf8");
    for (const [, path, chain] of source.matchAll(
      /\.route\(\s*"([^"]+)",\s*((?:(?:get|put|post|patch|delete)\([\w:]+\)\s*\.?)+)/g,
    )) {
      for (const [, method] of chain.matchAll(/(\w+)\(/g))
        routes.add(method.toUpperCase() + " " + template(path));
    }
    if (source.includes('"/api/v1/me",') && source.includes("get(|Extension(user)")) routes.add("GET /api/v1/me");
  }
  return routes;
}
describe("web calls against the backend routes", () => {
  it("are backed by the probe or an Axum route, and the probe has no stale entries", async () => {
    const calls = await captureCalls();
    await writeCalls(calls);
    expect(calls.length).toBeGreaterThan(200);
    const probed = new Set([...manifest.served, ...manifest.unserved]);
    const registered = await registeredRoutes();
    expect(
      calls.filter((c) => !probed.has(c)),
      "update the probe or explicitly document source-only routes",
    ).toEqual(sourceRoutes.filter((c) => !probed.has(c)));
    expect(
      sourceRoutes.filter((c) => !registered.has(c)),
      "missing Axum registrations",
    ).toEqual([]);
    expect(
      [...probed].filter((c) => !calls.includes(c)),
      "manifest entries the web no longer calls",
    ).toEqual([]);
    expect(manifest.served.filter((c) => manifest.unserved.includes(c))).toEqual([]);
  });

  it("gate every call the backend does not route behind served()", () => {
    expect(gating.length).toBeGreaterThan(50);
    const gated = new Set(gating.flatMap(([, text]) => [...text.matchAll(CALL_LITERAL)].map((m) => m[1])));
    expect(
      manifest.unserved.filter((c) => !gated.has(c)),
      "unserved calls the UI still offers",
    ).toEqual([]);
  });

  it("name only real web calls in served() checks", async () => {
    const calls = new Set(await captureCalls());
    const named = gating.flatMap(([file, text]) => [...text.matchAll(CALL_LITERAL)].map((m) => `${file}: ${m[1]}`));
    expect(named.length).toBeGreaterThan(0);
    expect(named.filter((n) => !calls.has(n.slice(n.indexOf(": ") + 2)))).toEqual([]);
  });
});
