/**
 * `/release-bundles` (task 8.1): release bundles (v2) created here or received
 * from another site, with project, number of versions and latest version.
 * Name search in `?q=`; source, stage and status filters in `?source=`,
 * `?stage=`, `?status=`; the project filter is the header scope (`?project=`);
 * page in `?page=`. The Create release bundle menu opens the wizard (task 8.2).
 */
import { useQueries, useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ChevronDown, Plus, Upload } from "lucide-react";
import { useMemo, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import { DataTable, FilterBar, type FilterDef } from "@indentia/ui/ops/data";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { queries } from "../api";
import { PROJECT_PARAM, useProjectScope, withScope } from "../app/scope";
import { PagePagination } from "../components/PagePagination";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { None } from "../builds/BuildsPage";
import {
  BUNDLE_SOURCES,
  bundleKey,
  bundlePath,
  bundleRows,
  CREATE_SOURCES,
  createPath,
  distinct,
  groupIndex,
  isKnownStatus,
  matchesBundle,
  type BundleRow,
} from "./model";
import { ImportDialog } from "./ImportDialog";
import { bundleGroups, bundleNames, latestRecord, receivedBundles } from "./queries";

export const PAGE_SIZE = 25;

/** A status in the user's language (unknown ones as sent). */
export function useStatusLabel() {
  const { t } = useI18n();
  return (status: string | undefined) =>
    !status ? "" : isKnownStatus(status) ? t(`bundles.status.${status.toUpperCase()}` as MessageKey) : status;
}

/** The Create release bundle menu: from builds, release bundles or artifacts (task 8.2). */
export function CreateBundleMenu({ project, bundle, label }: { project?: string; bundle?: string; label?: string }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <Button type="button">
          <Plus aria-hidden="true" />
          {label ?? t("bundles.create")}
          <ChevronDown aria-hidden="true" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        {CREATE_SOURCES.map((s) => (
          <DropdownMenuItem key={s} onSelect={() => navigate(withScope(createPath(s, bundle), project))}>
            {t(`bundles.create.${s}` as MessageKey)}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** A notice with a retry for a part of the page that did not load. */
export function PartError({ text, onRetry }: { text: string; onRetry: () => void }) {
  const { t } = useI18n();
  return (
    <p role="alert" className="text-sm text-muted-foreground">
      {text}{" "}
      <Button variant="link" size="sm" className="h-auto p-0" onClick={onRetry}>
        {t("common.retry")}
      </Button>
    </p>
  );
}

export function ReleaseBundlesPage() {
  const { t } = useI18n();
  const statusLabel = useStatusLabel();
  const [project, setProject] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const filter = {
    q: params.get("q") ?? "",
    source: params.get("source") || undefined,
    stage: params.get("stage") || undefined,
    status: params.get("status") || undefined,
  };
  const me = useQuery(queries.me());
  const isAdmin = !!me.data?.is_admin;
  const [importing, setImporting] = useState(false);
  const names = useQuery(bundleNames(project));
  const received = useQuery(receivedBundles(project));
  const groups = useQuery(bundleGroups(project));

  const rows = useMemo(() => bundleRows(names.data ?? [], received.data ?? []), [names.data, received.data]);
  const groupOf = useMemo(() => groupIndex(groups.data ?? []), [groups.data]);
  const shown = rows.filter((r) => matchesBundle(r, groupOf(r), filter));
  const pages = Math.max(1, Math.ceil(shown.length / PAGE_SIZE));
  const page = Math.min(Math.max(1, Number(params.get("page") ?? 1) || 1), pages);
  const pageRows = shown.slice((page - 1) * PAGE_SIZE, page * PAGE_SIZE);
  // The latest version is asked for only for rows on screen whose list entry lacks it.
  const lacking = pageRows.filter((r) => !r.latest);
  const latest = useQueries({ queries: lacking.map((r) => latestRecord(r.name, r.project)) });
  const latestOf = new Map(lacking.map((r, i) => [bundleKey(r), latest[i]]));
  const versionTotal = shown.reduce((n, r) => n + (groupOf(r)?.version_count ?? 0), 0);

  const setParam = (id: string, value: string | undefined) => {
    if (id === PROJECT_PARAM) return setProject(value);
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set(id, value);
        else p.delete(id);
        p.delete("page");
        return p;
      },
      { replace: true },
    );
  };
  const clearFilters = () =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        for (const k of ["q", "source", "stage", "status", "page", PROJECT_PARAM]) p.delete(k);
        return p;
      },
      { replace: true },
    );

  const projects = [...new Set([...rows.map((r) => r.project ?? ""), project ?? ""].filter(Boolean))].sort();
  const filters: FilterDef[] = [
    {
      id: PROJECT_PARAM,
      label: t("bundles.filter.project"),
      value: project,
      options: projects.map((p) => ({ value: p, label: p })),
    },
    {
      id: "source",
      label: t("bundles.filter.source"),
      value: filter.source,
      options: BUNDLE_SOURCES.map((s) => ({ value: s, label: t(`bundles.source.${s}` as MessageKey) })),
    },
  ];
  if (groups.isSuccess) {
    filters.push(
      {
        id: "stage",
        label: t("bundles.filter.stage"),
        value: filter.stage,
        options: distinct(groups.data, (g) => g.stages).map((s) => ({ value: s, label: s })),
      },
      {
        id: "status",
        label: t("bundles.filter.status"),
        value: filter.status,
        options: distinct(groups.data, (g) => g.statuses?.map((s) => s.toUpperCase())).map((s) => ({ value: s, label: statusLabel(s) })),
      },
    );
  }

  const latestCell = (row: BundleRow) => {
    let version = row.latest;
    if (!version) {
      const q = latestOf.get(bundleKey(row));
      if (!q || q.isPending) return <span className="text-muted-foreground">{t("bundles.loadingCell")}</span>;
      if (q.isError) return <span className="text-destructive" title={q.error.message}>{t("bundles.unavailable")}</span>;
      version = q.data?.release_bundle_version;
    }
    return version ? (
      <Link
        className="tabular-nums underline-offset-4 hover:underline"
        to={withScope(bundlePath(row.name, version), row.project)}
        aria-label={t("bundles.version.open", { name: row.name, version })}
      >
        {version}
      </Link>
    ) : (
      <None />
    );
  };

  const columns: ColumnDef<BundleRow, unknown>[] = [
    {
      id: "name",
      accessorKey: "name",
      header: t("bundles.col.name"),
      cell: ({ row }) => (
        <Link className="font-medium underline-offset-4 hover:underline" to={withScope(bundlePath(row.original.name), row.original.project)}>
          {row.original.name}
        </Link>
      ),
    },
    {
      id: "project",
      accessorFn: (r) => r.project ?? "",
      header: t("bundles.col.project"),
      cell: ({ row }) => (row.original.project ? <Badge variant="secondary">{row.original.project}</Badge> : <None />),
    },
    {
      id: "source",
      accessorKey: "source",
      header: t("bundles.col.source"),
      cell: ({ row }) => (
        <Badge variant={row.original.source === "received" ? "outline" : "secondary"}>{t(`bundles.source.${row.original.source}` as MessageKey)}</Badge>
      ),
    },
    {
      id: "versions",
      accessorFn: (r) => groupOf(r)?.version_count ?? -1,
      header: t("bundles.col.versions"),
      cell: ({ row }) => {
        if (groups.isPending) return <span className="text-muted-foreground">{t("bundles.loadingCell")}</span>;
        if (groups.isError) return <span className="text-destructive">{t("bundles.unavailable")}</span>;
        const n = groupOf(row.original)?.version_count;
        return n === undefined ? <None /> : <span className="tabular-nums">{n}</span>;
      },
    },
    { id: "latest", enableSorting: false, header: t("bundles.col.latest"), cell: ({ row }) => latestCell(row.original) },
    {
      id: "stages",
      enableSorting: false,
      header: t("bundles.col.stages"),
      cell: ({ row }) => {
        const stages = groupOf(row.original)?.stages ?? [];
        return stages.length ? (
          <span className="flex flex-wrap gap-1">
            {stages.map((s) => (
              <Badge key={s} variant="outline">
                {s}
              </Badge>
            ))}
          </span>
        ) : (
          <None />
        );
      },
    },
  ];

  const createMenu = <CreateBundleMenu project={project} />;
  // Importing an archive from another site is for administrators (task 8.5).
  const headerActions = (
    <span className="flex flex-wrap gap-2">
      {isAdmin && served("POST /lifecycle/api/v2/release_bundle/import") ? (
        <Button type="button" variant="outline" onClick={() => setImporting(true)}>
          <Upload aria-hidden="true" />
          {t("bundleImport.open")}
        </Button>
      ) : null}
      {createMenu}
    </span>
  );
  const filtered = Boolean(filter.q.trim() || filter.source || filter.stage || filter.status);

  let body;
  if (names.isPending || received.isPending) body = <Loading />;
  else if (names.isError) body = <ErrorState error={names.error} onRetry={() => void names.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{project ? t("bundles.empty.project", { project }) : t("bundles.empty")}</EmptyTitle>
          <EmptyDescription>{t("bundles.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{createMenu}</EmptyContent>
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("bundles.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("bundles.noMatch.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={clearFilters}>
            {t("bundles.filter.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <>
        <DataTable columns={columns} data={pageRows} getRowId={bundleKey} maxHeight="65vh" emptyLabel={t("bundles.noMatch.title")} />
        <PagePagination page={page} pages={pages} label={t("bundles.pagination")} replace />
      </>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("bundles.title")} description={t("bundles.description")} actions={headerActions} />
      {names.isSuccess && received.isError ? <PartError text={t("bundles.received.error")} onRetry={() => void received.refetch()} /> : null}
      {names.isSuccess && groups.isError ? <PartError text={t("bundles.groups.error")} onRetry={() => void groups.refetch()} /> : null}
      <FilterBar
        searchValue={filter.q}
        onSearchChange={(v) => setParam("q", v || undefined)}
        searchPlaceholder={t("bundles.search")}
        filters={filters}
        onFilterChange={setParam}
        onClearAll={clearFilters}
        viewToggle={
          names.isSuccess ? (
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {groups.isSuccess
                ? t("bundles.count", { bundles: shown.length, versions: versionTotal })
                : t("bundles.count.bundles", { bundles: shown.length })}
              {filtered ? ` ${t("bundles.count.of", { total: rows.length })}` : ""}
            </span>
          ) : null
        }
      />
      {body}
      {importing ? <ImportDialog project={project} onClose={() => setImporting(false)} /> : null}
    </section>
  );
}
