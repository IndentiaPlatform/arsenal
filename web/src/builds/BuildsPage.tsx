/**
 * `/builds` (task 7.1): published builds by name with their last run, start
 * time, project and number of runs. Name search in `?q=`, page in `?page=`;
 * the header project scope picks the build-info repository. Admins can
 * publish a build-info JSON file.
 */
import { useQueries, useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Upload } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { Link, useLocation, useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { PageHeading, SearchField } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { PagePagination } from "../components/PagePagination";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { RegistryBuilds } from "./RegistryBuilds";
import { UploadBuildInfoDialog } from "./BuildDialogs";
import { buildPath, byLastStarted, matchesBuild, runRows, type BuildRow } from "./model";
import { buildList, buildRuns } from "./queries";

export const PAGE_SIZE = 25;

/** "—" with a spoken "none" for an empty cell. */
export function None() {
  const { t } = useI18n();
  return (
    <span>
      <span aria-hidden="true">—</span>
      <span className="sr-only">{t("builds.none")}</span>
    </span>
  );
}

export function BuildsPage() {
  const { t, locale } = useI18n();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const me = useQuery(queries.me());
  const isAdmin = !!me.data?.is_admin;
  const projectList = useQuery({ ...queries.projects(), enabled: !project });
  const projectKeys = useMemo(() => (project ? [] : (projectList.data ?? []).map((p) => p.project_key)), [project, projectList.data]);
  // With All projects, wait for the project list (a failed one leaves the default list only).
  const list = useQuery({ ...buildList(project, projectKeys), enabled: !!project || !projectList.isPending });
  const [uploading, setUploading] = useState(false);
  // A deleted build's page sends its result here.
  const location = useLocation();
  const [status, setStatus] = useState<string>(() => (location.state as { status?: string } | null)?.status ?? "");

  const rows = useMemo(() => [...(list.data ?? [])].sort(byLastStarted), [list.data]);
  const shown = useMemo(() => rows.filter((r) => matchesBuild(r, q)), [rows, q]);
  const pages = Math.max(1, Math.ceil(shown.length / PAGE_SIZE));
  const page = Math.min(Math.max(1, Number(params.get("page") ?? 1) || 1), pages);
  const pageRows = shown.slice((page - 1) * PAGE_SIZE, page * PAGE_SIZE);
  // Runs are read for the rows on screen only.
  const runs = useQueries({ queries: pageRows.map((r) => buildRuns(r.name, r.project)) });
  const runsOf = new Map(pageRows.map((r, i) => [`${r.project ?? ""}/${r.name}`, runs[i]]));

  const setQuery = (value: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set("q", value);
        else p.delete("q");
        p.delete("page");
        return p;
      },
      { replace: true },
    );

  const runsCell = (row: BuildRow, render: (list: ReturnType<typeof runRows>) => ReactNode) => {
    const r = runsOf.get(`${row.project ?? ""}/${row.name}`);
    if (!r || r.isPending) return <span className="text-muted-foreground">{t("builds.runs.loading")}</span>;
    if (r.isError) return <span className="text-destructive" title={r.error.message}>{t("builds.runs.error")}</span>;
    return render(runRows(r.data));
  };

  const columns: ColumnDef<BuildRow, unknown>[] = [
    {
      id: "name",
      accessorKey: "name",
      header: t("builds.col.name"),
      cell: ({ row }) => (
        <Link className="font-medium underline-offset-4 hover:underline" to={withScope(buildPath(row.original.name), row.original.project)}>
          {row.original.name}
        </Link>
      ),
    },
    {
      id: "last",
      enableSorting: false,
      header: t("builds.col.last"),
      cell: ({ row }) =>
        runsCell(row.original, (list) =>
          list[0] ? (
            <Link
              className="tabular-nums underline-offset-4 hover:underline"
              to={withScope(buildPath(row.original.name, list[0].number), row.original.project)}
              aria-label={t("builds.run.open", { name: row.original.name, number: list[0].number })}
            >
              #{list[0].number}
            </Link>
          ) : (
            <None />
          ),
        ),
    },
    {
      id: "lastStarted",
      accessorFn: (r) => Date.parse(r.lastStarted ?? "") || 0,
      header: t("builds.col.started"),
      cell: ({ row }) => <span className="whitespace-nowrap">{formatDate(row.original.lastStarted, locale)}</span>,
    },
    {
      id: "project",
      accessorFn: (r) => r.project ?? "",
      header: t("builds.col.project"),
      cell: ({ row }) => (row.original.project ? <Badge variant="secondary">{row.original.project}</Badge> : <span className="text-muted-foreground">{t("builds.project.default")}</span>),
    },
    {
      id: "runs",
      enableSorting: false,
      header: t("builds.col.runs"),
      cell: ({ row }) => runsCell(row.original, (list) => <span className="tabular-nums">{list.length}</span>),
    },
    {
      id: "bundle",
      enableSorting: false,
      header: t("builds.col.bundle"),
      cell: () => <None />,
    },
  ];

  const uploadButton = isAdmin ? (
    <Button type="button" onClick={() => setUploading(true)}>
      <Upload aria-hidden="true" />
      {t("builds.upload")}
    </Button>
  ) : null;

  let body;
  if (list.isPending || (!project && projectList.isPending)) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{project ? t("builds.empty.project", { project }) : t("builds.empty")}</EmptyTitle>
          <EmptyDescription>{t("builds.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        {uploadButton ? <EmptyContent>{uploadButton}</EmptyContent> : null}
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("builds.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("builds.noMatch.description", { q: q.trim() })}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={() => setQuery("")}>
            {t("builds.search.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <>
        <DataTable columns={columns} data={pageRows} getRowId={(r) => `${r.project ?? ""}/${r.name}`} maxHeight="65vh" emptyLabel={t("builds.noMatch.title")} />
        <PagePagination page={page} pages={pages} label={t("builds.pagination")} replace />
      </>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("builds.title")} description={t("builds.description")} actions={isAdmin ? <div className="flex flex-wrap gap-2"><RegistryBuilds />{uploadButton}</div> : null} />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {!project && projectList.isError ? (
        <p role="alert" className="text-sm text-muted-foreground">
          {t("builds.projects.error")}{" "}
          <Button variant="link" size="sm" className="h-auto p-0" onClick={() => void projectList.refetch()}>
            {t("common.retry")}
          </Button>
        </p>
      ) : null}
      <div className="flex flex-wrap items-end gap-3">
        <SearchField
          id="builds-q"
          label={t("builds.search")}
          placeholder={t("builds.search.placeholder")}
          value={q}
          onChange={(e) => setQuery(e.target.value)}
          className="min-w-64 flex-1"
        />
        {list.isSuccess ? (
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {t("builds.count", { total: shown.length })}
          </span>
        ) : null}
      </div>
      {body}
      {uploading ? (
        <UploadBuildInfoDialog
          project={project}
          onClose={(published) => {
            setUploading(false);
            if (published > 0) setStatus(t("builds.upload.done", { count: published }));
          }}
        />
      ) : null}
    </section>
  );
}
