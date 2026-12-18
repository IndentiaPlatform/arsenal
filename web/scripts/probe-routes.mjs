#!/usr/bin/env node
/**
 * Probe a running backend for every call the web API layer makes and write
 * `src/api/backend-routes.json`, the manifest `routes.guard.test.ts` checks
 * the web calls against.
 *
 * Usage (from web/, against a throwaway dev stack: the probe sends every
 * write the UI can send, with placeholder names and no body):
 *   ROUTES_CALLS_OUT=/tmp/web-calls.txt pnpm exec vitest run src/api/routes.guard.test.ts
 *   AK_URL=http://127.0.0.1:8780 AK_TOKEN=<admin bearer> node scripts/probe-routes.mjs /tmp/web-calls.txt
 *
 * A call counts as unserved when the backend has no route for it:
 *   - 501 (the compat placeholder: "Not implemented: <path>"),
 *   - 405 without a body (the router: the path is routed, the method is not;
 *     a 405 with an error envelope is a handler refusing on purpose, as
 *     Artifactory does, e.g. federation status while RTFS is enabled),
 *   - a 404 from the router itself (an empty body or the bare
 *     `{"code":"NOT_FOUND","message":"Not found"}` of the native fallback),
 *   - 403 with the Enterprise Plus refusal (routed only to refuse it always).
 * Anything else (2xx, 400, 404 with a handler's message, 409, ...) is served.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const PLACEHOLDER = "zz-route-probe";
const [callsFile] = process.argv.slice(2);
const base = (process.env.AK_URL ?? "").replace(/\/+$/, "");
const token = process.env.AK_TOKEN ?? "";
if (!callsFile || !base || !token) {
  console.error("usage: AK_URL=... AK_TOKEN=... node scripts/probe-routes.mjs <calls file>");
  process.exit(2);
}

/** Calls that would end the probe's own session; served by definition (the UI signs in through them). */
const SKIP = /^POST \/api\/v1\/auth\//;

function classify(status, body) {
  const text = (body ?? "").trim();
  if (status === 501 || (status === 405 && text === "")) return "unserved";
  if (status === 404 && (text === "" || /^\{"code":"NOT_FOUND","message":"Not found"\}$/.test(text))) return "unserved";
  if (status === 403 && /Enterprise Plus/.test(text)) return "unserved";
  // The catch-all of unknown security reads (`compat/platform/api_reads.rs`): no handler behind it.
  if (status === 400 && /^\{"errors":\[\{"message":"Bad Request","status":400\}\]\}$/.test(text)) return "unserved";
  // The legacy federation status views: superseded by stateList/stateSummary and refused for good.
  if (status === 405 && /not supported by the federation service|RTFS is enabled/.test(text)) return "unserved";
  return "served";
}

const calls = readFileSync(callsFile, "utf8").split("\n").map((l) => l.trim()).filter(Boolean);
const served = [];
const unserved = [];
for (const call of calls) {
  if (SKIP.test(call)) {
    served.push(call);
    continue;
  }
  const [method, template] = call.split(" ");
  const path = template.replaceAll(":p", PLACEHOLDER);
  const res = await fetch(base + path, {
    method,
    headers: { Authorization: `Bearer ${token}`, "X-Requested-With": "XMLHttpRequest", Accept: "application/json" },
    redirect: "manual",
  });
  const body = await res.text();
  const verdict = classify(res.status, body);
  (verdict === "served" ? served : unserved).push(call);
  console.log(`${verdict.padEnd(8)} ${res.status} ${call}${verdict === "unserved" ? `  ${body.slice(0, 90)}` : ""}`);
}

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "api", "backend-routes.json");
writeFileSync(out, JSON.stringify({ probedAt: new Date().toISOString().slice(0, 10), served, unserved }, null, 2) + "\n");
console.log(`\n${served.length} served, ${unserved.length} unserved -> ${out}`);
