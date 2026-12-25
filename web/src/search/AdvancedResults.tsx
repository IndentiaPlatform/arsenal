/**
 * Results of an advanced artifact search (task 4.2): the criteria as chips
 * (each removable), the repository filter and header project scope, the
 * shared results table, and for a SHA-1 search the builds that used the file.
 */
import { useQuery } from "@tanstack/react-query";
import { useId } from "react";
import { useSearchParams } from "react-router";
import { FilterBar } from "@indentia/ui/ops/data";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { queries } from "../api";
import { LabelledTagChip as Chip } from "../components/LabelledTagChip";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { advancedChips, advancedParams, validateAdvanced, type AdvancedQuery, type UsedByBuild } from "./advancedSearch";
import { ArtifactResultTable, EmptyBox, useSearchRepos, type DetailColumn } from "./ResultTable";

function UsedByBuilds({ builds }: { builds: UsedByBuild[] | "error" }) {
  const { t } = useI18n();
  return (
    <section aria-label={t("search.adv.builds.title")} className="flex flex-col gap-2 rounded-md border p-3">
      <h2 className="text-sm font-semibold">{t("search.adv.builds.title")}</h2>
      {builds === "error" ? (
        <Alert role="alert">
          <AlertDescription>{t("search.adv.builds.error")}</AlertDescription>
        </Alert>
      ) : builds.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("search.adv.builds.none")}</p>
      ) : (
        <ul className="flex flex-col gap-1 text-sm">
          {builds.map((b) => (
            <li key={`${b.name}/${b.number}`}>{t("search.adv.builds.item", { name: b.name, number: b.number })}</li>
          ))}
        </ul>
      )}
    </section>
  );
}

export function AdvancedResults({ query, project }: { query: AdvancedQuery; project?: string }) {
  const { t, locale } = useI18n();
  const [params, setParams] = useSearchParams();
  const criteriaId = useId();
  const { repo, repos, setRepo, filters, scopeReady, scope } = useSearchRepos(project);
  const problem = validateAdvanced(query);
  const results = useQuery({ ...queries.advancedSearch(query, scope), enabled: scopeReady && !problem });

  const chips = advancedChips(query);
  const describe = (key: MessageKey, values: Record<string, string>) => t(key, values);
  const detail: DetailColumn | undefined =
    query.kind === "archive"
      ? { header: t("search.adv.col.entry"), cell: (r) => <span className="break-all font-mono text-xs">{r.detail}</span> }
      : query.kind === "badChecksum"
        ? { header: t("search.adv.col.mismatch"), cell: (r) => <span className="break-all font-mono text-xs">{r.detail ?? "—"}</span> }
        : query.kind === "usage" || (query.kind === "dates" && query.field === "downloaded")
          ? { header: t("search.adv.col.downloaded"), cell: (r) => <span className="whitespace-nowrap">{r.detail ? formatDate(r.detail, locale) : t("search.adv.never")}</span> }
          : undefined;

  let body;
  if (problem) {
    body = (
      <Alert role="alert">
        <AlertDescription>{t(problem)}</AlertDescription>
      </Alert>
    );
  } else if (project && repos.isPending) body = <Loading />;
  else if (project && repos.isError) body = <ErrorState error={repos.error} onRetry={() => repos.refetch()} />;
  else if (results.isPending) body = <Loading />;
  else if (results.isError) body = <ErrorState error={results.error} onRetry={() => results.refetch()} />;
  else if (results.data.status === "outOfScope") {
    body = (
      <EmptyBox
        title={t("search.outOfScope.title")}
        description={repo ? t("search.outOfScope.repo", { repo, project: project ?? "" }) : t("search.outOfScope.project", { project: project ?? "" })}
      />
    );
  } else {
    const { rows, builds } = results.data;
    body = (
      <>
        {rows.length === 0 ? (
          <EmptyBox
            title={t("search.noResults")}
            description={repo ? t("search.adv.noResultsIn", { repo }) : t("search.adv.noResults")}
            action={
              repo ? (
                <Button variant="outline" size="sm" onClick={() => setRepo(undefined)}>
                  {t("search.filter.allRepos")}
                </Button>
              ) : undefined
            }
          />
        ) : (
          <ArtifactResultTable rows={rows} project={project} detail={detail} />
        )}
        {builds ? <UsedByBuilds builds={builds} /> : null}
      </>
    );
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-sm text-muted-foreground" id={criteriaId}>
          {t("search.adv.criteria")}
        </span>
        <div role="list" aria-labelledby={criteriaId} className="flex flex-wrap items-center gap-1.5">
          {chips.map((c) => {
            const label = describe(c.label, c.values);
            return <Chip key={c.id} label={label} removeLabel={t("search.adv.chip.remove", { label })} onRemove={() => setParams(advancedParams(c.without, params))} />;
          })}
        </div>
        <Button variant="ghost" size="sm" onClick={() => setParams(advancedParams(undefined, params))}>
          {t("search.adv.clear")}
        </Button>
      </div>
      <FilterBar filters={filters} onFilterChange={(_, value) => setRepo(value || undefined)} onClearAll={() => setRepo(undefined)} />
      {body}
    </div>
  );
}
