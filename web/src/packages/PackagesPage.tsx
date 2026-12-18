/**
 * `/packages`: every package across the (project-scoped) repositories, by
 * name, with type, latest version, version count and last change. Filters
 * (`q`, `type`, `repo`) live in the URL; the header package search links here
 * with `?q=`.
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
import { queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { packageIcon } from "../artifacts/adapter";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { wildcardMatcher } from "../search/model";
import { packageUrl, type PackageSummary } from "./model";
import * as pq from "./queries";

export function formatDate(iso: string | undefined, locale: string): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString(locale);
}

/** Repositories of the header project scope and their packages. */
export function usePackages() {
  const [project] = useProjectScope();
  const repos = useQuery(queries.repositories(project ? { project } : {}));
  const pkgs = useQuery(pq.packages(repos.data?.items, project));
  const error = repos.error ?? pkgs.error;
  return {
    project,
    repos,
    pkgs,
    isPending: repos.isPending || pkgs.isPending,
    error,
    retry: () => void (repos.isError ? repos.refetch() : pkgs.refetch()),
  };
}

/** The package type's icon (decorative). */
export function TypeIcon({ type, className = "size-4 shrink-0 text-muted-foreground" }: { type: string; className?: string }) {
  return createElement(packageIcon(type), { "aria-hidden": true, className });
}

export function PackageName({ pkg, project }: { pkg: PackageSummary; project?: string }) {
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
  const { project, pkgs, isPending, error, retry } = usePackages();
  const q = params.get("q") ?? "";
  const type = params.get("type") || undefined;
  const repo = params.get("repo") || undefined;

  const setParam = (key: string, value: string | undefined) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set(key, value);
        else p.delete(key);
        return p;
      },
      { replace: true },
    );
  const clearFilters = () =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        for (const k of ["q", "type", "repo"]) p.delete(k);
        return p;
      },
      { replace: true },
    );

  const all = useMemo(() => pkgs.data ?? [], [pkgs.data]);
  const shown = useMemo(() => {
    const match = q.trim() ? wildcardMatcher(q) : () => true;
    return all.filter((p) => match(p.name) && (!type || p.type === type) && (!repo || p.repos.includes(repo)));
  }, [all, q, type, repo]);

  const types = useMemo(() => {
    const m = new Map(all.map((p) => [p.type, p.typeLabel]));
    return [...m.entries()].sort(([, a], [, b]) => a.localeCompare(b));
  }, [all]);
  const repoKeys = useMemo(() => [...new Set(all.flatMap((p) => p.repos))].sort(), [all]);
  const filters: FilterDef[] = [
    { id: "type", label: t("packages.filter.type"), value: type, options: types.map(([value, label]) => ({ value, label })) },
    { id: "repo", label: t("packages.filter.repo"), value: repo, options: repoKeys.map((k) => ({ value: k, label: k })) },
  ];
  const filtered = Boolean(q.trim() || type || repo);

  const columns: ColumnDef<PackageSummary, unknown>[] = [
    { id: "name", accessorKey: "name", header: t("packages.col.name"), cell: ({ row }) => <PackageName pkg={row.original} project={project} /> },
    { id: "type", accessorKey: "typeLabel", header: t("packages.col.type") },
    { id: "latest", accessorKey: "latest", header: t("packages.col.latest"), cell: ({ row }) => <span className="font-mono text-xs">{row.original.latest}</span> },
    { id: "versions", accessorFn: (p) => p.versions.length, header: t("packages.col.versions") },
    { id: "repos", accessorFn: (p) => p.repos.join(", "), header: t("packages.col.repos") },
    { id: "modified", accessorFn: (p) => p.modified ?? "", header: t("packages.col.modified"), cell: ({ row }) => formatDate(row.original.modified, locale) },
  ];

  let body;
  if (isPending && !error) body = <Loading />;
  else if (error) body = <ErrorState error={error} onRetry={retry} />;
  else if (all.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t(project ? "packages.empty.project" : "packages.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("packages.empty.description")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else if (shown.length === 0) {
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
        <DataTable columns={columns} data={shown} getRowId={(p) => `${p.type}:${p.name}`} emptyLabel={t("packages.noMatch.title")} />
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
          all.length > 0 ? (
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {filtered ? t("packages.count.filtered", { shown: shown.length, total: all.length }) : t("packages.count", { total: all.length })}
            </span>
          ) : null
        }
      />
      {body}
    </section>
  );
}
