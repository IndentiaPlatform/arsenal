#!/usr/bin/env node
// Copy the part of a built @indentia/ui checkout that this app imports into
// web/vendor/indentia-ui, so a clone of this repository builds on its own.
//
//   node scripts/vendor-indentia-ui.mjs [path/to/indentia-ui]   (default ../../indentia-ui)
//   node scripts/vendor-indentia-ui.mjs --check [path]          (fail when the copy is stale)
//
// The script reads every `@indentia/ui` specifier in src/, resolves it through
// the package's export map and follows relative imports (JS, CSS and type
// declarations) from there. Only reachable files are copied, together with the
// licence files they cite. Names imported from the package root are re-exported
// by a generated index, so the root export does not pull in the whole package.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const check = args.includes("--check");
const source = path.resolve(web, args.find((a) => !a.startsWith("--")) ?? "../../indentia-ui");
const out = path.join(web, "vendor", "indentia-ui");
const pkg = JSON.parse(fs.readFileSync(path.join(source, "package.json"), "utf8"));
if (pkg.name !== "@indentia/ui") throw new Error(`${source} is not an @indentia/ui checkout`);
if (!fs.existsSync(path.join(source, "dist"))) throw new Error(`build ${source} first (dist/ is missing)`);

// 1. Every specifier the app uses, and the names it takes from the root.
const specifiers = new Set();
const rootNames = new Set();
const walk = (dir) =>
  fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(dir, e.name);
    return e.isDirectory() ? walk(p) : /\.(tsx?|css)$/.test(e.name) ? [p] : [];
  });
for (const file of walk(path.join(web, "src"))) {
  const text = fs.readFileSync(file, "utf8");
  for (const m of text.matchAll(/["'](@indentia\/ui(?:\/[^"']*)?)["']/g)) specifiers.add(m[1]);
  for (const m of text.matchAll(/import\s+(?:type\s+)?\{([^}]*)\}\s*from\s*["']@indentia\/ui["']/g))
    for (const part of m[1].split(",")) {
      const name = part.trim().replace(/^type\s+/, "").split(/\s+as\s+/)[0];
      if (name) rootNames.add(name);
    }
}
// Tailwind @source globs scan class names in these dist folders; they are
// already covered by the imports, so only check that each folder is imported.
const scanned = [];
for (const m of fs.readFileSync(path.join(web, "src/styles/globals.css"), "utf8").matchAll(/@source\s+"[^"]*@indentia\/ui\/dist\/([^"]+)"/g)) {
  const brace = m[1].match(/^(.*)\{([^}]*)\}(.*)$/);
  for (const alt of brace ? brace[2].split(",") : [""]) scanned.push((brace ? brace[1] + alt + brace[3] : m[1]).replace(/\/$/, ""));
}

// 2. Resolve them through the export map.
function resolveExport(sub) {
  const key = sub === "" ? "." : `./${sub}`;
  const exp = pkg.exports;
  const pick = (target, star) => {
    const t = typeof target === "string" ? { default: target } : target;
    const fill = (v) => v && (star === undefined ? v : v.replaceAll("*", star));
    return { js: fill(t.import ?? t.default), types: fill(t.types), key };
  };
  if (exp[key]) return pick(exp[key]);
  let best;
  for (const [pattern, target] of Object.entries(exp)) {
    const [pre, post = ""] = pattern.split("*");
    if (!pattern.includes("*") || !key.startsWith(pre) || !key.endsWith(post)) continue;
    if (!best || pre.length > best.pre.length) best = { pre, post, target };
  }
  if (!best) return null;
  return pick(best.target, key.slice(best.pre.length, key.length - best.post.length));
}

const entries = new Map(); // export key -> {js, types}
const roots = [];
for (const spec of [...specifiers].sort()) {
  const sub = spec.slice("@indentia/ui".length).replace(/^\//, "");
  if (sub === "") continue; // handled by the generated index
  const hit = resolveExport(sub);
  if (hit) {
    entries.set(hit.key, hit);
    roots.push(hit.js, hit.types);
  } else throw new Error(`cannot resolve ${spec}`);
}
function walk2(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(dir, e.name);
    return e.isDirectory() ? walk2(p) : /\.(js|d\.ts|css)$/.test(e.name) ? [p] : [];
  });
}
// The root names: find the dist file that declares each export.
const rootFiles = new Map();
if (rootNames.size) {
  const decl = (name) => new RegExp(`export\\s+(?:declare\\s+)?(?:async\\s+)?(?:function|const|class|let)\\s+${name}\\b|export\\s*\\{[^}]*\\b${name}\\b[^}]*\\}`);
  const all = walk2(path.join(source, "dist")).filter((f) => f.endsWith(".js") && !/\/(x|kit|prism)\//.test(f));
  for (const name of rootNames) {
    const file = all.filter((f) => decl(name).test(fs.readFileSync(f, "utf8")) && !/\/index\.js$/.test(f))[0];
    if (!file) throw new Error(`no module declares ${name}`);
    rootFiles.set(name, `./${path.relative(path.join(source, "dist"), file)}`);
    roots.push(`./${path.relative(source, file)}`);
  }
}

// 3. Follow relative imports from the entry files.
const files = new Set();
const bare = new Set();
const licences = new Set();
const queue = roots.filter(Boolean).map((r) => path.resolve(source, r));
const importRe = /(?:^|[\s;])(?:import|export)\s*(?:type\s+)?(?:[^'"`;]*?\sfrom\s*)?["']([^"']+)["']|import\(\s*["']([^"']+)["']\s*\)|@import\s+(?:url\()?["']([^"']+)["']/gm;
while (queue.length) {
  let file = queue.pop();
  if (!fs.existsSync(file) && fs.existsSync(`${file}.js`)) file = `${file}.js`;
  if (files.has(file)) continue;
  if (!fs.existsSync(file)) throw new Error(`missing ${path.relative(source, file)}`);
  files.add(file);
  const types = file.replace(/\.js$/, ".d.ts");
  if (types !== file && fs.existsSync(types)) queue.push(types);
  const text = fs.readFileSync(file, "utf8");
  for (const m of text.matchAll(/see\s+(\S+\/LICENSE)\b/g)) licences.add(path.resolve(path.dirname(file), m[1]));
  // Ignore imports quoted inside comments, e.g. usage examples in JSDoc.
  const code = text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
  for (const m of code.matchAll(importRe)) {
    const spec = m[1] ?? m[2] ?? m[3];
    if (spec.startsWith(".")) queue.push(path.resolve(path.dirname(file), spec.replace(/\.js$/, file.endsWith(".d.ts") ? ".js" : ".js")));
    else if (!spec.startsWith("data:") && !spec.startsWith("http")) bare.add(spec.startsWith("@") ? spec.split("/").slice(0, 2).join("/") : spec.split("/")[0]);
  }
}
// A type declaration import `./x.js` maps to x.d.ts; keep both when present.
for (const f of [...files]) if (f.endsWith(".js") && fs.existsSync(f.replace(/\.js$/, ".d.ts"))) files.add(f.replace(/\.js$/, ".d.ts"));
for (const f of files)
  if (/\/(x|kit|prism)\//.test(path.relative(source, f)) && !f.endsWith("LICENSE"))
    throw new Error(`refusing to vendor ${path.relative(source, f)}: harvested or commercial catalog`);
bare.delete("@indentia/ui");
for (const dir of scanned)
  if (![...files].some((f) => path.relative(path.join(source, "dist"), f).startsWith(`${dir}/`) || path.relative(path.join(source, "dist"), f).startsWith(dir)))
    throw new Error(`globals.css scans dist/${dir}, but no imported file lives there`);

// 4. Write the package.
const tmp = `${out}.tmp`;
fs.rmSync(tmp, { recursive: true, force: true });
for (const f of files) {
  const rel = path.relative(source, f);
  fs.mkdirSync(path.dirname(path.join(tmp, rel)), { recursive: true });
  fs.copyFileSync(f, path.join(tmp, rel));
}
for (const l of licences) {
  // The comment is written relative to the source file; dist mirrors src/.
  const rel = path.relative(path.join(source, "dist"), l);
  const from = [l, path.join(source, "src", rel)].find((c) => fs.existsSync(c));
  if (rel.startsWith("..") || !from) throw new Error(`cited licence ${l} not found`);
  // Keep the cited relative path valid inside dist/.
  const dest = path.join(tmp, "dist", rel);
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.copyFileSync(from, dest);
}
const shadcn = [...files].some((f) => /Vendored from shadcn\/ui/.test(fs.readFileSync(f, "utf8")));
if (shadcn) {
  fs.mkdirSync(path.join(tmp, "LICENSES"), { recursive: true });
  fs.writeFileSync(
    path.join(tmp, "LICENSES", "shadcn-ui.txt"),
    `MIT License\n\nCopyright (c) 2023 shadcn\n\n${MIT}`,
  );
}
const names = [...rootNames].sort();
fs.writeFileSync(
  path.join(tmp, "dist", "index.js"),
  `// Generated by web/scripts/vendor-indentia-ui.mjs: the root names this app imports.\n${names
    .map((n) => `export { ${n} } from "${rootFiles.get(n)}";`)
    .join("\n")}\n`,
);
fs.writeFileSync(
  path.join(tmp, "dist", "index.d.ts"),
  `${names.map((n) => `export { ${n} } from "${rootFiles.get(n)}";`).join("\n")}\n`,
);
const versions = { ...pkg.peerDependencies, ...pkg.dependencies };
const exportsMap = { ".": { types: "./dist/index.d.ts", import: "./dist/index.js", default: "./dist/index.js" } };
for (const [key, e] of [...entries].sort(([a], [b]) => a.localeCompare(b)))
  exportsMap[key] = e.types ? { types: e.types, import: e.js, default: e.js } : e.js;
const commit = (() => {
  try {
    return execFileSync("git", ["-C", source, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();
  } catch {
    return "unknown";
  }
})();
fs.writeFileSync(
  path.join(tmp, "package.json"),
  `${JSON.stringify(
    {
      name: "@indentia/ui",
      version: pkg.version,
      description: "Subset of @indentia/ui used by the Arsenal web app. Generated; do not edit.",
      license: "Apache-2.0",
      private: true,
      type: "module",
      sideEffects: ["**/*.css"],
      exports: exportsMap,
      dependencies: Object.fromEntries(
        [...bare]
          .filter((b) => !["react", "react-dom"].includes(b))
          .sort()
          .map((b) => {
            if (!versions[b]) throw new Error(`no version for ${b} in @indentia/ui package.json`);
            return [b, versions[b]];
          }),
      ),
      peerDependencies: { react: versions.react ?? "^19.0.0", "react-dom": versions["react-dom"] ?? "^19.0.0" },
    },
    null,
    2,
  )}\n`,
);
fs.writeFileSync(
  path.join(tmp, "VENDOR.json"),
  `${JSON.stringify({ source: "@indentia/ui", version: pkg.version, commit, files: files.size }, null, 2)}\n`,
);

if (check) {
  const diff = (() => {
    try {
      execFileSync("diff", ["-r", "-q", out, tmp], { stdio: "pipe" });
      return "";
    } catch (e) {
      return String(e.stdout);
    }
  })();
  fs.rmSync(tmp, { recursive: true, force: true });
  if (diff) {
    console.error(`web/vendor/indentia-ui is stale:\n${diff}`);
    process.exit(1);
  }
  console.log("web/vendor/indentia-ui is current");
} else {
  // Keep the hand-written README.
  const readme = path.join(out, "README.md");
  if (fs.existsSync(readme)) fs.copyFileSync(readme, path.join(tmp, "README.md"));
  fs.rmSync(out, { recursive: true, force: true });
  fs.renameSync(tmp, out);
  console.log(`vendored ${files.size} files from @indentia/ui ${pkg.version} (${commit.slice(0, 12)})`);
}

var MIT = `Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
`;
