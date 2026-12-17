/**
 * Artifact results of `/search?type=artifacts&q=` (task 4.1): name search
 * (`*`/`?` wildcards) or a `repo:path` pattern, narrowed by an optional
 * repository filter and the header project, paged in the URL, with an
 * "open in the tree" and a download action per row.
 */
import { useQuery } from "@tanstack/react-query";
import { FilterBar } from "@indentia/ui/ops/data";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { parseArtifactQuery } from "./artifactSearch";
import { ArtifactResultTable, EmptyBox, useSearchRepos } from "./ResultTable";

export function ArtifactResults({ q, project }: { q: string; project?: string }) {
  const { t } = useI18n();
  const { repo, repos, setRepo, filters, scopeReady, scope } = useSearchRepos(project);
  const results = useQuery({ ...queries.artifactSearch(q, scope), enabled: scopeReady });
  const query = parseArtifactQuery(q);

  let body;
  if (project && repos.isPending) body = <Loading />;
  else if (project && repos.isError) body = <ErrorState error={repos.error} onRetry={() => repos.refetch()} />;
  else if (results.isPending) body = <Loading />;
  else if (results.isError) body = <ErrorState error={results.error} onRetry={() => results.refetch()} />;
  else if (results.data.status === "needsRepository") {
    body = (
      <Alert role="alert">
        <AlertDescription>{t("search.pattern.needsRepository")}</AlertDescription>
      </Alert>
    );
  } else if (results.data.status === "outOfScope") {
    const description =
      query.kind === "pattern" && query.repo !== "*" && !repo
        ? t("search.outOfScope.pattern", { repo: query.repo, project: project ?? "" })
        : repo
          ? t("search.outOfScope.repo", { repo, project: project ?? "" })
          : t("search.outOfScope.project", { project: project ?? "" });
    body = <EmptyBox title={t("search.outOfScope.title")} description={description} />;
  } else if (results.data.rows.length === 0) {
    body = (
      <EmptyBox
        title={t("search.noResults")}
        description={repo ? t("search.noResultsIn", { q, repo }) : t("search.noResultsFor", { q, type: t("search.type.artifacts") })}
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
    body = <ArtifactResultTable rows={results.data.rows} project={project} note={query.kind === "pattern" ? t("search.pattern.note") : undefined} />;
  }

  return (
    <div className="flex flex-col gap-3">
      <FilterBar filters={filters} onFilterChange={(_, value) => setRepo(value || undefined)} onClearAll={() => setRepo(undefined)} />
      {body}
    </div>
  );
}
