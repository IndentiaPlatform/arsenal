/**
 * `/packages`: every package across the (project-scoped) repositories, by
 * name, with type, latest version, version count and last change, a page
 * of the server's package index at a time. Filters (`q`, `type`, `repo`) and
 * the page live in the URL; the header package search links here with `?q=`.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { createElement, useMemo } from "react";
import { Link, useSearchParams } from "react-router";
import { DataTable, FilterBar, type FilterDef } from "@indentia/ui/ops/data";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { queries, type PackageIndexRow } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { packageIcon, repoClass } from "../artifacts/adapter";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { useDebounced } from "../repositories/RepositoryEditorPage";
import { packageUrl, type PackageSummary } from "./model";
import * as pq from "./queries";

export function formatDate(iso: string | undefined, locale: string): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString(locale);
}

/** Rows of the package list per page. */
export const PAGE_SIZE = 100;

/**
 * The repository keys of the header project scope (virtual ones left out),
 * or `undefined` without a project: the server then lists every repository
 * the caller reads. `ready` once the keys are known.
 */
export function useScopeRepos() {
  const [project] = useProjectScope();
  const repos = useQuery({ ...queries.repositories(project ? { project } : {}), enabled: Boolean(project) });
  const keys = useMemo(
    () => (project ? repos.data?.items.filter((r) => repoClass(r) !== "virtual").map((r) => r.key) : undefined),
    [project, repos.data],
  );
  return {
    project,
    keys,
    ready: !project || keys !== undefined,
    error: project ? repos.error : null,
    retry: () => void repos.refetch(),
  };
}

/** The package type's icon (decorative). */
export function TypeIcon({ type, className = "size-4 shrink-0 text-muted-foreground" }: { type: string; className?: string }) {
  return createElement(packageIcon(type), { "aria-hidden": true, className });
}

export function PackageName({ pkg, project }: { pkg: Pick<PackageSummary, "type" | "name"> & { skill?: boolean }; project?: string }) {
  const { t } = useI18n();
  return (
    <span className="flex items-center gap-2">
      <TypeIcon type={pkg.type} />
      <Link className="font-medium text-primary hover:underline" to={withScope(packageUrl(pkg.type, pkg.name), project)}>
        {pkg.name}
      </Link>
      {pkg.skill ? <Badge variant="secondary">{t("packages.skill")}</Badge> : null}
    </span>
  );
}

export function PackagesPage() {
  const { t, locale } = useI18n();
  const [params, setParams] = useSearchParams();
  const scope = useScopeRepos();
  const project = scope.project;
  const q = params.get("q") ?? "";
  const type = params.get("type") || undefined;
  const repo = params.get("repo") || undefined;
  const page = Math.max(1, Math.floor(Number(params.get("page"))) || 1);
  const search = useDebounced(q.trim(), 300);
  const emptyScope = scope.keys?.length === 0;
  const index = useQuery({
    ...pq.packageIndex({ repos: scope.keys, q: search || undefined, type, repo, offset: (page - 1) * PAGE_SIZE, limit: PAGE_SIZE }),
    enabled: scope.ready && !emptyScope,
  });

  /** Set one URL parameter; any filter change starts again at page 1. */
  const setParam = (key: string, value: string | undefined) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set(key, value);
        else p.delete(key);
        if (key !== "page") p.delete("page");
        return p;
      },
      { replace: true },
    );
  const clearFilters = () =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        for (const k of ["q", "type", "repo", "page"]) p.delete(k);
        return p;
      },
      { replace: true },
    );

  const data = index.data;
  const rows = data?.packages ?? [];
  const all = emptyScope ? 0 : (data?.all ?? 0);
  const total = data?.total ?? 0;
  const pages = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const filters: FilterDef[] = [
    { id: "type", label: t("packages.filter.type"), value: type, options: (data?.types ?? []).map(({ type, label }) => ({ value: type, label })) },
    { id: "repo", label: t("packages.filter.repo"), value: repo, options: (data?.repositories ?? []).map((k) => ({ value: k, label: k })) },
  ];
  const filtered = Boolean(q.trim() || type || repo);
  const error = scope.error ?? index.error;
  const retry = () => (scope.error ? scope.retry() : void index.refetch());

  const columns: ColumnDef<PackageIndexRow, unknown>[] = [
    { id: "name", accessorKey: "name", header: t("packages.col.name"), cell: ({ row }) => <PackageName pkg={row.original} project={project} /> },
    { id: "type", accessorKey: "typeLabel", header: t("packages.col.type") },
    { id: "latest", accessorKey: "latest", header: t("packages.col.latest"), cell: ({ row }) => <span className="font-mono text-xs">{row.original.latest}</span> },
    { id: "versions", accessorKey: "versionCount", header: t("packages.col.versions") },
    { id: "repos", accessorFn: (p) => p.repos.join(", "), header: t("packages.col.repos") },
    { id: "modified", accessorFn: (p) => p.modified ?? "", header: t("packages.col.modified"), cell: ({ row }) => formatDate(row.original.modified, locale) },
  ];

  let body;
  if (!error && !emptyScope && (!scope.ready || index.isPending)) body = <Loading />;
  else if (error) body = <ErrorState error={error} onRetry={retry} />;
  else if (all === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t(project ? "packages.empty.project" : "packages.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("packages.empty.description")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else if (total === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("packages.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("packages.noMatch.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={clearFilters}>
            {t("packages.filter.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <section aria-label={t("packages.list")}>
        <DataTable columns={columns} data={rows} getRowId={(p) => `${p.type}:${p.name}`} emptyLabel={t("packages.noMatch.title")} />
        {pages > 1 ? (
          <nav aria-label={t("packages.pages")} className="mt-3 flex items-center justify-end gap-2 text-xs text-muted-foreground">
            <Button variant="outline" size="sm" disabled={page <= 1} onClick={() => setParam("page", String(page - 1))}>
              {t("packages.page.previous")}
            </Button>
            <span aria-live="polite">{t("packages.page", { page: Math.min(page, pages), pages })}</span>
            <Button variant="outline" size="sm" disabled={page >= pages} onClick={() => setParam("page", String(page + 1))}>
              {t("packages.page.next")}
            </Button>
          </nav>
        ) : null}
      </section>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("packages.title")} description={t("packages.description")} />
      <FilterBar
        searchValue={q}
        onSearchChange={(v) => setParam("q", v || undefined)}
        searchPlaceholder={t("packages.filter.name")}
        filters={filters}
        onFilterChange={setParam}
        onClearAll={clearFilters}
        viewToggle={
          all > 0 ? (
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {filtered ? t("packages.count.filtered", { shown: total, total: all }) : t("packages.count", { total: all })}
            </span>
          ) : null
        }
      />
      {body}
    </section>
  );
}
