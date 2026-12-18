/**
 * The documentation pages, bundled at build time from `content/<lang>/<section>/<slug>.md`
 * (and the landing text in `content/<lang>/index.md`). Nothing is fetched at runtime.
 */
import { headingsOf, parseFrontmatter, parseMarkdown, type Block, type Heading } from "./parser";

export type DocLang = "en" | "nl";
export const DOC_LANGS: DocLang[] = ["en", "nl"];

/** Section folders, in navigation order. */
export const SECTIONS = [
  "getting-started",
  "concepts",
  "artifacts",
  "containers",
  "models",
  "supply-chain",
  "administration",
  "operations",
  "reference",
] as const;
export type SectionId = (typeof SECTIONS)[number];

export const SECTION_INFO: Record<SectionId, Record<DocLang, { title: string; description: string }>> = {
  "getting-started": {
    en: { title: "Getting started", description: "Sign in, find your way around and publish a first package." },
    nl: { title: "Aan de slag", description: "Aanmelden, de weg vinden en een eerste pakket publiceren." },
  },
  concepts: {
    en: {
      title: "Concepts",
      description: "Repositories, projects, permissions and the other ideas Arsenal is built on.",
    },
    nl: {
      title: "Concepten",
      description: "Repositories, projecten, rechten en de andere begrippen waar Arsenal op rust.",
    },
  },
  artifacts: {
    en: { title: "Artifacts", description: "Store, browse and resolve packages for every supported format." },
    nl: { title: "Artefacten", description: "Pakketten opslaan, doorzoeken en ophalen voor elk ondersteund formaat." },
  },
  containers: {
    en: { title: "Containers", description: "Push and pull images, organize repositories and run builds." },
    nl: {
      title: "Containers",
      description: "Images pushen en pullen, repositories ordenen en builds draaien.",
    },
  },
  models: {
    en: { title: "Models", description: "Import, review and release machine learning models for inference." },
    nl: { title: "Modellen", description: "ML-modellen importeren, beoordelen en vrijgeven voor inferentie." },
  },
  "supply-chain": {
    en: { title: "Supply chain", description: "Published inventories, findings and reports on what you ship." },
    nl: {
      title: "Toeleveringsketen",
      description: "Gepubliceerde inventarissen, bevindingen en rapporten over wat je uitlevert.",
    },
  },
  administration: {
    en: { title: "Administration", description: "Users, groups, tokens, identity providers and system settings." },
    nl: { title: "Beheer", description: "Gebruikers, groepen, tokens, identiteitsproviders en systeeminstellingen." },
  },
  operations: {
    en: { title: "Operations", description: "Deploy, monitor, back up and upgrade an Arsenal installation." },
    nl: { title: "Operatie", description: "Een Arsenal-installatie uitrollen, bewaken, back-uppen en upgraden." },
  },
  reference: {
    en: { title: "Reference", description: "APIs, client configuration, settings and error codes at a glance." },
    nl: { title: "Naslag", description: "API's, clientconfiguratie, instellingen en foutcodes in één oogopslag." },
  },
};

export type DocPage = {
  /** `en/artifacts/maven` — or `en/index` for the landing text. */
  id: string;
  /** `artifacts/maven`, the same in every language; `index` for the landing text. */
  key: string;
  lang: DocLang;
  section: SectionId | null;
  slug: string;
  /** Route path: `/docs/<section>/<slug>`, or `/docs` for the landing text. */
  path: string;
  title: string;
  description: string;
  order: number;
  blocks: Block[];
  headings: Heading[];
  /** Raw frontmatter fields, for the content checks. */
  meta: Record<string, string>;
  frontmatter: boolean;
};

/** Parses one file into a page; `file` is the glob key (`./content/en/artifacts/maven.md`). */
export function toPage(file: string, source: string): DocPage | null {
  const m = /content\/(en|nl)\/(?:([^/]+)\/)?([^/]+)\.md$/.exec(file);
  if (!m) return null;
  const lang = m[1] as DocLang;
  const folder = m[2] ?? null;
  const slug = m[3];
  if (folder !== null && !(SECTIONS as readonly string[]).includes(folder)) return null;
  const section = folder as SectionId | null;
  const { data, body, present } = parseFrontmatter(source);
  const blocks = parseMarkdown(body);
  const order = Number(data.order);
  return {
    id: `${lang}/${section ? `${section}/` : ""}${slug}`,
    key: section ? `${section}/${slug}` : slug,
    lang,
    section,
    slug,
    path: section ? `/docs/${section}/${slug}` : "/docs",
    title: data.title || slug,
    description: data.description ?? "",
    order: data.order !== undefined && data.order !== "" && Number.isFinite(order) ? order : Number.MAX_SAFE_INTEGER,
    blocks,
    headings: headingsOf(blocks),
    meta: data,
    frontmatter: present,
  };
}

const raw = import.meta.glob("./content/**/*.md", { query: "?raw", import: "default", eager: true }) as Record<
  string,
  string
>;

export class DocsLibrary {
  readonly pages: DocPage[];
  private byId = new Map<string, DocPage>();

  constructor(files: Record<string, string>) {
    this.pages = Object.entries(files)
      .map(([file, source]) => toPage(file, source))
      .filter((p): p is DocPage => p !== null);
    for (const p of this.pages) this.byId.set(p.id, p);
  }

  /** The page in `lang`, or its twin in the other language. */
  find(lang: DocLang, key: string): { page: DocPage; fallback: boolean } | null {
    const own = this.byId.get(`${lang}/${key}`);
    if (own) return { page: own, fallback: false };
    const other = this.byId.get(`${lang === "en" ? "nl" : "en"}/${key}`);
    return other ? { page: other, fallback: true } : null;
  }

  /** The navigation for `lang`: every section with its pages sorted by `order` (falling back per page). */
  nav(lang: DocLang): { id: SectionId; title: string; description: string; pages: DocPage[] }[] {
    return SECTIONS.map((id) => {
      const keys = new Set(this.pages.filter((p) => p.section === id).map((p) => p.key));
      const pages = [...keys]
        .map((key) => this.find(lang, key)!.page)
        .sort((a, b) => a.order - b.order || a.title.localeCompare(b.title));
      return { id, ...SECTION_INFO[id][lang], pages };
    });
  }

  /** All section pages for `lang` in reading order (for previous/next). */
  sequence(lang: DocLang): DocPage[] {
    return this.nav(lang).flatMap((s) => s.pages);
  }

  /**
   * Whether a `/docs/...` link (optionally with `#anchor`) written in a `lang` page points at a page
   * in that same language, and at one of its headings. `/docs/<section>` counts when the section has pages.
   */
  resolve(href: string, lang: DocLang): { page: boolean; anchor: boolean } {
    const [path, hash = ""] = href.split("#");
    const clean = path.split("?")[0].replace(/\/+$/, "");
    let page: DocPage | undefined;
    if (clean === "/docs") page = this.byId.get(`${lang}/index`);
    else {
      const m = /^\/docs\/([^/]+)(?:\/([^/]+))?$/.exec(clean);
      if (m?.[2]) page = this.byId.get(`${lang}/${m[1]}/${m[2]}`);
      else if (m) {
        const any = this.pages.some((p) => p.lang === lang && p.section === m[1]);
        return { page: any, anchor: any && !hash };
      }
    }
    if (!page) return { page: false, anchor: false };
    if (!hash) return { page: true, anchor: true };
    let id = hash;
    try {
      id = decodeURIComponent(hash);
    } catch {
      /* keep the raw anchor */
    }
    return { page: true, anchor: page.headings.some((h) => h.id === id) };
  }
}

export const docs = new DocsLibrary(raw);

// ----------------------------------------------------------------- search

const fold = (s: string) => s.normalize("NFKD").replace(/[̀-ͯ]/g, "").toLowerCase();

export type SearchHit = { page: DocPage; heading: Heading | null; score: number };

/** Pages whose title, description or headings contain every word of `query`. */
export function searchDocs(library: DocsLibrary, lang: DocLang, query: string, limit = 20): SearchHit[] {
  const terms = fold(query).split(/\s+/).filter(Boolean);
  if (!terms.length) return [];
  const hits: SearchHit[] = [];
  for (const page of library.sequence(lang)) {
    const title = fold(page.title);
    const description = fold(page.description);
    const headings = page.headings.map((h) => ({ h, text: fold(h.text) }));
    const all = [title, description, ...headings.map((h) => h.text)].join("\n");
    if (!terms.every((t) => all.includes(t))) continue;
    let score = 0;
    for (const t of terms) {
      if (title.includes(t)) score += title.startsWith(t) ? 4 : 3;
      if (headings.some((h) => h.text.includes(t))) score += 2;
      if (description.includes(t)) score += 1;
    }
    const titleCovers = terms.every((t) => title.includes(t));
    const heading = titleCovers
      ? null
      : (headings.find((h) => terms.every((t) => h.text.includes(t)))?.h ??
        headings.find((h) => terms.some((t) => h.text.includes(t)))?.h ??
        null);
    hits.push({ page, heading, score });
  }
  return hits.sort((a, b) => b.score - a.score).slice(0, limit);
}
