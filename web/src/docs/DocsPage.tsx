import { useEffect, useLayoutEffect, useMemo, useState, type KeyboardEvent } from "react";
import { Link, Navigate, useLocation, useNavigate, useParams } from "react-router";
import {
  Activity,
  ArrowLeft,
  ArrowRight,
  BookMarked,
  Boxes,
  ChevronRight,
  Container,
  Cpu,
  Globe,
  Info,
  Lightbulb,
  Menu,
  Moon,
  Rocket,
  Search,
  Settings,
  ShieldCheck,
  Sun,
  X,
  type LucideIcon,
} from "lucide-react";
import { Brand } from "../app/Brand";
import { useI18n } from "../i18n/i18n";
import { docs, searchDocs, SECTION_INFO, SECTIONS, type DocLang, type DocPage, type SectionId } from "./content";
import { Blocks, Markdown } from "./Markdown";
import "./docs.css";

const SECTION_ICONS: Record<SectionId, LucideIcon> = {
  "getting-started": Rocket,
  concepts: Lightbulb,
  artifacts: Boxes,
  containers: Container,
  models: Cpu,
  "supply-chain": ShieldCheck,
  administration: Settings,
  operations: Activity,
  reference: BookMarked,
};

const isSection = (s: string | undefined): s is SectionId => (SECTIONS as readonly string[]).includes(s ?? "");

function readPreference(name: string) {
  try {
    return localStorage.getItem("arsenal." + name);
  } catch {
    return null;
  }
}
function writePreference(name: string, value: string) {
  try {
    localStorage.setItem("arsenal." + name, value);
  } catch {
    /* Per-session choice */
  }
}

/** The app's theme preference (shared with the shell), applied to the document. */
function useTheme() {
  const [dark, setDark] = useState(() => readPreference("theme") !== "light");
  useLayoutEffect(() => {
    const root = document.documentElement;
    root.classList.toggle("dark", dark);
    root.dataset.theme = root.dataset.iuTheme = dark ? "dark" : "light";
  }, [dark]);
  const toggle = () => {
    setDark(!dark);
    writePreference("theme", dark ? "light" : "dark");
  };
  return [dark, toggle] as const;
}

function Crumbs({ lang, page }: { lang: DocLang; page?: DocPage }) {
  const { t } = useI18n();
  const section = page?.section ? docs.nav(lang).find((s) => s.id === page.section) : undefined;
  // A section's overview page usually carries the section's name: show it once.
  const same = section !== undefined && page !== undefined && section.title === page.title;
  return (
    <nav className="docs-crumbs" aria-label={t("nav.breadcrumbs")}>
      <Link to="/docs">{t("docs.home")}</Link>
      {section && !same && (
        <>
          <ChevronRight aria-hidden />
          {section.pages[0] ? <Link to={section.pages[0].path}>{section.title}</Link> : <span>{section.title}</span>}
        </>
      )}
      {page && (
        <>
          <ChevronRight aria-hidden />
          <span aria-current="page">{page.title}</span>
        </>
      )}
    </nav>
  );
}

function SearchResults({ lang, query, onPick }: { lang: DocLang; query: string; onPick: () => void }) {
  const { t } = useI18n();
  const hits = useMemo(() => searchDocs(docs, lang, query), [lang, query]);
  if (!hits.length) {
    return (
      <p className="docs-empty" role="status">
        {t("docs.noResults", { q: query.trim() })}
      </p>
    );
  }
  return (
    <ul className="docs-results" aria-label={t("docs.results")}>
      {hits.map(({ page, heading }) => (
        <li key={page.id + (heading?.id ?? "")}>
          <Link to={heading ? `${page.path}#${heading.id}` : page.path} onClick={onPick}>
            <strong>{page.title}</strong>
            <small>
              {page.section ? SECTION_INFO[page.section][lang].title : t("docs.home")}
              {heading ? ` · ${heading.text}` : ""}
            </small>
            {page.description && <span>{page.description}</span>}
          </Link>
        </li>
      ))}
    </ul>
  );
}

function Sidebar({ lang, current }: { lang: DocLang; current?: DocPage }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const close = () => {
    setOpen(false);
    setQuery("");
  };
  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Escape") setQuery("");
    if (e.key === "Enter") {
      const [first] = searchDocs(docs, lang, query, 1);
      if (first) {
        navigate(first.heading ? `${first.page.path}#${first.heading.id}` : first.page.path);
        close();
      }
    }
  };
  const searching = query.trim() !== "";
  return (
    <aside className="docs-side" data-open={open}>
      <div className="docs-search" role="search">
        <Search aria-hidden />
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onKey}
          maxLength={200}
          placeholder={t("docs.search")}
          aria-label={t("docs.search")}
          title={t("docs.searchHint")}
        />
        {searching && (
          <button type="button" onClick={() => setQuery("")} aria-label={t("docs.clear")} title={t("docs.clear")}>
            <X />
          </button>
        )}
      </div>
      {searching ? (
        <SearchResults lang={lang} query={query} onPick={close} />
      ) : (
        <>
          <button
            type="button"
            className="docs-menu"
            aria-expanded={open}
            aria-controls="docs-sections"
            onClick={() => setOpen(!open)}
          >
            {open ? <X aria-hidden /> : <Menu aria-hidden />}
            {current?.title ?? t("docs.menu")}
          </button>
          <nav id="docs-sections" className="docs-nav" aria-label={t("docs.sections")}>
            {docs.nav(lang).map((section) => {
              const Icon = SECTION_ICONS[section.id];
              return (
                <div key={section.id}>
                  <strong>
                    <Icon aria-hidden />
                    {section.title}
                  </strong>
                  {section.pages.length ? (
                    <ul>
                      {section.pages.map((p) => (
                        <li key={p.key}>
                          <Link
                            to={p.path}
                            aria-current={current?.key === p.key ? "page" : undefined}
                            lang={p.lang !== lang ? p.lang : undefined}
                            onClick={close}
                          >
                            {p.title}
                          </Link>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p className="docs-soon">{t("docs.soon")}</p>
                  )}
                </div>
              );
            })}
          </nav>
        </>
      )}
    </aside>
  );
}

/** The page body; a leading `# Title` in the Markdown replaces the frontmatter title. */
function Body({ page, lead }: { page: DocPage; lead: boolean }) {
  const first = page.blocks[0];
  const ownTitle = first?.type === "heading" && first.level === 1;
  return (
    <>
      {!ownTitle && <h1>{page.title}</h1>}
      {ownTitle && <Blocks blocks={[first]} />}
      {lead && page.description && <p className="docs-lead">{page.description}</p>}
      <Markdown blocks={ownTitle ? page.blocks.slice(1) : page.blocks} />
    </>
  );
}

function Toc({ page }: { page: DocPage }) {
  const { t } = useI18n();
  const entries = page.headings.filter((h) => h.level === 2 || h.level === 3);
  if (entries.length < 2) return null;
  return (
    <aside className="docs-toc">
      <nav aria-label={t("docs.onThisPage")}>
        <strong>{t("docs.onThisPage")}</strong>
        <ul>
          {entries.map((h) => (
            <li key={h.id} data-level={h.level}>
              <a href={`#${h.id}`}>{h.text}</a>
            </li>
          ))}
        </ul>
      </nav>
    </aside>
  );
}

function FallbackNotice() {
  const { t } = useI18n();
  return (
    <p className="docs-callout docs-fallback" data-kind="note" role="note">
      <Globe aria-hidden />
      <span>{t("docs.fallback")}</span>
    </p>
  );
}

function Home({ lang }: { lang: DocLang }) {
  const { t } = useI18n();
  const intro = docs.find(lang, "index");
  return (
    <article className="docs-article docs-home" lang={intro?.fallback ? intro.page.lang : undefined}>
      {intro?.fallback && <FallbackNotice />}
      {intro ? <Body page={intro.page} lead={false} /> : <h1>{t("docs.title")}</h1>}
      <h2 className="docs-cards-title">{t("docs.browse")}</h2>
      <ul className="docs-cards">
        {docs.nav(lang).map((section) => {
          const Icon = SECTION_ICONS[section.id];
          const first = section.pages[0];
          const count = section.pages.length;
          return (
            <li key={section.id} id={`section-${section.id}`} className="docs-card" data-empty={!first}>
              <div className="docs-card-head">
                <Icon aria-hidden />
                <h3>{first ? <Link to={first.path}>{section.title}</Link> : section.title}</h3>
              </div>
              <p>{section.description}</p>
              {first ? (
                <>
                  <ul>
                    {section.pages.slice(0, 4).map((p) => (
                      <li key={p.key}>
                        <Link to={p.path}>{p.title}</Link>
                      </li>
                    ))}
                  </ul>
                  <small>{count === 1 ? t("docs.onePage") : t("docs.pageCount", { n: count })}</small>
                </>
              ) : (
                <small>{t("docs.soon")}</small>
              )}
            </li>
          );
        })}
      </ul>
    </article>
  );
}

function Pager({ lang, page }: { lang: DocLang; page: DocPage }) {
  const { t } = useI18n();
  const sequence = docs.sequence(lang);
  const at = sequence.findIndex((p) => p.key === page.key);
  const prev = at > 0 ? sequence[at - 1] : undefined;
  const next = at >= 0 ? sequence[at + 1] : undefined;
  if (!prev && !next) return null;
  return (
    <nav className="docs-pager" aria-label={`${t("docs.previous")} / ${t("docs.next")}`}>
      {prev ? (
        <Link to={prev.path} rel="prev">
          <small>
            <ArrowLeft aria-hidden />
            {t("docs.previous")}
          </small>
          <span>{prev.title}</span>
        </Link>
      ) : (
        <span />
      )}
      {next && (
        <Link to={next.path} rel="next" data-next>
          <small>
            {t("docs.next")}
            <ArrowRight aria-hidden />
          </small>
          <span>{next.title}</span>
        </Link>
      )}
    </nav>
  );
}

function NotFound() {
  const { t } = useI18n();
  return (
    <article className="docs-article">
      <h1>{t("docs.notFound")}</h1>
      <p className="docs-callout" data-kind="warning">
        <Info aria-hidden />
        <span>{t("docs.notFoundText")}</span>
      </p>
      <p>
        <Link to="/docs">{t("docs.backHome")}</Link>
      </p>
    </article>
  );
}

/**
 * `/docs`, `/docs/<section>` and `/docs/<section>/<slug>`: the documentation site.
 * Public (outside the sign-in gate) and in the app's language.
 */
export function DocsPage() {
  const { t, locale, setLocale } = useI18n();
  const lang: DocLang = locale === "nl" ? "nl" : "en";
  const [dark, toggleTheme] = useTheme();
  const { pathname, hash } = useLocation();
  const parts = (useParams()["*"] ?? "").split("/").filter(Boolean);

  let view: "home" | "article" | "missing" | "section" = "missing";
  let found: { page: DocPage; fallback: boolean } | null = null;
  let sectionTarget: string | null = null;
  if (parts.length === 0) view = "home";
  else if (parts.length === 1 && isSection(parts[0])) {
    view = "section";
    sectionTarget = docs.nav(lang).find((s) => s.id === parts[0])?.pages[0]?.path ?? "/docs";
  } else if (parts.length === 2 && isSection(parts[0])) {
    found = docs.find(lang, `${parts[0]}/${parts[1]}`);
    if (found) view = "article";
  }
  const page = found?.page;
  const title = page ? page.title : view === "missing" ? t("docs.notFound") : t("docs.title");

  useEffect(() => {
    document.title = `${title} · Arsenal`;
  }, [title]);
  useEffect(() => {
    if (hash) {
      let id = hash.slice(1);
      try {
        id = decodeURIComponent(id);
      } catch {
        /* keep the raw anchor */
      }
      document.getElementById(id)?.scrollIntoView?.({ block: "start" });
    } else {
      document.scrollingElement?.scrollTo?.(0, 0);
    }
  }, [pathname, hash, lang]);

  if (view === "section") return <Navigate replace to={sectionTarget!} />;
  const nl = locale === "nl";
  return (
    <div className="docs-shell">
      <header className="docs-head">
        <Link to="/" className="docs-brand" aria-label={t("docs.openApp")}>
          <Brand />
        </Link>
        <Link to="/docs" className="docs-head-title">
          {t("docs.home")}
        </Link>
        <div className="docs-tools">
          <button
            type="button"
            className="ar-icon"
            onClick={() => setLocale(nl ? "en" : "nl")}
            aria-label={t("docs.switchLanguage")}
            title={t("docs.switchLanguage")}
          >
            <Globe />
            <span>{locale.toUpperCase()}</span>
          </button>
          <button
            type="button"
            className="ar-icon"
            onClick={toggleTheme}
            aria-label={t("docs.theme")}
            title={t("docs.theme")}
          >
            {dark ? <Sun /> : <Moon />}
          </button>
          <Link to="/" className="docs-open">
            {t("docs.openApp")}
          </Link>
        </div>
      </header>
      <div className="docs-body" data-toc={view === "article" && page ? "true" : "false"}>
        <Sidebar key={lang} lang={lang} current={page} />
        <main className="docs-main">
          <Crumbs lang={lang} page={page} />
          {view === "home" && <Home lang={lang} />}
          {view === "missing" && <NotFound />}
          {view === "article" && page && (
            <>
              <article className="docs-article" lang={found!.fallback ? page.lang : undefined}>
                {found!.fallback && <FallbackNotice />}
                <Body page={page} lead />
              </article>
              <Pager lang={lang} page={page} />
            </>
          )}
        </main>
        {view === "article" && page && <Toc page={page} />}
      </div>
    </div>
  );
}
