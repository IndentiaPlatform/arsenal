/**
 * Natural-language mode of `/search` (`?type=artifacts&nl=<question>`): the
 * question field with a live reading of it and example questions, and the
 * results with the understood criteria as removable chips. Removing a chip
 * removes the words it was read from, so the question in the URL stays the
 * one source of truth. The criteria run as one AQL query (see
 * `naturalQuery.ts`) and open in the advanced search or the AQL editor.
 */
import { useQuery } from "@tanstack/react-query";
import { Code, SlidersHorizontal } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { FilterBar } from "@indentia/ui/ops/data";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { artifactory, queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { LabelledTagChip as Chip } from "../components/LabelledTagChip";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { ADVANCED_PARAMS, advancedParams } from "./advancedSearch";
import {
  aqlRows,
  describeCriterion,
  describeProblem,
  formatLabel,
  parseNatural,
  removeSpans,
  toAdvanced,
  toAql,
  understood,
  type AqlItemRow,
  type NaturalRow,
} from "./naturalQuery";
import { ArtifactResultTable, EmptyBox, useSearchRepos, type DetailColumn } from "./ResultTable";

export const NL_EXAMPLES: MessageKey[] = [
  "search.nl.example.1",
  "search.nl.example.2",
  "search.nl.example.3",
  "search.nl.example.4",
  "search.nl.example.5",
  "search.nl.example.6",
];

/** The URL of a question (an empty one goes back to the prompt); it replaces any other search. */
export function naturalParams(base: URLSearchParams, text: string): URLSearchParams {
  const next = new URLSearchParams(base);
  for (const k of [...ADVANCED_PARAMS, "q", "page", "nl"]) next.delete(k);
  next.set("type", "artifacts");
  if (text.trim()) next.set("nl", text.trim());
  return next;
}

/** The question field of the page form (label and input; help and reading below the form row). */
export function NaturalQueryField({
  id,
  value,
  onChange,
}: {
  id: string;
  value: string;
  onChange: (value: string) => void;
}) {
  const { t } = useI18n();
  return (
    <div className="flex min-w-64 flex-1 flex-col gap-1">
      <Label htmlFor={id}>{t("search.nl.label")}</Label>
      <Input
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={t("search.nl.placeholder")}
        aria-describedby={`${id}-hint ${id}-reading`}
        autoComplete="off"
        spellCheck={false}
        enterKeyHint="search"
      />
    </div>
  );
}

/**
 * Hint, live reading of the question being typed (hidden while it is the
 * question whose results show below), and example questions (each runs at once).
 */
export function NaturalQueryHelp({
  id,
  value,
  submitted,
  onExample,
}: {
  id: string;
  value: string;
  submitted: string;
  onExample: (text: string) => void;
}) {
  const { t, locale } = useI18n();
  const [project] = useProjectScope();
  // The same (cached) list the results use, so a repository key reads the same in both.
  const repos = useQuery(queries.repositories(project ? { project } : {}));
  const reading = useMemo(
    () => parseNatural(value, { repos: repos.data?.items.map((r) => r.key) }),
    [value, repos.data],
  );
  const pending = value.trim() !== "" && value.trim() !== submitted;
  return (
    <div className="flex flex-col gap-2">
      <p id={`${id}-hint`} className="text-xs text-muted-foreground">
        {t("search.nl.hint")}
      </p>
      <div id={`${id}-reading`} aria-live="polite" className="flex min-h-6 flex-wrap items-center gap-1.5 text-xs">
        {pending ? (
          <>
            <span className="text-muted-foreground">{t("search.nl.reading")}</span>
            {reading.criteria.length ? (
              reading.criteria.map((c, i) => (
                <Badge key={i} variant="secondary">
                  {describeCriterion(c, t, locale)}
                </Badge>
              ))
            ) : (
              <span>{t("search.nl.nothing")}</span>
            )}
          </>
        ) : null}
      </div>
      <div role="group" aria-labelledby={`${id}-examples`} className="flex flex-wrap items-center gap-2">
        <span id={`${id}-examples`} className="text-sm text-muted-foreground">
          {t("search.nl.examples")}
        </span>
        {NL_EXAMPLES.map((key) => (
          <Button
            key={key}
            type="button"
            variant="outline"
            size="sm"
            className="h-auto whitespace-normal py-1 text-left"
            onClick={() => onExample(t(key))}
          >
            {t(key)}
          </Button>
        ))}
      </div>
    </div>
  );
}

/** Results of a question: the criteria as chips, the actions on them and the matching artifacts. */
export function NaturalResults({ text, project }: { text: string; project?: string }) {
  const { t, locale } = useI18n();
  const [params, setParams] = useSearchParams();
  const criteriaId = useId();
  const { repo, repos, setRepo, filters, scope } = useSearchRepos(project);
  // One clock per question, so relative dates (and the query key) stay put while it is shown.
  const [clock, setClock] = useState(() => ({ text, now: new Date() }));
  if (clock.text !== text) setClock({ text, now: new Date() });
  const parse = useMemo(
    () => parseNatural(text, { now: clock.now, repos: repos.data?.items.map((r) => r.key) }),
    [text, clock.now, repos.data],
  );

  const ok = understood(parse);
  const needsRepos = !!project || parse.criteria.some((c) => c.kind === "format" || c.kind === "repo");
  const reposReady = !needsRepos || repos.isSuccess;
  const compiled = reposReady ? toAql(parse, { repos: repos.data?.items, scope }) : undefined;
  const aql = compiled?.status === "ok" ? compiled.aql : "";
  const results = useQuery({
    queryKey: ["search", "natural", aql],
    queryFn: ({ signal }) => artifactory.aql<AqlItemRow>(aql, signal).then((r) => aqlRows(r.results)),
    enabled: !!aql,
    retry: false,
    staleTime: 30_000,
  });

  const advanced = toAdvanced(parse);
  const openAdvanced = () => {
    if (!advanced) return;
    const base = new URLSearchParams(params);
    base.delete("nl");
    if (advanced.repo) base.set("repo", advanced.repo);
    setParams(advancedParams(advanced.query, base));
  };
  const ask = (next: string) => setParams(naturalParams(params, next));

  const uploaded: DetailColumn = {
    header: t("search.nl.col.uploaded"),
    cell: (r) => {
      const row = r as NaturalRow;
      return (
        <span className="whitespace-nowrap">
          {formatDate(row.created, locale)}
          {row.createdBy ? <span className="text-muted-foreground"> · {row.createdBy}</span> : null}
        </span>
      );
    },
  };

  let body;
  if (!ok) {
    body = (
      <EmptyBox
        title={t("search.nl.notUnderstood.title")}
        description={t("search.nl.notUnderstood.description", { q: text })}
      />
    );
  } else if (!reposReady && repos.isError) body = <ErrorState error={repos.error} onRetry={() => repos.refetch()} />;
  else if (!compiled) body = <Loading />;
  else if (compiled.status === "noRepos") {
    body = (
      <EmptyBox
        title={t("search.nl.noRepos.title")}
        description={t("search.nl.noRepos.description", { format: compiled.formats.map(formatLabel).join(", ") })}
        action={
          repo ? (
            <Button variant="outline" size="sm" onClick={() => setRepo(undefined)}>
              {t("search.filter.allRepos")}
            </Button>
          ) : undefined
        }
      />
    );
  } else if (compiled.status === "outOfScope") {
    body = (
      <EmptyBox
        title={t("search.outOfScope.title")}
        description={
          repo
            ? t("search.outOfScope.repo", { repo, project: project ?? "" })
            : t("search.outOfScope.project", { project: project ?? "" })
        }
      />
    );
  } else if (compiled.status === "notUnderstood") {
    body = (
      <EmptyBox
        title={t("search.nl.notUnderstood.title")}
        description={t("search.nl.notUnderstood.description", { q: text })}
      />
    );
  } else if (results.isPending) body = <Loading />;
  else if (results.isError) body = <ErrorState error={results.error} onRetry={() => results.refetch()} />;
  else if (results.data.length === 0) {
    body = (
      <EmptyBox
        title={t("search.noResults")}
        description={t("search.nl.noResults")}
        action={
          repo ? (
            <Button variant="outline" size="sm" onClick={() => setRepo(undefined)}>
              {t("search.filter.allRepos")}
            </Button>
          ) : undefined
        }
      />
    );
  } else {
    const capped = !compiled.explicitLimit && results.data.length >= compiled.limit;
    body = (
      <ArtifactResultTable
        rows={results.data}
        project={project}
        detail={uploaded}
        note={capped ? t("search.nl.capped", { count: compiled.limit }) : undefined}
      />
    );
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        {parse.criteria.length ? (
          <span className="text-sm text-muted-foreground" id={criteriaId}>
            {t("search.nl.criteria")}
          </span>
        ) : null}
        <div role="list" aria-labelledby={criteriaId} className="flex flex-wrap items-center gap-1.5">
          {parse.criteria.map((c, i) => {
            const label = describeCriterion(c, t, locale);
            return (
              <Chip
                key={`${i}:${label}`}
                label={label}
                removeLabel={t("search.adv.chip.remove", { label })}
                onRemove={() => ask(removeSpans(text, c.spans))}
              />
            );
          })}
        </div>
        <Button variant="ghost" size="sm" onClick={() => ask("")}>
          {t("search.adv.clear")}
        </Button>
      </div>
      {parse.problems.length ? (
        <Alert role="status">
          <AlertDescription>
            <ul className="flex flex-col gap-1">
              {parse.problems.map((p, i) => (
                <li key={i}>{describeProblem(p, t)}</li>
              ))}
            </ul>
          </AlertDescription>
        </Alert>
      ) : null}
      {ok ? (
        <div className="flex flex-wrap items-center gap-2">
          {advanced ? (
            <Button variant="outline" size="sm" onClick={openAdvanced}>
              <SlidersHorizontal aria-hidden="true" />
              {t("search.nl.openAdvanced")}
            </Button>
          ) : null}
          {aql ? (
            <Button asChild variant="outline" size="sm">
              <Link to={withScope(`/search/aql?${new URLSearchParams({ query: aql }).toString()}`, project)}>
                <Code aria-hidden="true" />
                {t("search.nl.openAql")}
              </Link>
            </Button>
          ) : null}
          {!advanced && aql ? <span className="text-xs text-muted-foreground">{t("search.nl.aqlOnly")}</span> : null}
        </div>
      ) : null}
      {ok ? (
        <FilterBar
          filters={filters}
          onFilterChange={(_, value) => setRepo(value || undefined)}
          onClearAll={() => setRepo(undefined)}
        />
      ) : null}
      {body}
    </div>
  );
}
