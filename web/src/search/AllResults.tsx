/**
 * `/search?q=` without a type: every type is searched at once. A row of
 * counts links to the page of one type; packages, builds and release bundles
 * show their first hits, artifacts get the full result table (repository
 * filter, sizes, paging). Types without hits are named in one line.
 */
import { useQueries, useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { queries } from "../api";
import { useI18n } from "../i18n/i18n";
import { ArtifactResults } from "./ArtifactResults";
import { HitTable } from "./HitTable";
import { SEARCH_TYPES, searchHref, TYPE_LABEL, type SearchType } from "./model";
import { EmptyBox, useSearchRepos } from "./ResultTable";

/** Hits shown per type before "show all" links to that type's page. */
export const ALL_SECTION_LIMIT = 5;

const OTHER_TYPES = SEARCH_TYPES.filter((s): s is Exclude<SearchType, "artifacts"> => s !== "artifacts");

export function AllResults({ q, project }: { q: string; project?: string }) {
  const { t } = useI18n();
  const others = useQueries({ queries: OTHER_TYPES.map((s) => queries.search(s, q, project)) });
  // The same query as ArtifactResults below (shared through the cache), for the count.
  const { repo, scopeReady, scope } = useSearchRepos(project);
  const artifacts = useQuery({ ...queries.artifactSearch(q, scope), enabled: scopeReady });

  // A count, "…" while the search runs, "—" when it failed or has no count (a pattern that needs a repository).
  const counted = (pending: boolean, count: number | undefined) => (count !== undefined ? count : pending ? "…" : "—");
  const counts = new Map<SearchType, number | string>([
    ["artifacts", counted(artifacts.isPending, artifacts.data?.status === "ok" ? artifacts.data.rows.length : undefined)],
    ...OTHER_TYPES.map((s, i) => [s, counted(others[i].isPending, others[i].data?.length)] as const),
  ]);
  // Artifacts stay visible when a filter or a pattern needs explaining.
  const artifactsEmpty = artifacts.data?.status === "ok" && artifacts.data.rows.length === 0 && !repo;
  const empty = [
    ...OTHER_TYPES.filter((_, i) => others[i].data?.length === 0),
    ...(artifactsEmpty ? ["artifacts" as const] : []),
  ];

  if (empty.length === SEARCH_TYPES.length) {
    return <EmptyBox title={t("search.noResults")} description={t("search.all.empty", { q })} />;
  }

  return (
    <div className="flex flex-col gap-6">
      <nav aria-label={t("search.all.summary")} className="flex flex-wrap gap-2">
        {SEARCH_TYPES.map((s) => {
          const label = t(TYPE_LABEL[s]);
          const count = counts.get(s) ?? "…";
          return (
            <Button key={s} asChild variant={count === 0 ? "ghost" : "outline"} size="sm">
              <Link to={searchHref(s, q, project)} aria-label={t("search.all.typeCount", { type: label, count })}>
                {label}
                <Badge variant="secondary" className="tabular-nums">
                  {count}
                </Badge>
              </Link>
            </Button>
          );
        })}
      </nav>

      {OTHER_TYPES.map((s, i) => {
        const r = others[i];
        const label = t(TYPE_LABEL[s]);
        if (r.isPending)
          return (
            <p key={s} role="status" className="text-sm text-muted-foreground">
              {t("search.palette.loading", { type: label })}
            </p>
          );
        // One line, not an error box: the other types still answer the search.
        if (r.isError)
          return (
            <p key={s} role="alert" className="flex flex-wrap items-center gap-x-2 text-sm text-destructive">
              {t("search.palette.failed", { type: label, message: r.error.message })}
              <Button variant="link" size="sm" className="h-auto p-0" onClick={() => r.refetch()}>
                {t("common.retry")}
              </Button>
            </p>
          );
        if (r.data.length === 0) return null;
        return (
          <section key={s} aria-labelledby={`search-all-${s}`} className="flex flex-col gap-2">
            <h2 id={`search-all-${s}`} className="text-base font-semibold">
              {label}
            </h2>
            <HitTable hits={r.data.slice(0, ALL_SECTION_LIMIT)} type={s} project={project} label={label} />
            {r.data.length > ALL_SECTION_LIMIT ? (
              <Link className="text-sm text-primary hover:underline" to={searchHref(s, q, project)}>
                {t("search.all.more", { count: r.data.length, type: label })}
              </Link>
            ) : null}
          </section>
        );
      })}

      {artifactsEmpty ? null : (
        <section aria-labelledby="search-all-artifacts" className="flex flex-col gap-2">
          <h2 id="search-all-artifacts" className="text-base font-semibold">
            {t("search.type.artifacts")}
          </h2>
          <ArtifactResults q={q} project={project} />
        </section>
      )}

      {empty.length > 0 ? (
        <p className="text-sm text-muted-foreground">
          {t("search.all.nothingIn", {
            types: SEARCH_TYPES.filter((s) => empty.includes(s))
              .map((s) => t(TYPE_LABEL[s]))
              .join(", "),
          })}
        </p>
      ) : null}
    </div>
  );
}
