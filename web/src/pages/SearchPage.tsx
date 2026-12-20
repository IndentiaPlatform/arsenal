/**
 * `/search?type=&q=`: results of the header search, for every object type at
 * once (no `type`, the default; see search/AllResults.tsx) or for one type.
 * Artifacts get their own results (task 4.1: name or `repo:path` search,
 * repository filter, sizes, dates, paging, download); the other types render
 * the shared search hits. Artifacts can also be asked for in natural
 * language (`?nl=`, see search/NaturalSearch.tsx).
 */
import { useQuery } from "@tanstack/react-query";
import { ChevronDown } from "lucide-react";
import { useId, useState, type FormEvent } from "react";
import { Link, useSearchParams } from "react-router";
import { PageHeading, SearchField } from "@indentia/ui/ops/shell";
import { Button } from "@indentia/ui/primitives/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@indentia/ui/primitives/collapsible";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { ToggleGroup, ToggleGroupItem } from "@indentia/ui/primitives/toggle-group";
import { queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { AdvancedResults } from "../search/AdvancedResults";
import { AllResults } from "../search/AllResults";
import { AdvancedSearchPanel } from "../search/AdvancedSearchPanel";
import { ADVANCED_PARAMS, advancedParams, parseAdvanced } from "../search/advancedSearch";
import { ArtifactResults } from "../search/ArtifactResults";
import { HitTable } from "../search/HitTable";
import { parseSearchScope, SCOPE_LABEL, SEARCH_SCOPES, searchHref, type SearchScope } from "../search/model";
import { naturalParams, NaturalQueryField, NaturalQueryHelp, NaturalResults } from "../search/NaturalSearch";
import { pushRecent } from "../search/recent";

export function SearchPage() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const [project] = useProjectScope();
  const type = parseSearchScope(params.get("type"));
  const q = (params.get("q") ?? "").trim();
  // Artifacts and "everything" run their own searches (artifacts with sizes and dates).
  const single = type === "all" || type === "artifacts" ? undefined : type;
  const results = useQuery({ ...queries.search(single ?? "packages", q, project), enabled: !!q && !!single });
  // Advanced criteria (task 4.2) replace the name query of an artifact search.
  const advanced = type === "artifacts" ? parseAdvanced(params) : undefined;
  const [advancedOpen, setAdvancedOpen] = useState(!!advanced);
  // A natural-language question (artifacts only) replaces the name query too.
  const nl = type === "artifacts" ? params.get("nl") : null;
  const nlText = (nl ?? "").trim();
  const nlId = useId();
  const modeId = useId();

  // Page form: mirrors the header search for keyboard and small screens.
  const [draft, setDraft] = useState({ type, q, mode: nl !== null ? "nl" : "name", nl: nlText });
  const [seen, setSeen] = useState({ type, q, nl: nlText });
  if (seen.type !== type || seen.q !== q || seen.nl !== nlText) {
    setSeen({ type, q, nl: nlText });
    setDraft({ type, q, mode: nl !== null ? "nl" : q ? "name" : draft.mode, nl: nlText });
  }
  const asking = draft.type === "artifacts" && draft.mode === "nl";
  const ask = (text: string) => {
    const to = `/search?${naturalParams(new URLSearchParams(), text).toString()}`;
    if (text.trim()) pushRecent({ kind: "query", type: "artifacts", label: text.trim(), to });
    setParams(naturalParams(params, text));
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (asking) {
      ask(draft.nl);
      return;
    }
    const next = new URLSearchParams(params);
    next.delete("nl");
    if (draft.type === "all") next.delete("type");
    else next.set("type", draft.type);
    next.set("q", draft.q.trim());
    // A new query starts on page 1; the repository filter only applies to artifacts.
    next.delete("page");
    for (const k of ADVANCED_PARAMS) next.delete(k);
    if (draft.type !== "artifacts" && draft.type !== "all") next.delete("repo");
    if (draft.q.trim())
      pushRecent({ kind: "query", type: draft.type, label: draft.q.trim(), to: searchHref(draft.type, draft.q, project) });
    setParams(next);
  };

  const typeLabel = t(SCOPE_LABEL[type]);
  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("search.title")}
        actions={
          <Button asChild variant="outline" size="sm">
            <Link to={withScope("/search/aql", project)}>{t("aql.open")}</Link>
          </Button>
        }
      />
      <form role="search" aria-label={t("search.title")} onSubmit={submit} className="flex flex-wrap items-end gap-3">
        <div className="flex flex-col gap-1">
          <Label htmlFor="search-type">{t("search.type")}</Label>
          <NativeSelect
            id="search-type"
            value={draft.type}
            onChange={(e) => setDraft((d) => ({ ...d, type: e.target.value as SearchScope }))}
          >
            {SEARCH_SCOPES.map((s) => (
              <NativeSelectOption key={s} value={s}>
                {t(SCOPE_LABEL[s])}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </div>
        {draft.type === "artifacts" ? (
          <div className="flex flex-col gap-1">
            <span id={modeId} className="text-sm font-medium leading-none">
              {t("search.mode")}
            </span>
            <ToggleGroup
              type="single"
              variant="outline"
              value={draft.mode}
              onValueChange={(v) => (v ? setDraft((d) => ({ ...d, mode: v })) : null)}
              aria-labelledby={modeId}
            >
              <ToggleGroupItem value="name">{t("search.mode.name")}</ToggleGroupItem>
              <ToggleGroupItem value="nl">{t("search.mode.nl")}</ToggleGroupItem>
            </ToggleGroup>
          </div>
        ) : null}
        {asking ? (
          <NaturalQueryField id={nlId} value={draft.nl} onChange={(v) => setDraft((d) => ({ ...d, nl: v }))} />
        ) : (
          <SearchField
            id="search-q"
            label={t("search.query")}
            placeholder={t(draft.type === "artifacts" ? "search.query.artifacts" : "search.query.placeholder")}
            value={draft.q}
            onChange={(e) => setDraft((d) => ({ ...d, q: e.target.value }))}
            className="min-w-64 flex-1"
          />
        )}
        <Button type="submit">{t("search.submit")}</Button>
        {asking ? (
          <div className="basis-full">
            <NaturalQueryHelp
              id={nlId}
              value={draft.nl}
              submitted={nlText}
              onExample={(text) => {
                setDraft((d) => ({ ...d, nl: text }));
                ask(text);
              }}
            />
          </div>
        ) : null}
      </form>

      {draft.type === "artifacts" ? (
        <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen} className="flex flex-col gap-3">
          <div>
            <CollapsibleTrigger asChild>
              <Button variant="outline" size="sm">
                {t("search.adv.toggle")}
                <ChevronDown
                  aria-hidden="true"
                  className={advancedOpen ? "rotate-180 transition-transform" : "transition-transform"}
                />
              </Button>
            </CollapsibleTrigger>
          </div>
          <CollapsibleContent>
            <AdvancedSearchPanel
              key={params.get("adv") ? advancedParams(advanced, new URLSearchParams()).toString() : "new"}
              current={advanced}
              onSearch={(query) => setParams(advancedParams(query, params))}
            />
          </CollapsibleContent>
        </Collapsible>
      ) : null}

      {advanced ? (
        <AdvancedResults query={advanced} project={project} />
      ) : nlText ? (
        <NaturalResults text={nlText} project={project} />
      ) : !q ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("search.prompt.title")}</EmptyTitle>
            <EmptyDescription>{t("search.prompt.description")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : type === "all" ? (
        <AllResults q={q} project={project} />
      ) : type === "artifacts" ? (
        <ArtifactResults q={q} project={project} />
      ) : results.isPending ? (
        <Loading />
      ) : results.isError ? (
        <ErrorState error={results.error} onRetry={() => results.refetch()} />
      ) : results.data.length === 0 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("search.noResults")}</EmptyTitle>
            <EmptyDescription>{t("search.noResultsFor", { q, type: typeLabel })}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <div className="flex flex-col gap-2">
          <p className="text-sm text-muted-foreground" aria-live="polite">
            {t("search.count", { count: results.data.length })}
          </p>
          <HitTable hits={results.data} type={single ?? "packages"} project={project} label={t("search.results")} />
        </div>
      )}
    </section>
  );
}
