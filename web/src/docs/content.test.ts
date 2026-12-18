/**
 * Content checks over every file under `content/`. They fail while a page is
 * missing its translation, its frontmatter, or links to a page that does not exist.
 */
import { describe, expect, it } from "vitest";
import { DocsLibrary, DOC_LANGS, SECTIONS, searchDocs } from "./content";
import { linksOf, parseFrontmatter } from "./parser";
import { docsPathFor } from "./help";

const files = import.meta.glob("./content/**/*.md", { query: "?raw", import: "default", eager: true }) as Record<
  string,
  string
>;
const library = new DocsLibrary(files);
/** `en/artifacts/maven.md` → `artifacts/maven.md` per language. */
const relative = (lang: string) =>
  new Set(
    Object.keys(files)
      .filter((f) => f.startsWith(`./content/${lang}/`))
      .map((f) => f.slice(`./content/${lang}/`.length)),
  );

describe("documentation content", () => {
  it("has the landing text in both languages", () => {
    expect(files["./content/en/index.md"]).toBeDefined();
    expect(files["./content/nl/index.md"]).toBeDefined();
  });

  it("(a) has every page in both languages", () => {
    const en = relative("en");
    const nl = relative("nl");
    const onlyEn = [...en].filter((f) => !nl.has(f)).map((f) => `missing nl/${f}`);
    const onlyNl = [...nl].filter((f) => !en.has(f)).map((f) => `missing en/${f}`);
    expect([...onlyEn, ...onlyNl].sort()).toEqual([]);
  });

  it("keeps every file in a known language and section folder", () => {
    const stray = Object.keys(files).filter((f) => {
      const m = /^\.\/content\/([^/]+)\/(?:([^/]+)\/)?[^/]+\.md$/.exec(f);
      if (!m) return true;
      if (!(DOC_LANGS as string[]).includes(m[1])) return true;
      return m[2] !== undefined && !(SECTIONS as readonly string[]).includes(m[2]);
    });
    expect(stray).toEqual([]);
  });

  it("(b) gives every file a title, description and numeric order in its frontmatter", () => {
    const problems: string[] = [];
    for (const [file, source] of Object.entries(files)) {
      const { data, present } = parseFrontmatter(source);
      if (!present) {
        problems.push(`${file}: no frontmatter`);
        continue;
      }
      if (!data.title?.trim()) problems.push(`${file}: no title`);
      if (!data.description?.trim()) problems.push(`${file}: no description`);
      if (!/^-?\d+(\.\d+)?$/.test(data.order ?? "")) problems.push(`${file}: order is not a number`);
    }
    expect(problems).toEqual([]);
  });

  it("(c) links only to documentation pages that exist in the same language", () => {
    const broken: string[] = [];
    for (const page of library.pages) {
      for (const href of linksOf(page.blocks)) {
        if (!href.startsWith("/docs")) continue;
        if (!library.resolve(href, page.lang).page) broken.push(`${page.id}.md → ${href}`);
      }
    }
    expect(broken).toEqual([]);
  });

  it("(c) links only to headings that exist on the target page", () => {
    const broken: string[] = [];
    for (const page of library.pages) {
      for (const href of linksOf(page.blocks)) {
        if (!href.startsWith("/docs") || !href.includes("#")) continue;
        const r = library.resolve(href, page.lang);
        if (r.page && !r.anchor) broken.push(`${page.id}.md → ${href}`);
      }
      for (const href of linksOf(page.blocks)) {
        if (!href.startsWith("#")) continue;
        if (!page.headings.some((h) => `#${h.id}` === href)) broken.push(`${page.id}.md → ${href}`);
      }
    }
    expect(broken).toEqual([]);
  });

  it("writes internal links as absolute /docs paths, never relative ones", () => {
    const relativeLinks: string[] = [];
    for (const page of library.pages) {
      for (const href of linksOf(page.blocks)) {
        if (/^\.{0,2}\/?[\w-]+\.md(#.*)?$/.test(href) || /^\.\.?\//.test(href) || /^docs\//.test(href)) {
          relativeLinks.push(`${page.id}.md → ${href}`);
        }
      }
    }
    expect(relativeLinks).toEqual([]);
  });
});

const fixture = (entries: Record<string, string>) => new DocsLibrary(entries);
const md = (title: string, order: number, body = "", description = `About ${title}`) =>
  `---\ntitle: ${title}\ndescription: ${description}\norder: ${order}\n---\n\n${body}`;

describe("DocsLibrary", () => {
  const lib = fixture({
    "./content/en/index.md": md("Docs", 0),
    "./content/nl/index.md": md("Documentatie", 0),
    "./content/en/artifacts/b.md": md("Bravo", 2, "## Retention policy\n\ntext"),
    "./content/en/artifacts/a.md": md("Alpha", 1),
    "./content/nl/artifacts/a.md": md("Alfa", 1, "## Bewaarbeleid"),
    "./content/en/models/m.md": md("Model hub", 1, "## Import a snapshot"),
    "./content/en/unknown/x.md": md("Stray", 1),
  });

  it("ignores folders that are not sections", () => {
    expect(lib.pages.map((p) => p.id)).not.toContain("en/unknown/x");
  });

  it("sorts pages by order and falls back to the other language per page", () => {
    const artifacts = lib.nav("nl").find((s) => s.id === "artifacts")!;
    expect(artifacts.title).toBe("Artefacten");
    expect(artifacts.pages.map((p) => [p.title, p.lang])).toEqual([
      ["Alfa", "nl"],
      ["Bravo", "en"],
    ]);
    expect(lib.find("nl", "artifacts/b")).toMatchObject({ fallback: true, page: { lang: "en" } });
    expect(lib.find("en", "artifacts/a")).toMatchObject({ fallback: false });
    expect(lib.find("en", "artifacts/zz")).toBeNull();
  });

  it("orders previous/next across sections", () => {
    expect(lib.sequence("en").map((p) => p.key)).toEqual(["artifacts/a", "artifacts/b", "models/m"]);
  });

  it("resolves links and anchors in the linking page's language", () => {
    expect(lib.resolve("/docs", "en")).toEqual({ page: true, anchor: true });
    expect(lib.resolve("/docs/artifacts/b#retention-policy", "en")).toEqual({ page: true, anchor: true });
    expect(lib.resolve("/docs/artifacts/b#nope", "en")).toEqual({ page: true, anchor: false });
    expect(lib.resolve("/docs/artifacts/b", "nl").page).toBe(false);
    expect(lib.resolve("/docs/artifacts", "nl").page).toBe(true);
    expect(lib.resolve("/docs/concepts", "en").page).toBe(false);
    expect(lib.resolve("/docs/artifacts/a/", "en").page).toBe(true);
  });

  it("searches titles, descriptions and headings, all words required", () => {
    expect(searchDocs(lib, "en", "retention").map((h) => [h.page.key, h.heading?.id])).toEqual([
      ["artifacts/b", "retention-policy"],
    ]);
    expect(searchDocs(lib, "en", "model").map((h) => h.page.key)).toEqual(["models/m"]);
    expect(searchDocs(lib, "en", "about alpha").map((h) => h.page.key)).toEqual(["artifacts/a"]);
    expect(searchDocs(lib, "en", "alpha snapshot")).toEqual([]);
    expect(searchDocs(lib, "en", "   ")).toEqual([]);
    expect(searchDocs(lib, "nl", "BEWAAR").map((h) => h.page.title)).toEqual(["Alfa"]);
  });

  it("reads the landing text without a section", () => {
    expect(lib.find("en", "index")?.page).toMatchObject({ section: null, path: "/docs", title: "Docs" });
  });
});

describe("docsPathFor", () => {
  it("opens the section that documents the current screen", () => {
    expect(docsPathFor("/containers/acme/app")).toBe("/docs/containers");
    expect(docsPathFor("/admin/models")).toBe("/docs/models");
    expect(docsPathFor("/models")).toBe("/docs/models");
    expect(docsPathFor("/admin/supply-chain")).toBe("/docs/supply-chain");
    expect(docsPathFor("/admin/jobs")).toBe("/docs/operations");
    expect(docsPathFor("/admin/users")).toBe("/docs/administration");
    expect(docsPathFor("/artifacts/libs-release")).toBe("/docs/artifacts");
    expect(docsPathFor("/")).toBe("/docs");
  });
});
