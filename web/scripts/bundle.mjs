import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { strict as assert } from "node:assert";

// The archive is just static files. No package manager, registry or design
// system checkout is needed to serve it. Do not copy the repository root.
const stack = process.argv.includes("--stack");
const directory = stack ? "dist-stack" : "dist";
const entries = readdirSync(directory, { recursive: true });
assert(entries.includes("index.html") && entries.some((name) => name.endsWith(".js")));
assert(
  entries.every(
    (name) => name === "index.html" || name === "assets" || /^assets\/[\w.-]+\.(js|css|svg|woff2?)$/.test(name),
  ),
  "Unexpected build output",
);
assert(!entries.includes("mockServiceWorker.js"));
const name = stack ? "arsenal-web-stack.tar.gz" : "arsenal-web.tar.gz";
execFileSync("tar", ["-czf", name, "-C", directory, "index.html", "assets"], {
  env: { ...process.env, COPYFILE_DISABLE: "1" },
});
const hash = createHash("sha256").update(readFileSync(name)).digest("hex");
writeFileSync(name + ".sha256", hash + "  " + name + "\n");
console.log(name, hash);
