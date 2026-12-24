/**
 * Header search: a type picker (everything by default) next to the library
 * omnibox. Enter opens `/search?type=&q=` (keeping the project scope); Ctrl/Cmd+K opens the
 * command palette with recent items and live results.
 */
import { useEffect, useState } from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router";
import { HeaderOmnibox } from "@indentia/ui";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { useProjectScope } from "../app/scope";
import { useI18n } from "../i18n/i18n";
import { DEFAULT_SEARCH_SCOPE, parseSearchScope, SCOPE_LABEL, SEARCH_SCOPES, searchHref, type SearchScope } from "./model";
import { pushRecent } from "./recent";
import { SearchPalette } from "./SearchPalette";

const isMac = () => typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

export function GlobalSearch() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const [params] = useSearchParams();
  const [project] = useProjectScope();
  const onSearchPage = pathname === "/search";

  // Follow the URL while the result page is open (back/forward, page form).
  const urlType = onSearchPage ? parseSearchScope(params.get("type")) : null;
  const urlQuery = onSearchPage ? (params.get("q") ?? "") : null;
  const [type, setType] = useState<SearchScope>(urlType ?? DEFAULT_SEARCH_SCOPE);
  const [value, setValue] = useState(urlQuery ?? "");
  const [seen, setSeen] = useState({ urlType, urlQuery });
  if (seen.urlType !== urlType || seen.urlQuery !== urlQuery) {
    setSeen({ urlType, urlQuery });
    if (urlType) setType(urlType);
    if (urlQuery !== null) setValue(urlQuery);
  }

  const [paletteOpen, setPaletteOpen] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((o) => !o);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const submit = (q: string) => {
    const query = q.trim();
    if (!query) return;
    const to = searchHref(type, query, project);
    pushRecent({ kind: "query", type, label: query, to });
    navigate(to);
  };

  const placeholder = type === "all" ? t("search.placeholder.all") : t("search.placeholder", { type: t(SCOPE_LABEL[type]) });
  return (
    <div className="flex w-full min-w-0 max-w-3xl items-center gap-2">
      <NativeSelect size="sm" aria-label={t("search.type")} value={type} onChange={(e) => setType(e.target.value as SearchScope)}>
        {SEARCH_SCOPES.map((s) => (
          <NativeSelectOption key={s} value={s}>
            {t(SCOPE_LABEL[s])}
          </NativeSelectOption>
        ))}
      </NativeSelect>
      <HeaderOmnibox
        value={value}
        onChange={setValue}
        onSearch={submit}
        placeholder={placeholder}
        searchLabel={t("search.submit")}
        clearLabel={t("search.clear")}
        kbdHint={isMac() ? "⌘K" : "Ctrl K"}
        hotkey={false}
      />
      <SearchPalette open={paletteOpen} onOpenChange={setPaletteOpen} type={type} project={project} />
    </div>
  );
}
