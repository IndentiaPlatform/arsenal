// Regenerate the searchable requirement index from the clean-room sources.
import { readFileSync, writeFileSync, readdirSync } from "node:fs";
import { strict as assert } from "node:assert";
import { fileURLToPath } from "node:url";
const base = fileURLToPath(new URL("../", import.meta.url));
const read = (p) => readFileSync(base + p, "utf8").trim();
const rows = (p) =>
  read("spec/" + p + ".jsonl")
    .split("\n")
    .map((line) => JSON.parse(line));
const pages = rows("ui-pages");
const endpoints = rows("api-endpoints");
const subjects = new Map();
let current;
for (const line of read("PLAN.md").split("\n")) {
  const match = line.match(/^- \[.\] \*\*(.+?)\*\*/);
  if (match) current = match[1];
  if (line.startsWith("- later: ")) current = "Deferred in original plan — " + line.slice(9).split(" (")[0];
  for (const id of line.match(/L-[0-9a-f]{10}/g) ?? []) {
    assert(current);
    subjects.set(id, current);
  }
}
const manifest = JSON.parse(read("src/api/backend-routes.json"));
const unprobed = JSON.parse(read("src/api/source-routes.json")).filter(
  (c) => !manifest.served.includes(c) && !manifest.unserved.includes(c),
);
const coverage = (entry) => {
  if (!entry.path) return entry.note ?? "";
  const key = entry.method + " " + entry.path.split("?")[0].replace(/\{[^}]+\}/g, ":p");
  const state = manifest.served.includes(key)
    ? "Client match"
    : manifest.unserved.includes(key)
      ? "Gated client match"
      : unprobed.includes(key)
        ? "Client match, source only"
        : "No exact client match";
  return [state, entry.note].filter(Boolean).join(" · ");
};
const text = (s) => s.replaceAll("|", "\\|").replaceAll("\n", " ");
const list = (title, items, classify, source) => {
  const grouped = new Map();
  items.forEach((v, i) => {
    const key = classify(v);
    assert(key, v.lid);
    if (!grouped.has(key)) grouped.set(key, []);
    grouped
      .get(key)
      .push(
        "| [" +
          v.lid +
          "](" +
          source +
          "#L" +
          (i + 1) +
          ") | " +
          text(v.name ?? [v.method, v.path].join(" ")) +
          " | " +
          text(coverage(v)) +
          " |",
      );
  });
  return (
    "## " +
    title +
    " (" +
    items.length +
    ")\n\n" +
    [...grouped]
      .sort(([a], [b]) => a.localeCompare(b, "en", { numeric: true }))
      .map(
        ([key, entries]) =>
          "### " + key + "\n\n| ID | Capability | Expected behaviour |\n|---|---|---|\n" + entries.join("\n"),
      )
      .join("\n\n")
  );
};
const refs = new Map();
for (const file of readdirSync(base + "spec/behaviour")
  .sort()
  .filter((f) => f.endsWith(".md"))) {
  read("spec/behaviour/" + file)
    .split("\n")
    .forEach((line, i) => {
      for (const id of line.match(/REQ-[A-Za-z0-9-]+-\d{3,4}/g) ?? []) {
        if (!refs.has(id) || /^#|^\*\*REQ|^\| *REQ/.test(line)) refs.set(id, "behaviour/" + file + "#L" + (i + 1));
      }
    });
}
assert.equal(subjects.size, pages.length);
for (const group of [pages, endpoints]) assert.equal(new Set(group.map((v) => v.lid)).size, group.length);
const result =
  [
    "# Arsenal capability index",
    "Generated with `node scripts/inventory.mjs`. These are reference requirements, including external products and historical requests. See [module requirements](REQUIREMENTS.md) for boundaries. An entry does not imply implementation or successful verification.",
    list("Interface", pages, (v) => subjects.get(v.lid), "ui-pages.jsonl"),
    list("API", endpoints, (v) => v.domain, "api-endpoints.jsonl"),
    "## Client calls verified against route declarations only (" +
      unprobed.length +
      ")\n\n" +
      unprobed.map((c) => "- `" + c + "`").join("\n"),
    "## Behaviour references (" +
      refs.size +
      ")\n\n" +
      [...refs]
        .sort()
        .map(([id, path]) => "- [" + id + "](" + path + ")")
        .join("\n"),
  ].join("\n\n") + "\n";
if (process.argv.includes("--check"))
  assert.equal(read("spec/INDEX.md"), result.trim(), "Run node scripts/inventory.mjs");
else writeFileSync(base + "spec/INDEX.md", result);
console.log({ pages: pages.length, endpoints: endpoints.length, behaviourRefs: refs.size, subjects: subjects.size });
